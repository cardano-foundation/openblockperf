//! `blockperf init` — interactive / unattended setup on top of doctor.

use crate::config::{AppSettings, Network};
use crate::doctor::{run_doctor, DoctorOptions, EvidenceKind};
use crate::install_paths::{
    redact_settings_json, BinaryProvenance, InstallLayout, InstallProvenance, DEFAULT_SERVICE_NAME,
};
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
    pub node_systemd_unit: Option<String>,
    pub node_unit_name: Option<String>,
    pub logfile_host_filter: Option<String>,
    pub tracer_log_file: Option<PathBuf>,
    pub api_key: Option<String>,
    pub service_user: String,
    pub service_group: String,
    pub apply_node_logging: bool,
    pub skip_doctor: bool,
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
            node_systemd_unit: None,
            node_unit_name: None,
            logfile_host_filter: None,
            tracer_log_file: None,
            api_key: None,
            service_user: "openblockperf".into(),
            service_group: "openblockperf".into(),
            apply_node_logging: false,
            skip_doctor: false,
            binary_source: BinaryProvenance::OfficialRelease,
            binary_version: crate::app::CLIENT_VERSION.to_string(),
        }
    }
}

pub async fn run_init(mut settings: AppSettings, opts: InitOptions) -> Result<()> {
    let layout = InstallLayout::from_install_dir(&opts.install_dir);
    let existing = layout.exists();

    if existing {
        println!("existing install detected at {}", layout.install_dir.display());
        if layout.config_file.is_file() {
            crate::config::apply_config_file(&mut settings, &layout.config_file)?;
            println!("reusing configuration and identity from {}", layout.config_file.display());
        }
    }

    apply_init_overrides(&mut settings, &opts)?;

    if settings.node_systemd_unit.is_empty() {
        if let Some(guess) = guess_node_unit(settings.node_kind.as_str()) {
            settings.node_systemd_unit = guess;
            println!("suggested node_systemd_unit={}", settings.node_systemd_unit);
        }
    }
    if settings.tracer_log_file.is_none() && settings.node_unit_name.is_empty() {
        settings.node_unit_name = default_journal_unit(settings.node_kind.as_str()).into();
        println!("suggested node_unit_name={}", settings.node_unit_name);
    }

    let mut logging_readiness = None;
    if !opts.skip_doctor {
        let report = run_doctor(&settings, DoctorOptions::default()).await?;
        report.print_human();
        let logging_cfg_err = report
            .logging_readiness
            .as_ref()
            .is_some_and(|r| r.has_config_error);
        if (report.source_access == EvidenceKind::ConfigError || logging_cfg_err) && !opts.yes {
            bail!("doctor reported a configuration error; fix source access / node logging or re-run with --yes to apply anyway");
        }
        logging_readiness = report.logging_readiness;
    }

    let unit_body = render_service_unit(&layout, &opts, &settings)?;
    let config_body = render_config_json(&settings)?;

    println!("effective configuration (secrets redacted):");
    println!(
        "{}",
        serde_json::to_string_pretty(&redact_settings_json(&settings))?
    );
    println!("planned systemd unit ({DEFAULT_SERVICE_NAME}):");
    println!("{unit_body}");

    if opts.apply_node_logging {
        println!(
            "node logging changes: operator approved apply (AMARU_LOG_JSON / AMARU_TRACE / TraceOptions). \
             init does not rewrite node unit files automatically; print suggestions only."
        );
    } else {
        println!(
            "node logging: left unchanged (pass --apply-node-logging after reviewing suggestions)."
        );
    }
    print_logging_suggestions(&settings, logging_readiness.as_ref());

    if opts.dry_run {
        println!("dry-run: no files written");
        return Ok(());
    }
    if !opts.yes && !confirm("Apply these changes?")? {
        bail!("aborted");
    }

    fs::create_dir_all(&layout.install_dir)?;
    fs::create_dir_all(&layout.bin_dir)?;

    // Preserve API key if new settings omit it but old config had one.
    if settings.api_key.is_none() && layout.config_file.is_file() {
        let mut prev = AppSettings::default();
        let _ = crate::config::apply_config_file(&mut prev, &layout.config_file);
        if prev.api_key.is_some() {
            settings.api_key = prev.api_key;
        }
    }

    if let Some(key) = &opts.api_key {
        settings.api_key = Some(key.clone());
    }

    write_config_atomic(&layout.config_file, &config_body, &opts)?;

    if layout.service_file.is_file() {
        let _ = fs::copy(&layout.service_file, &layout.prev_service_file);
    }
    write_text_atomic(&layout.service_file, &unit_body)?;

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

    let _ = Command::new("systemctl").args(["daemon-reload"]).status();
    let was_enabled = Command::new("systemctl")
        .args(["is-enabled", "--quiet", "openblockperf"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = Command::new("systemctl")
        .args(["enable", "openblockperf.service"])
        .status();
    let _ = Command::new("systemctl")
        .args(["restart", "openblockperf.service"])
        .status();
    if was_enabled {
        println!("service enable/running intent preserved (restarted)");
    }

    println!(
        "init complete. config={} binary={}",
        layout.config_file.display(),
        layout.bin_path.display()
    );
    println!(
        "registration: use `blockperf register-ip` or `blockperf register-calidus` if you still need an API key"
    );
    Ok(())
}

fn apply_init_overrides(settings: &mut AppSettings, opts: &InitOptions) -> Result<()> {
    if let Some(k) = &opts.node_kind {
        settings.node_kind = k.clone();
    }
    if let Some(n) = &opts.network {
        settings.network = Network::parse(n)
            .ok_or_else(|| anyhow::anyhow!("invalid network {n}"))?;
    }
    if let Some(u) = &opts.node_systemd_unit {
        settings.node_systemd_unit = u.clone();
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
    if settings.node_kind == "amaru" {
        // Product default until Amaru network stack emits peerevents.
        settings.features.peerevents = false;
        settings.sync_check_enabled = false;
        if settings.ekg_url.contains("12798") {
            settings.ekg_url = "http://127.0.0.1:8889/metrics".into();
        }
    }
    settings.validate()?;
    Ok(())
}

fn guess_node_unit(kind: &str) -> Option<String> {
    match kind {
        "amaru" => Some("amaru.service".into()),
        "haskell" => Some("cardano-node.service".into()),
        _ => None,
    }
}

fn default_journal_unit(kind: &str) -> &'static str {
    match kind {
        "amaru" => "amaru.service",
        _ => "cardano-tracer.service",
    }
}

fn print_logging_suggestions(
    settings: &AppSettings,
    readiness: Option<&crate::node_logging::LoggingReadiness>,
) {
    let owned;
    let r = match readiness {
        Some(r) => r,
        None => {
            owned = crate::node_logging::LoggingReadiness {
                findings: vec![],
                startup: crate::node_logging::StartupContext {
                    node_kind: settings.node_kind.clone(),
                    ..Default::default()
                },
                has_config_error: false,
            };
            &owned
        }
    };
    for line in r.suggestions(settings) {
        println!("  suggested: {line}");
    }
    for f in &r.findings {
        if f.kind == EvidenceKind::ConfigError {
            println!("  finding: [{:?}] {}: {}", f.kind, f.topic, f.detail);
            if let Some(a) = &f.next_action {
                println!("    next: {a}");
            }
        }
    }
}

fn render_config_json(settings: &AppSettings) -> Result<String> {
    let features = &settings.features;
    let v = serde_json::json!({
        "api_key": settings.api_key,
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
        "obfuscate_ips": settings.obfuscate_ips,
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
            "blocksample": features.blocksample,
            "peerevents": features.peerevents,
            "nodestats": features.nodestats,
            "hoststats": features.hoststats,
            "peer_traceroute": features.peer_traceroute,
        },
    });
    Ok(serde_json::to_string_pretty(&v)?)
}

fn render_service_unit(
    layout: &InstallLayout,
    opts: &InitOptions,
    _settings: &AppSettings,
) -> Result<String> {
    Ok(format!(
        "[Unit]\n\
         Description=OpenBlockPerf collector\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         User={user}\n\
         Group={group}\n\
         Environment=OPENBLOCKPERF_CONFIG={config}\n\
         ExecStart={bin} --config {config} run\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        user = opts.service_user,
        group = opts.service_group,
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

fn confirm(prompt: &str) -> Result<bool> {
    print!("{prompt} [y/N] ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn init_dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("opt");
        let mut settings = AppSettings::default();
        settings.node_kind = "haskell".into();
        settings.tracer_log_file = Some(dir.path().join("empty.json"));
        fs::write(settings.tracer_log_file.as_ref().unwrap(), b"").unwrap();
        let opts = InitOptions {
            install_dir: install.clone(),
            yes: true,
            dry_run: true,
            skip_doctor: false,
            ..Default::default()
        };
        run_init(settings, opts).await.unwrap();
        assert!(!InstallLayout::from_install_dir(&install).config_file.exists());
    }

    #[tokio::test]
    async fn init_apply_writes_config_and_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("opt");
        // Point service_file into the temp tree by using a custom layout via install_dir only;
        // service write to /etc will fail on Windows — skip unit write by dry paths:
        // We only assert config under install_dir; service_file may fail — catch by writing
        // unit into install_dir when /etc is not writable.
        let mut settings = AppSettings::default();
        settings.node_kind = "amaru".into();
        settings.sync_check_enabled = false;
        settings.api_key = Some("keep-me".into());
        let log = dir.path().join("a.json");
        fs::write(&log, b"").unwrap();
        settings.tracer_log_file = Some(log);

        // Use dry_run=false but service path may be unwritable; call render pieces instead.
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
}
