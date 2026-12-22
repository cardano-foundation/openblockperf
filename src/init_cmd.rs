//! `blockperf init` — interactive wizard / unattended setup on top of doctor.

use crate::config::{AppSettings, Network};
use crate::doctor::{run_doctor, DoctorOptions, EvidenceKind};
use crate::install_paths::{
    redact_settings_json, BinaryProvenance, InstallLayout, InstallProvenance, DEFAULT_SERVICE_NAME,
};
use crate::register_cmd::register_calidus_with_settings;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct InitOptions {
    pub install_dir: PathBuf,
    pub yes: bool,
    pub dry_run: bool,
    pub node_kind: Option<String>,
    pub network: Option<String>,
    pub node_name: Option<String>,
    pub node_systemd_unit: Option<String>,
    pub node_unit_name: Option<String>,
    pub logfile_host_filter: Option<String>,
    pub tracer_log_file: Option<PathBuf>,
    pub api_key: Option<String>,
    /// When set with `calidus_skey`, init registers via Calidus and stores `api_key`.
    pub pool_id: Option<String>,
    pub calidus_skey: Option<PathBuf>,
    pub service_user: String,
    pub service_group: String,
    pub apply_node_logging: bool,
    pub skip_doctor: bool,
    /// Unattended: run the host bench (`init --yes` skips it unless this is set).
    pub bench: bool,
    pub binary_source: BinaryProvenance,
    pub binary_version: String,
}

impl Default for InitOptions {
    fn default() -> Self {
        Self {
            install_dir: PathBuf::from(crate::install_paths::DEFAULT_INSTALL_DIR),
            yes: false,
            dry_run: false,
            node_kind: None,
            network: None,
            node_name: None,
            node_systemd_unit: None,
            node_unit_name: None,
            logfile_host_filter: None,
            tracer_log_file: None,
            api_key: None,
            pool_id: None,
            calidus_skey: None,
            service_user: "openblockperf".into(),
            service_group: "openblockperf".into(),
            apply_node_logging: false,
            skip_doctor: false,
            bench: false,
            binary_source: BinaryProvenance::OfficialRelease,
            binary_version: crate::app::CLIENT_VERSION.to_string(),
        }
    }
}

pub async fn run_init(mut settings: AppSettings, opts: InitOptions) -> Result<()> {
    let layout = InstallLayout::from_install_dir(&opts.install_dir);
    let existing = layout.exists();
    let had_config = layout.config_file.is_file();

    if existing {
        println!(
            "existing install detected at {}",
            layout.install_dir.display()
        );
        if layout.config_file.is_file() {
            crate::config::apply_config_file(&mut settings, &layout.config_file)?;
            println!(
                "reusing configuration and identity from {}",
                layout.config_file.display()
            );
        }
    }

    apply_init_overrides(&mut settings, &opts)?;

    if opts.yes {
        apply_unattended_defaults(&mut settings)?;
        apply_unattended_bench_consent(&mut settings, &opts, had_config);
    } else {
        run_interactive_wizard(&mut settings, &opts)?;
    }

    apply_kind_defaults(&mut settings);
    settings.validate()?;

    let mut logging_readiness = None;
    if !opts.skip_doctor {
        println!();
        println!("### Doctor (journal / log diagnostics) ###");
        println!("running doctor against the planned log source...");
        let report = run_doctor(
            &settings,
            DoctorOptions {
                interactive: !opts.yes,
                ..Default::default()
            },
        )
        .await?;
        report.print_human();
        if layout.config_file.is_file() {
            if let Ok(audit) = crate::config_migrate::audit_config_file(&layout.config_file) {
                audit.print_doctor(&layout.config_file);
            }
        }
        let logging_cfg_err = report
            .logging_readiness
            .as_ref()
            .is_some_and(|r| r.has_config_error);
        if (report.source_access == EvidenceKind::ConfigError || logging_cfg_err) && !opts.yes {
            bail!(
                "doctor reported a configuration error; fix source access / node logging \
                 or re-run with --yes to apply anyway"
            );
        }
        logging_readiness = report.logging_readiness;
    }

    let unit_body = render_service_unit(&layout, &opts, &settings)?;

    println!();
    println!("effective configuration (secrets redacted):");
    println!(
        "{}",
        serde_json::to_string_pretty(&redact_settings_json(&settings))?
    );
    println!("planned systemd unit ({DEFAULT_SERVICE_NAME}):");
    println!("{unit_body}");

    println!();
    println!("### Node logging (Amaru / Haskell) ###");
    print_node_logging_status(
        &settings,
        logging_readiness.as_ref(),
        opts.apply_node_logging,
    );

    if opts.dry_run {
        println!("dry-run: no files written");
        return Ok(());
    }
    if !opts.yes
        && !confirm_yn(
            "Apply openblockperf changes",
            "Write openblockperf config.json, install openblockperf.service, and enable/restart it. \
             Does not modify Amaru/Haskell node units or AMARU_TRACE.",
            "none (one-time setup)",
            true,
            "Apply?",
        )?
    {
        bail!("aborted");
    }

    fs::create_dir_all(&layout.install_dir)?;
    fs::create_dir_all(&layout.bin_dir)?;

    crate::config::normalize_api_key(&mut settings);

    // Preserve API key if new settings omit it but old config had a non-empty one.
    if !crate::config::has_api_key(&settings) && layout.config_file.is_file() {
        let mut prev = AppSettings::default();
        let _ = crate::config::apply_config_file(&mut prev, &layout.config_file);
        crate::config::normalize_api_key(&mut prev);
        if crate::config::has_api_key(&prev) {
            settings.api_key = prev.api_key;
        }
    }

    // Empty --api-key / OPENBLOCKPERF_API_KEY must not wipe a preserved key.
    if let Some(key) = opts
        .api_key
        .as_ref()
        .map(|k| k.trim())
        .filter(|k| !k.is_empty())
    {
        settings.api_key = Some(key.to_string());
    }

    // Optional Calidus registration before the first config write so the key is stored.
    maybe_register_calidus(&mut settings, &opts).await?;

    let config_body = render_config_json(&settings)?;
    write_config_atomic(&layout.config_file, &config_body, &opts)?;

    if should_run_init_bench(&opts, &settings) {
        if let Err(e) = crate::host_bench::run_persist_and_maybe_submit(
            &settings,
            &layout.install_dir,
            &opts.binary_version,
        )
        .await
        {
            println!("host bench skipped after error: {e}");
        } else {
            chown_sidecar(&layout.host_bench_file, &opts);
        }
    }

    if layout.service_file.is_file() {
        let _ = fs::copy(&layout.service_file, &layout.prev_service_file);
    }
    write_text_atomic(&layout.service_file, &unit_body).with_context(|| {
        format!(
            "write systemd unit {}; run init as root or set OPENBLOCKPERF_SERVICE_FILE",
            layout.service_file.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&layout.service_file, fs::Permissions::from_mode(0o644));
    }

    // Ensure wrapper points at managed binary.
    let wrapper = format!(
        "#!/usr/bin/env bash\nexport OPENBLOCKPERF_CONFIG=\"{}\"\nexec \"{}\" \"$@\"\n",
        layout.config_file.display(),
        layout.bin_path.display()
    );
    if let Some(parent) = layout.wrapper_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = write_text_atomic(&layout.wrapper_path, &wrapper);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&layout.wrapper_path, fs::Permissions::from_mode(0o755));
        let _ = fs::set_permissions(&layout.config_file, fs::Permissions::from_mode(0o640));
    }

    layout.write_provenance(&InstallProvenance {
        source: opts.binary_source,
        version: opts.binary_version,
        tag: None,
        recorded_at: Some(chrono::Utc::now().to_rfc3339()),
    })?;

    let reload_ok = Command::new("systemctl")
        .args(["daemon-reload"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let enable_ok = Command::new("systemctl")
        .args(["enable", "openblockperf.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let restart_ok = Command::new("systemctl")
        .args(["restart", "openblockperf.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if reload_ok && enable_ok && restart_ok {
        println!("systemd: enabled and restarted openblockperf.service");
    } else {
        println!(
            "systemd: could not enable/restart as this user; run as root:\n  \
             systemctl daemon-reload && systemctl enable --now openblockperf.service"
        );
    }

    print_post_start_checks(&settings);

    println!(
        "init complete. config={} binary={}",
        layout.config_file.display(),
        layout.bin_path.display()
    );

    maybe_install_shell_completion(&layout.bin_path, opts.yes)?;

    println!();
    if crate::config::has_api_key(&settings) {
        println!("### API key ###");
        println!(
            "api_key is stored in {} (field \"api_key\").",
            layout.config_file.display()
        );
        println!(
            "Renew later with `blockperf register-calidus` or `blockperf register-ip` \
             (writes the same config field)."
        );
        println!(
            "Then `blockperf web-access-token` for SPO-scoped web insights at \
             https://network.cardano.org/{}/manage (token printed once; not stored).",
            settings.network.as_str()
        );
    } else {
        println!("### Registration options (next step) ###");
        println!("A) Calidus registration (preferred when the pool has a Calidus key)");
        println!("`blockperf register-calidus --pool-id <bech32> --calidus-skey <path>`");
        println!(
            "Not bound to one IP. Right path for dual-stack, failover, and IPv6 privacy addresses."
        );
        println!();
        println!("B) IP registration");
        println!("`blockperf register-ip`");
        println!(
            "For a relay with a stable public address and no Calidus key. Dual-stack hosts must prove IPv4 and IPv6."
        );
        println!();
        println!(
            "Both commands write \"api_key\" into {}.",
            layout.config_file.display()
        );
        println!(
            "Recommended next: A) Calidus if you have a pool key; else B) register-ip \
             (node_name / X-Hostname must be {:?}).",
            settings.node_name
        );
    }
    Ok(())
}

async fn maybe_register_calidus(settings: &mut AppSettings, opts: &InitOptions) -> Result<()> {
    let flag_pair = match (
        opts.pool_id
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty()),
        opts.calidus_skey.as_ref(),
    ) {
        (Some(pool), Some(skey)) => Some((pool.to_string(), skey.clone())),
        (None, None) => None,
        (Some(_), None) => bail!("--pool-id requires --calidus-skey"),
        (None, Some(_)) => bail!("--calidus-skey requires --pool-id"),
    };

    let (pool_id, skey_path) = if let Some(pair) = flag_pair {
        pair
    } else if opts.yes {
        return Ok(());
    } else if crate::config::has_api_key(settings) {
        return Ok(());
    } else {
        println!();
        println!("### Registration (optional) ###");
        let do_calidus = confirm_yn(
            "Calidus registration",
            "Preferred path when the pool has a Calidus key. The key is not bound to one IP, \
             so dual-stack and failover keep submitting. Sign a challenge and store api_key. \
             Skip to finish init; register later with register-calidus, or register-ip for a \
             stable public relay without Calidus.",
            "one short HTTPS round-trip; needs calidus.skey on this host",
            false,
            "Register with Calidus now?",
        )?;
        if !do_calidus {
            return Ok(());
        }
        let pool = prompt_line("pool_id (bech32)", "")?;
        if pool.trim().is_empty() {
            bail!("pool_id is required for Calidus registration");
        }
        let skey = prompt_line("path to calidus.skey", "")?;
        if skey.trim().is_empty() {
            bail!("calidus.skey path is required for Calidus registration");
        }
        let path = PathBuf::from(skey.trim());
        if !path.is_file() {
            bail!("calidus.skey not found: {}", path.display());
        }
        (pool.trim().to_string(), path)
    };

    println!();
    println!("Registering via Calidus...");
    let outcome = register_calidus_with_settings(settings, &pool_id, &skey_path).await?;
    println!(
        "Calidus OK (kind={}, pubkey={})",
        outcome.key_kind, outcome.pubkey_hex
    );
    settings.api_key = Some(outcome.api_key);
    Ok(())
}

fn apply_init_overrides(settings: &mut AppSettings, opts: &InitOptions) -> Result<()> {
    if let Some(k) = &opts.node_kind {
        settings.node_kind = k.clone();
    }
    if let Some(n) = &opts.network {
        settings.network =
            Network::parse(n).ok_or_else(|| anyhow::anyhow!("invalid network {n}"))?;
    }
    if let Some(n) = &opts.node_name {
        if !n.trim().is_empty() {
            settings.node_name = n.trim().to_string();
            crate::config::validate_node_name(&settings.node_name)?;
        }
    }
    if let Some(u) = &opts.node_systemd_unit {
        settings.node_systemd_unit = normalize_unit_name(u);
    }
    if let Some(u) = &opts.node_unit_name {
        settings.node_unit_name = u.clone();
    }
    if let Some(f) = &opts.logfile_host_filter {
        settings.logfile_host_filter = f.clone();
    }
    if let Some(p) = &opts.tracer_log_file {
        settings.tracer_log_file = Some(p.clone());
    }
    Ok(())
}

fn apply_kind_defaults(settings: &mut AppSettings) {
    if settings.node_kind == "amaru" {
        // Do not clobber features.peer_events here: interactive wizard / unattended
        // defaults already chose it. Only adjust non-feature kind defaults.
        settings.sync_check_enabled = false;
        if settings.ekg_url.contains("12798") {
            settings.ekg_url = "http://127.0.0.1:8889/metrics".into();
        }
    }
}

/// Unattended init skips the bench unless `--bench`. Re-init keeps prior consent.
fn apply_unattended_bench_consent(settings: &mut AppSettings, opts: &InitOptions, existing: bool) {
    if opts.bench {
        settings.features.host_bench = true;
    } else if !existing {
        settings.features.host_bench = false;
    }
}

fn should_run_init_bench(opts: &InitOptions, settings: &AppSettings) -> bool {
    if opts.dry_run {
        return false;
    }
    if opts.yes {
        return opts.bench;
    }
    settings.features.host_bench
}

fn chown_sidecar(path: &Path, opts: &InitOptions) {
    if !path.is_file() {
        return;
    }
    #[cfg(unix)]
    {
        let _ = Command::new("chown")
            .args([
                format!("{}:{}", opts.service_user, opts.service_group),
                path.display().to_string(),
            ])
            .status();
    }
    #[cfg(not(unix))]
    {
        let _ = (path, opts);
    }
}

fn apply_unattended_defaults(settings: &mut AppSettings) -> Result<()> {
    resolve_node_kind(settings)?;
    if settings.node_systemd_unit.is_empty() {
        if let Some(guess) = pick_default_node_unit(settings.node_kind.as_str()) {
            settings.node_systemd_unit = guess;
            println!(
                "unattended: node_systemd_unit={}",
                settings.node_systemd_unit
            );
        }
    }
    if settings.tracer_log_file.is_none() {
        // AppSettings defaults node_unit_name to cardano-tracer; for Amaru the
        // journal source is the node unit itself (reuse node_systemd_unit).
        let stock_haskell_journal = is_stock_haskell_journal_unit(&settings.node_unit_name);
        if settings.node_kind == "amaru" && stock_haskell_journal {
            settings.node_unit_name = if !settings.node_systemd_unit.is_empty() {
                settings.node_systemd_unit.clone()
            } else {
                default_journal_unit("amaru").into()
            };
            println!("unattended: node_unit_name={}", settings.node_unit_name);
        } else if settings.node_unit_name.is_empty() {
            settings.node_unit_name = default_journal_unit(settings.node_kind.as_str()).into();
            println!("unattended: node_unit_name={}", settings.node_unit_name);
        }
    }
    if settings.node_systemd_unit.is_empty() {
        bail!(
            "unattended init needs --node-systemd-unit (or a discoverable node unit). \
             Re-run interactively without --yes, or pass the unit explicitly."
        );
    }
    Ok(())
}

fn run_interactive_wizard(settings: &mut AppSettings, opts: &InitOptions) -> Result<()> {
    println!();
    println!("OpenBlockPerf init wizard");
    println!("-------------------------");
    println!("Bootstrap already placed the binary; this wizard prepares config and systemd.");
    println!();

    // 1) Node kind (skip prompt when CLI already set it)
    if opts.node_kind.is_none() {
        let detected = detect_node_kind_from_units();
        let default = if !matches!(settings.node_kind.as_str(), "auto" | "") {
            settings.node_kind.clone()
        } else {
            detected.unwrap_or_else(|| "haskell".into())
        };
        let raw = prompt_line(
            "Node kind (haskell = cardano-node, amaru = Amaru)",
            &default,
        )?;
        settings.node_kind = match raw.trim().to_ascii_lowercase().as_str() {
            "amaru" | "a" => "amaru".into(),
            "haskell" | "h" | "cardano" | "cardano-node" => "haskell".into(),
            other if other == default => default,
            other => bail!("unknown node kind {other:?}; use haskell or amaru"),
        };
    }
    println!("node_kind={}", settings.node_kind);
    if settings.node_kind == "amaru" {
        settings.features.peer_events = true;
    }

    // 2) Node systemd unit (establishment dependency for PartOf/After)
    if opts.node_systemd_unit.is_none() {
        let candidates = discover_node_units(settings.node_kind.as_str());
        let default = if !settings.node_systemd_unit.is_empty() {
            settings.node_systemd_unit.clone()
        } else {
            pick_default_node_unit(settings.node_kind.as_str())
                .unwrap_or_else(|| guess_node_unit(settings.node_kind.as_str()).unwrap_or_default())
        };
        if !candidates.is_empty() {
            println!("discovered node systemd units:");
            for (i, u) in candidates.iter().enumerate() {
                let marker = if u == &default { " (default)" } else { "" };
                println!("  {}. {}{}", i + 1, u, marker);
            }
        } else {
            println!(
                "no matching systemd units auto-discovered for {}",
                settings.node_kind
            );
        }
        let unit_prompt = match settings.node_kind.as_str() {
            "amaru" => "Amaru node systemd unit (After=/BindsTo=/PartOf= dependency)",
            "haskell" => "Haskell node systemd unit (After=/BindsTo=/PartOf= dependency)",
            other => {
                // Fallback if kind is unexpected; keep wording node-agnostic.
                let _ = other;
                "Node systemd unit (After=/BindsTo=/PartOf= dependency)"
            }
        };
        let chosen = prompt_line(unit_prompt, &default)?;
        settings.node_systemd_unit = normalize_unit_name(&chosen);
    }
    if settings.node_systemd_unit.is_empty() {
        bail!("node_systemd_unit is required so openblockperf restarts with the node");
    }
    if !unit_exists(&settings.node_systemd_unit) {
        println!(
            "warning: unit {} not found under systemd unit files; continuing anyway",
            settings.node_systemd_unit
        );
    }
    println!("node_systemd_unit={}", settings.node_systemd_unit);

    // 3) Log source
    let use_file = if opts.tracer_log_file.is_some() {
        true
    } else if opts.node_unit_name.is_some() && settings.tracer_log_file.is_none() {
        false
    } else {
        let default = if settings.tracer_log_file.is_some() {
            "file"
        } else {
            "journal"
        };
        let raw = prompt_line(
            "Log source (journal = systemd journald, file = JSON logfile)",
            default,
        )?;
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "file" | "f" | "logfile" | "log"
        )
    };

    if use_file {
        if opts.tracer_log_file.is_none() {
            let current = settings
                .tracer_log_file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let path = prompt_line("Absolute path to tracer/node JSON logfile", &current)?;
            if path.trim().is_empty() {
                bail!("logfile mode requires an absolute tracer_log_file path");
            }
            let p = PathBuf::from(path.trim());
            if !p.is_absolute() {
                bail!("tracer_log_file must be absolute: {}", p.display());
            }
            settings.tracer_log_file = Some(p);
        }
        if opts.logfile_host_filter.is_none() {
            let filter = prompt_line(
                "Logfile host filter (JSON host field; empty = accept all lines)",
                &settings.logfile_host_filter,
            )?;
            settings.logfile_host_filter = filter;
        }
        if opts.node_unit_name.is_none() {
            settings.node_unit_name.clear();
        }
    } else {
        settings.tracer_log_file = None;
        if opts.node_unit_name.is_none() {
            let default_journal = journal_prompt_default(settings);
            let journal = prompt_line(
                "Journald unit to read (config node_unit_name)",
                &default_journal,
            )?;
            settings.node_unit_name = journal.trim().to_string();
        }
        if settings.node_unit_name.is_empty() {
            bail!("journal mode requires node_unit_name");
        }
    }

    // 4) Network
    if opts.network.is_none() {
        let current = settings.network.as_str();
        let raw = prompt_line("Cardano network (mainnet|preprod|preview)", current)?;
        settings.network =
            Network::parse(raw.trim()).ok_or_else(|| anyhow::anyhow!("invalid network {raw}"))?;
    }

    // 5) Node name (operator label / X-Hostname)
    if opts.node_name.is_none() {
        prompt_node_name(settings)?;
    } else {
        crate::config::validate_node_name(&settings.node_name)?;
    }

    // 6) Features (each default Yes; operator may opt out)
    prompt_feature_flags(settings)?;

    println!();
    println!("wizard values locked in; doctor runs next.");
    Ok(())
}

fn prompt_node_name(settings: &mut AppSettings) -> Result<()> {
    use crate::config::{sanitize_node_name_candidate, validate_node_name};

    println!();
    println!("### node_name ###");
    println!(
        "Label sent as X-Hostname on registration and telemetry. Backend requires \
         [a-z0-9_-] only (1-64 chars, start/end alphanumeric). Uppercase is rejected."
    );
    loop {
        let default = if validate_node_name(&settings.node_name).is_ok() {
            settings.node_name.clone()
        } else {
            sanitize_node_name_candidate(&settings.node_name)
        };
        let raw = prompt_line("node_name", &default)?;
        let candidate = raw.trim();
        match validate_node_name(candidate) {
            Ok(()) => {
                if is_generic_hostname(candidate) {
                    println!(
                        "warning: {candidate:?} is a generic label. Prefer a unique \
                         per-node hostname (not a container id, image name, or 'relay')."
                    );
                }
                settings.node_name = candidate.to_string();
                return Ok(());
            }
            Err(e) => {
                let suggestion = sanitize_node_name_candidate(candidate);
                println!("Invalid: {e}");
                if suggestion != candidate
                    && confirm_yn(
                        "Use sanitized name",
                        &format!("Suggested node_name: {suggestion}"),
                        "none",
                        true,
                        "Use?",
                    )?
                {
                    settings.node_name = suggestion;
                    return Ok(());
                }
                println!("Please enter a valid node_name.");
            }
        }
    }
}

fn prompt_feature_flags(settings: &mut AppSettings) -> Result<()> {
    use crate::config::CheckUpdates;

    println!();
    println!("### Features ###");
    println!("Choose individually what blockperf should observe for you.");
    println!("Default is Yes; answer n to opt out.");
    println!();

    settings.features.block_sample = confirm_feature(
        "block_sample",
        "Collect block propagation samples (header / fetch / adopt timing).",
        "negligible (log parse already running)",
        true,
    )?;

    let peer_default = settings.features.peer_events;
    settings.features.peer_events = confirm_feature(
        "peer_events",
        "Track peer connection lifecycle (open / temperature / close). \
         Session remotes and handshake fields leave the host. \
         Answer n to opt out; block samples still submit.",
        "low (in-memory peer map)",
        peer_default,
    )?;

    settings.features.node_stats = confirm_feature(
        "node_stats",
        "Periodically collect node process version / RSS and NtN listen endpoints.",
        "negligible (hourly by default)",
        true,
    )?;

    settings.features.host_stats = confirm_feature(
        "host_stats",
        "Periodically collect host CPU / memory / disk usage.",
        "negligible (hourly by default)",
        true,
    )?;

    settings.features.host_bench = confirm_feature(
        "host_bench",
        "Run a short CPU, memory, and disk speed test (about 1 minute). \
         Results are used only for anonymous mainnet comparison of host speed. \
         No extra identity fields are collected. Scores are stored in \
         host-bench.json next to config, not in operator-edited config.json.",
        "about 1 minute once at setup and after each successful update",
        settings.features.host_stats,
    )?;

    // peer_traceroute is not implemented yet; keep off until a future release.
    // if settings.features.peer_events {
    //     settings.features.peer_traceroute = confirm_feature(
    //         "peer_traceroute",
    //         "Enrich peer_events with TCP traceroute toward remotes when available. Requires peer_events.",
    //         "low-moderate (extra probes)",
    //         true,
    //     )?;
    // } else {
    //     settings.features.peer_traceroute = false;
    // }
    settings.features.peer_traceroute = false;
    settings.peer_traceroute_enabled = false;

    println!();
    println!("### obfuscate_internal_ips ###");
    println!(
        "Blockperf always masks every private/internal IP to 0.0.0.0. \
         Optionally list extra public IPs you also want obfuscated."
    );
    println!("Resource impact: none");
    let existing = settings.obfuscate_internal_ips.join(",");
    let raw = prompt_line(
        "Extra public IPs (comma-separated, empty = none)",
        &existing,
    )?;
    settings.obfuscate_internal_ips = raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    println!();
    println!("### check_updates ###");
    println!("Controls GitHub Releases checks for newer blockperf builds.");
    println!("  off     - never check");
    println!("  notify  - log/CLI banner when a newer stable exists (recommended)");
    println!("  auto    - attempt `blockperf update --yes` on newer stable; notify on failure");
    println!("Resource impact: negligible (periodic HTTPS check)");
    let raw = prompt_line(
        "check_updates (off|notify|auto)",
        settings.check_updates.as_str(),
    )?;
    settings.check_updates = CheckUpdates::parse(raw.trim())
        .ok_or_else(|| anyhow::anyhow!("check_updates must be off|notify|auto, got {raw:?}"))?;

    Ok(())
}

fn maybe_install_shell_completion(bin: &Path, assume_yes: bool) -> Result<()> {
    if assume_yes {
        return Ok(());
    }
    if !confirm_feature(
        "Shell tab completion",
        "Install bash completion for `blockperf` (subcommands and flags).",
        "none",
        true,
    )? {
        return Ok(());
    }
    match crate::completions_cmd::install_bash_from_bin(bin) {
        Ok(path) => {
            println!(
                "Wrote bash completion to {}. Open a new shell or `source {}`.",
                path.display(),
                path.display()
            );
        }
        Err(e) => {
            warn_init(&format!("{e}"));
            println!("Could not install completion file; run: sudo blockperf completions bash");
        }
    }
    Ok(())
}

fn warn_init(msg: &str) {
    eprintln!("[WARN] {msg}");
}

fn resolve_node_kind(settings: &mut AppSettings) -> Result<()> {
    if !matches!(settings.node_kind.as_str(), "auto" | "") {
        return Ok(());
    }
    if let Some(k) = detect_node_kind_from_units() {
        settings.node_kind = k;
        println!("unattended: detected node_kind={}", settings.node_kind);
        return Ok(());
    }
    settings.node_kind = "haskell".into();
    println!("unattended: defaulting node_kind=haskell");
    Ok(())
}

fn detect_node_kind_from_units() -> Option<String> {
    let amaru = discover_node_units("amaru");
    let haskell = discover_node_units("haskell");
    match (!amaru.is_empty(), !haskell.is_empty()) {
        (true, false) => Some("amaru".into()),
        (false, true) => Some("haskell".into()),
        _ => None,
    }
}

fn pick_default_node_unit(kind: &str) -> Option<String> {
    let found = discover_node_units(kind);
    if let Some(first) = found.first() {
        return Some(first.clone());
    }
    guess_node_unit(kind)
}

fn guess_node_unit(kind: &str) -> Option<String> {
    match kind {
        "amaru" => Some("amaru.service".into()),
        "haskell" => Some("cardano-node.service".into()),
        _ => None,
    }
}

fn is_generic_hostname(name: &str) -> bool {
    let n = name.trim();
    matches!(n, "amaru" | "relay" | "node" | "cardano" | "cardano-node")
        || (n.len() == 12 && n.chars().all(|c| c.is_ascii_hexdigit()))
}

fn print_post_start_checks(settings: &AppSettings) {
    let listen = crate::listen::derive_listen(settings, None);
    println!();
    println!("### Post-start checks ###");
    if listen.endpoints.is_empty() {
        println!(
            "warning: could not derive NtN listen endpoints (source={}). \
             Samples may fall back to config local_port={}.",
            listen.source, settings.local_port
        );
    } else {
        println!(
            "listen_endpoints={:?} listen_source={}",
            listen.endpoints, listen.source
        );
    }
    if !settings.features.node_stats {
        println!(
            "warning: node_stats refused; listen assignment falls back to client_ip + inventory"
        );
    }
    if !settings.features.host_stats {
        println!("warning: host_stats refused");
    }
    if !settings.features.peer_events {
        println!("warning: peer_events refused; block samples still submit");
    }
}

fn default_journal_unit(kind: &str) -> &'static str {
    match kind {
        "amaru" => "amaru.service",
        _ => "cardano-tracer.service",
    }
}

/// Prefer the node systemd unit just chosen for Amaru journals; keep tracer for Haskell.
fn journal_prompt_default(settings: &AppSettings) -> String {
    if settings.node_kind == "amaru" {
        if !settings.node_systemd_unit.is_empty() {
            return settings.node_systemd_unit.clone();
        }
        if !settings.node_unit_name.is_empty()
            && !is_stock_haskell_journal_unit(&settings.node_unit_name)
        {
            return settings.node_unit_name.clone();
        }
        return default_journal_unit("amaru").into();
    }
    if !settings.node_unit_name.is_empty() {
        return settings.node_unit_name.clone();
    }
    default_journal_unit(settings.node_kind.as_str()).into()
}

fn is_stock_haskell_journal_unit(name: &str) -> bool {
    let n = name.trim();
    n.is_empty()
        || n.eq_ignore_ascii_case("cardano-tracer")
        || n.eq_ignore_ascii_case("cardano-tracer.service")
}

fn normalize_unit_name(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.contains('.') {
        t.to_string()
    } else {
        format!("{t}.service")
    }
}

fn unit_exists(unit: &str) -> bool {
    let output = Command::new("systemctl").args(["cat", unit]).output();
    matches!(output, Ok(o) if o.status.success())
}

/// List candidate node units for the given kind by scanning systemd unit files.
pub fn discover_node_units(kind: &str) -> Vec<String> {
    let Ok(output) = Command::new("systemctl")
        .args([
            "list-unit-files",
            "--type=service",
            "--no-legend",
            "--no-pager",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut seen = Vec::new();
    for line in text.lines() {
        let name = line.split_whitespace().next().unwrap_or("");
        if name.is_empty() || !name.ends_with(".service") {
            continue;
        }
        if name.starts_with("openblockperf") {
            continue;
        }
        // Skip CNTools helper units like cnode-*_*.service noise when possible.
        if name.starts_with("cnode-") && name != "cnode.service" {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let keep = match kind {
            "amaru" => lower.contains("amaru"),
            "haskell" => {
                (lower.contains("cardano") || lower.contains("cnode")) && !lower.contains("amaru")
            }
            _ => lower.contains("amaru") || lower.contains("cardano") || lower.contains("cnode"),
        };
        if keep && !seen.iter().any(|u: &String| u == name) {
            seen.push(name.to_string());
        }
    }
    // Prefer well-known names first.
    seen.sort_by_key(|u| {
        let rank = match u.as_str() {
            "cardano-node.service" | "amaru.service" | "cnode.service" => 0,
            _ if u.contains("cardano-node") || u.contains("amaru") => 1,
            _ => 2,
        };
        (rank, u.clone())
    });
    seen
}

fn print_node_logging_status(
    settings: &AppSettings,
    readiness: Option<&crate::node_logging::LoggingReadiness>,
    apply_node_logging: bool,
) {
    let Some(r) = readiness else {
        println!(
            "  doctor was skipped; node env not assessed. \
             Run `blockperf doctor` after init if unsure about AMARU_TRACE / TraceOptions."
        );
        return;
    };

    let config_findings: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.kind == EvidenceKind::ConfigError)
        .collect();
    let other_findings: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.kind != EvidenceKind::ConfigError && f.kind != EvidenceKind::Ok)
        .collect();

    if config_findings.is_empty() && !r.has_config_error {
        println!(
            "  status: OK (doctor saw usable node logging; init will not change the node unit)."
        );
        if settings.node_kind == "amaru" || r.startup.node_kind == "amaru" {
            println!(
                "  amaru_trace_ok={} filter={:?}",
                r.startup.amaru_trace_ok, r.startup.amaru_trace_filter
            );
        }
        if !other_findings.is_empty() {
            println!("  notes (not blocking apply of openblockperf):");
            for f in other_findings {
                println!("    [{:?}] {}: {}", f.kind, f.topic, f.detail);
                if let Some(a) = &f.next_action {
                    println!("      next: {a}");
                }
            }
        }
        if apply_node_logging {
            println!(
                "  (--apply-node-logging was set, but logging already looks OK; \
                 init still does not rewrite node unit files.)"
            );
        }
        return;
    }

    println!("  status: needs attention on the Cardano node (not openblockperf.service).");
    if apply_node_logging {
        println!(
            "  --apply-node-logging: init prints the recommended env only; \
             it does not rewrite Amaru/Haskell unit files automatically."
        );
    } else {
        println!(
            "  Fix the node env manually (or re-run with --apply-node-logging for the same hints), \
             then restart the node and re-run doctor/init."
        );
    }
    for f in config_findings {
        println!("  finding: [{:?}] {}: {}", f.kind, f.topic, f.detail);
        if let Some(a) = &f.next_action {
            println!("    next: {a}");
        }
    }
    for line in r.suggestions(settings) {
        println!("  suggested: {line}");
    }
}

fn render_config_json(settings: &AppSettings) -> Result<String> {
    let features = &settings.features;
    let v = serde_json::json!({
        "api_key": settings
            .api_key
            .as_ref()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty()),
        "api_url": settings.api_url,
        "api_srv": settings.api_srv,
        "api_request_timeout_ms": settings.api_request_timeout_ms,
        "api_request_retries": settings.api_request_retries,
        "network": settings.network.as_str(),
        "log_level": settings.log_level,
        "node_name": settings.node_name,
        "node_kind": settings.node_kind,
        "node_systemd_unit": settings.node_systemd_unit,
        "node_unit_name": settings.node_unit_name,
        "logfile_host_filter": settings.logfile_host_filter,
        "tracer_log_file": settings.tracer_log_file.as_ref().map(|p| p.display().to_string()),
        "local_addr": settings.local_addr,
        "local_port": settings.local_port,
        "obfuscate_internal_ips": settings.obfuscate_internal_ips,
        "check_updates": settings.check_updates.as_str(),
        "ekg_url": settings.ekg_url,
        "sync_check_enabled": settings.sync_check_enabled,
        "sync_check_interval": settings.sync_check_interval,
        "sync_check_threshold": settings.sync_check_threshold,
        "block_sample_check_interval": settings.block_sample_check_interval,
        "min_age": settings.min_age,
        "peer_event_stable_seconds": settings.peer_event_stable_seconds,
        "peer_signal_ttl_seconds": settings.peer_signal_ttl_seconds,
        "peer_traceroute_enabled": features.peer_traceroute,
        "peer_count_stats_interval": settings.peer_count_stats_interval,
        "peer_prune_idle_seconds": settings.peer_prune_idle_seconds,
        "local_metrics_enabled": settings.local_metrics_enabled,
        "local_metrics_bind": settings.local_metrics_host,
        "local_metrics_port": settings.local_metrics_port,
        "client_edge_poll_interval_secs": settings.client_edge_poll_interval_secs,
        "stats_interval_secs": settings.stats_interval_secs,
        "stats_disk_path": settings.stats_disk_path,
        "features": {
            "block_sample": features.block_sample,
            "peer_events": features.peer_events,
            "node_stats": features.node_stats,
            "host_stats": features.host_stats,
            "host_bench": features.host_bench,
            "peer_traceroute": features.peer_traceroute,
        },
    });
    Ok(serde_json::to_string_pretty(&v)?)
}

fn render_service_unit(
    layout: &InstallLayout,
    opts: &InitOptions,
    settings: &AppSettings,
) -> Result<String> {
    let node = settings.node_systemd_unit.trim();
    // After= for ordering; BindsTo= start/stop with the node; PartOf= also follow restarts.
    // PartOf alone does not start openblockperf again after a plain `systemctl start <node>`.
    let after_bind = if node.is_empty() {
        String::new()
    } else {
        format!("After={node}\nBindsTo={node}\nPartOf={node}\n")
    };
    Ok(format!(
        "[Unit]\n\
         Description=OpenBlockPerf collector\n\
         Documentation=https://github.com/cardano-foundation/openblockperf\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         {after_bind}\
         \n\
         [Service]\n\
         Type=simple\n\
         User={user}\n\
         Group={group}\n\
         WorkingDirectory={install}\n\
         Environment=OPENBLOCKPERF_CONFIG={config}\n\
         ExecStart={bin} --config {config} run\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         TimeoutStopSec=30\n\
         StandardOutput=journal\n\
         StandardError=journal\n\
         SyslogIdentifier=openblockperf\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        user = opts.service_user,
        group = opts.service_group,
        install = layout.install_dir.display(),
        config = layout.config_file.display(),
        bin = layout.bin_path.display(),
    ))
}

fn write_config_atomic(path: &Path, body: &str, opts: &InitOptions) -> Result<()> {
    write_text_atomic(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
        // Best-effort chown to service user.
        let _ = Command::new("chown")
            .args([
                format!("{}:{}", opts.service_user, opts.service_group),
                path.display().to_string(),
            ])
            .status();
    }
    #[cfg(not(unix))]
    {
        let _ = opts;
    }
    Ok(())
}

fn write_text_atomic(path: &Path, body: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body).with_context(|| format!("write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("rename onto {}", path.display()))?;
    Ok(())
}

fn prompt_line(prompt: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        print!("{prompt}: ");
    } else {
        print!("{prompt} [{default}]: ");
    }
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

/// Marked feature step: title → explanation → resource impact → Enable?
fn confirm_feature(title: &str, explain: &str, impact: &str, default_yes: bool) -> Result<bool> {
    confirm_yn(title, explain, impact, default_yes, "Enable?")
}

/// Marked step: title → explanation → resource impact → custom question.
fn confirm_yn(
    title: &str,
    explain: &str,
    impact: &str,
    default_yes: bool,
    question: &str,
) -> Result<bool> {
    println!();
    println!("### {title} ###");
    println!("{explain}");
    println!("Resource impact: {impact}");
    if default_yes {
        print!("{question} [Y/n] ");
    } else {
        print!("{question} [y/N] ");
    }
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let t = line.trim().to_ascii_lowercase();
    if t.is_empty() {
        return Ok(default_yes);
    }
    Ok(matches!(t.as_str(), "y" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_prompt_defaults_to_amaru_systemd_unit() {
        let settings = AppSettings {
            node_kind: "amaru".into(),
            node_systemd_unit: "amaru-r-mainnet.service".into(),
            node_unit_name: "cardano-tracer".into(),
            ..Default::default()
        };
        assert_eq!(journal_prompt_default(&settings), "amaru-r-mainnet.service");
    }

    #[test]
    fn journal_prompt_keeps_haskell_tracer_default() {
        let settings = AppSettings {
            node_kind: "haskell".into(),
            node_systemd_unit: "cardano-node.service".into(),
            node_unit_name: "cardano-tracer".into(),
            ..Default::default()
        };
        assert_eq!(journal_prompt_default(&settings), "cardano-tracer");
    }

    #[test]
    fn unattended_amaru_replaces_stock_tracer_journal() {
        let mut settings = AppSettings {
            node_kind: "amaru".into(),
            node_systemd_unit: "amaru-r-mainnet.service".into(),
            node_unit_name: "cardano-tracer".into(),
            ..Default::default()
        };
        apply_unattended_defaults(&mut settings).unwrap();
        assert_eq!(settings.node_unit_name, "amaru-r-mainnet.service");
    }

    #[test]
    fn unattended_yes_skips_bench_unless_flag() {
        let mut settings = AppSettings::default();
        let opts = InitOptions {
            yes: true,
            bench: false,
            ..Default::default()
        };
        apply_unattended_bench_consent(&mut settings, &opts, false);
        assert!(!settings.features.host_bench);
        assert!(!should_run_init_bench(&opts, &settings));

        let opts_bench = InitOptions {
            yes: true,
            bench: true,
            ..Default::default()
        };
        apply_unattended_bench_consent(&mut settings, &opts_bench, false);
        assert!(settings.features.host_bench);
        assert!(should_run_init_bench(&opts_bench, &settings));
    }

    #[test]
    fn unattended_reinit_keeps_prior_bench_consent() {
        let mut settings = AppSettings::default();
        settings.features.host_bench = true;
        let opts = InitOptions {
            yes: true,
            bench: false,
            ..Default::default()
        };
        apply_unattended_bench_consent(&mut settings, &opts, true);
        assert!(settings.features.host_bench);
        assert!(!should_run_init_bench(&opts, &settings));
    }

    #[test]
    fn rendered_config_has_consent_without_scores() {
        let mut settings = AppSettings::default();
        settings.features.host_bench = true;
        let body = render_config_json(&settings).unwrap();
        assert!(body.contains("\"host_bench\": true"));
        assert!(!body.contains("cpu_single_ms"));
        assert!(!body.contains("score_sha256"));
    }

    #[tokio::test]
    async fn init_dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("opt");
        let log = dir.path().join("empty.json");
        fs::write(&log, b"").unwrap();
        let settings = AppSettings {
            node_kind: "haskell".into(),
            node_systemd_unit: "cardano-node.service".into(),
            tracer_log_file: Some(log),
            ..Default::default()
        };
        let opts = InitOptions {
            install_dir: install.clone(),
            yes: true,
            dry_run: true,
            skip_doctor: false,
            node_systemd_unit: Some("cardano-node.service".into()),
            ..Default::default()
        };
        run_init(settings, opts).await.unwrap();
        assert!(!InstallLayout::from_install_dir(&install)
            .config_file
            .exists());
    }

    #[tokio::test]
    async fn init_apply_writes_config_and_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("opt");
        let log = dir.path().join("a.json");
        fs::write(&log, b"").unwrap();
        let settings = AppSettings {
            node_kind: "amaru".into(),
            sync_check_enabled: false,
            api_key: Some("keep-me".into()),
            tracer_log_file: Some(log),
            ..Default::default()
        };

        let layout = InstallLayout::from_install_dir(&install);
        fs::create_dir_all(&layout.install_dir).unwrap();
        let body = render_config_json(&settings).unwrap();
        write_config_atomic(
            &layout.config_file,
            &body,
            &InitOptions {
                service_user: "root".into(),
                service_group: "root".into(),
                ..Default::default()
            },
        )
        .unwrap();
        layout
            .write_provenance(&InstallProvenance {
                source: BinaryProvenance::LocalBuild,
                version: "0.1.0".into(),
                tag: None,
                recorded_at: None,
            })
            .unwrap();
        let loaded = fs::read_to_string(&layout.config_file).unwrap();
        assert!(loaded.contains("keep-me"));
        assert!(layout.provenance_path.is_file());
    }

    #[test]
    fn service_unit_includes_after_and_partof() {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstallLayout::from_install_dir(dir.path());
        let settings = AppSettings {
            node_systemd_unit: "cardano-node.service".into(),
            ..Default::default()
        };
        let body = render_service_unit(&layout, &InitOptions::default(), &settings).unwrap();
        assert!(body.contains("After=cardano-node.service"));
        assert!(body.contains("BindsTo=cardano-node.service"));
        assert!(body.contains("PartOf=cardano-node.service"));
        assert!(body.contains("After=network-online.target"));
        assert!(body.contains(&format!(
            "WorkingDirectory={}",
            layout.install_dir.display()
        )));
    }

    #[test]
    fn service_unit_omits_partof_when_node_unit_empty() {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstallLayout::from_install_dir(dir.path());
        let settings = AppSettings::default();
        assert!(settings.node_systemd_unit.is_empty());
        let body = render_service_unit(&layout, &InitOptions::default(), &settings).unwrap();
        assert!(!body.contains("PartOf="));
        assert!(!body.contains("BindsTo="));
    }

    #[test]
    fn normalize_unit_appends_service_suffix() {
        assert_eq!(normalize_unit_name("cnode"), "cnode.service");
        assert_eq!(normalize_unit_name("cnode.service"), "cnode.service");
    }
}
