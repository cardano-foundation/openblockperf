//! OpenBlockPerf CLI (`blockperf`).

use anyhow::{anyhow, bail, Result};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use openblockperf::apiclient::ApiClient;
use openblockperf::app::{Blockperf, CLIENT_VERSION};
use openblockperf::config::{
    env_filter_for_settings, load_settings, validate_node_name, CliOverrides,
};
use openblockperf::doctor::{default_service_config_path, run_doctor, DoctorOptions};
use openblockperf::init_cmd::{run_init, InitOptions};
use openblockperf::install_paths::{BinaryProvenance, InstallLayout, DEFAULT_INSTALL_DIR};
use openblockperf::register_cmd::{register_calidus_with_settings, report_calidus_success};
use openblockperf::release_check::print_cli_update_banner;
use openblockperf::update_cmd::{run_update, UpdateOptions};
use std::path::PathBuf;
use tracing::info;

#[derive(Parser, Debug)]
#[command(
    name = "blockperf",
    version = CLIENT_VERSION,
    about = "OpenBlockPerf client"
)]
struct Cli {
    /// Path to config JSON/YAML (OPENBLOCKPERF_CONFIG)
    #[arg(long, env = "OPENBLOCKPERF_CONFIG")]
    config: Option<PathBuf>,

    #[arg(long, env = "OPENBLOCKPERF_NETWORK")]
    network: Option<String>,

    #[arg(long, env = "OPENBLOCKPERF_API_URL")]
    api_url: Option<String>,

    #[arg(long, env = "OPENBLOCKPERF_API_KEY")]
    api_key: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Print version
    Version,
    /// Run the long-lived telemetry service
    Run {
        #[arg(long, env = "OPENBLOCKPERF_NODE_UNIT_NAME")]
        node_unit_name: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_TRACER_LOG_FILE")]
        tracer_log_file: Option<PathBuf>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_KIND")]
        node_kind: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_LOGFILE_HOST_FILTER")]
        logfile_host_filter: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_SYSTEMD_UNIT")]
        node_systemd_unit: Option<String>,
    },
    /// Read-only local diagnostics (no registration / telemetry)
    Doctor {
        #[arg(long, default_value_t = 900)]
        window: u64,
        #[arg(long, default_value_t = 2000)]
        max_lines: usize,
        /// Follow the log source live for SECS seconds (default 30 if flag is set without a value)
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "30",
            value_name = "SECS"
        )]
        follow: Option<u64>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_UNIT_NAME")]
        node_unit_name: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_TRACER_LOG_FILE")]
        tracer_log_file: Option<PathBuf>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_KIND")]
        node_kind: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_LOGFILE_HOST_FILTER")]
        logfile_host_filter: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_SYSTEMD_UNIT")]
        node_systemd_unit: Option<String>,
    },
    /// Interactive / unattended setup (uses doctor diagnostics)
    Init {
        #[arg(long, default_value = DEFAULT_INSTALL_DIR)]
        install_dir: PathBuf,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        skip_doctor: bool,
        #[arg(long)]
        apply_node_logging: bool,
        #[arg(long)]
        service_user: Option<String>,
        #[arg(long)]
        service_group: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_NAME")]
        node_name: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_UNIT_NAME")]
        node_unit_name: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_TRACER_LOG_FILE")]
        tracer_log_file: Option<PathBuf>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_KIND")]
        node_kind: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_LOGFILE_HOST_FILTER")]
        logfile_host_filter: Option<String>,
        #[arg(long, env = "OPENBLOCKPERF_NODE_SYSTEMD_UNIT")]
        node_systemd_unit: Option<String>,
        /// Calidus pool id (bech32); with --calidus-skey, init registers and stores api_key
        #[arg(long)]
        pool_id: Option<String>,
        /// Path to Calidus signing key; with --pool-id, init registers and stores api_key
        #[arg(long)]
        calidus_skey: Option<PathBuf>,
        /// Record provenance as local-build (installer LOCAL_BINARY path)
        #[arg(long)]
        local_build: bool,
        /// Unattended: also run the host performance bench (skipped by `init --yes` otherwise)
        #[arg(long)]
        bench: bool,
    },
    /// Run the consented host CPU/memory/disk bench and submit if possible
    HostBench {
        #[arg(long, default_value = DEFAULT_INSTALL_DIR)]
        install_dir: PathBuf,
    },
    /// Upgrade the managed binary (shared path for shell --update)
    Update {
        #[arg(long, default_value = DEFAULT_INSTALL_DIR)]
        install_dir: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        version: Option<String>,
        /// Directory with local release-shaped artifacts (tar.gz + SHA256SUMS or blockperf)
        #[arg(long)]
        local_artifact_dir: Option<PathBuf>,
        #[arg(long)]
        allow_replace_local: bool,
        /// Allow installing a -beta / GitHub prerelease
        #[arg(long)]
        allow_beta: bool,
    },
    /// Register via Calidus challenge signing
    RegisterCalidus {
        #[arg(long)]
        pool_id: String,
        #[arg(long)]
        calidus_skey: PathBuf,
    },
    /// Register an ApiKey bound to this relay's public IP(s)
    RegisterIp {
        #[arg(long)]
        force_renewal: bool,
        #[arg(long)]
        update_ip: bool,
    },
    /// Request a one-time web access token for the manage UI (prints once; not stored)
    WebAccessToken {
        /// Skip the confirmation prompt
        #[arg(long)]
        yes: bool,
    },
    /// Install shell tab-completion (default) or print the script with --stdout
    Completions {
        /// Shell to generate for (default: bash)
        #[arg(value_enum, default_value_t = Shell::Bash)]
        shell: Shell,
        /// Print the completion script to stdout instead of installing it
        #[arg(long)]
        stdout: bool,
    },
}

fn overrides_from(
    cli: &Cli,
    node_unit_name: Option<String>,
    tracer_log_file: Option<PathBuf>,
    node_kind: Option<String>,
    logfile_host_filter: Option<String>,
    node_systemd_unit: Option<String>,
) -> CliOverrides {
    CliOverrides {
        network: cli.network.clone(),
        api_url: cli.api_url.clone(),
        api_key: cli.api_key.clone(),
        node_unit_name,
        tracer_log_file,
        node_kind,
        logfile_host_filter,
        node_systemd_unit,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match &cli.command {
        Commands::Version => {
            println!("openblockperf {CLIENT_VERSION}");
            return Ok(());
        }
        Commands::Completions { shell, stdout } => {
            return openblockperf::completions_cmd::run_completions(
                Cli::command(),
                *shell,
                *stdout,
            );
        }
        Commands::Update {
            install_dir,
            check,
            yes,
            version,
            local_artifact_dir,
            allow_replace_local,
            allow_beta,
        } => {
            // Lightweight default filter for update path (no config required).
            let _ = tracing_subscriber::fmt()
                .with_env_filter(env_filter_for_settings("warn")?)
                .try_init();
            return run_update(UpdateOptions {
                install_dir: install_dir.clone(),
                check_only: *check,
                yes: *yes,
                version: version.clone(),
                local_artifact_dir: local_artifact_dir.clone(),
                allow_replace_local: *allow_replace_local,
                allow_beta: *allow_beta,
                github_repo: "cardano-foundation/openblockperf".into(),
                skip_version_smoke: false,
            })
            .await;
        }
        _ => {}
    }

    let (node_unit_name, tracer_log_file, node_kind, logfile_host_filter, node_systemd_unit) =
        match &cli.command {
            Commands::Run {
                node_unit_name,
                tracer_log_file,
                node_kind,
                logfile_host_filter,
                node_systemd_unit,
            }
            | Commands::Doctor {
                node_unit_name,
                tracer_log_file,
                node_kind,
                logfile_host_filter,
                node_systemd_unit,
                ..
            }
            | Commands::Init {
                node_unit_name,
                tracer_log_file,
                node_kind,
                logfile_host_filter,
                node_systemd_unit,
                ..
            } => (
                node_unit_name.clone(),
                tracer_log_file.clone(),
                node_kind.clone(),
                logfile_host_filter.clone(),
                node_systemd_unit.clone(),
            ),
            _ => (None, None, None, None, None),
        };

    let config_path = cli.config.clone().or_else(|| {
        if let Commands::HostBench { install_dir } = &cli.command {
            let p = install_dir.join("config.json");
            if p.is_file() {
                return Some(p);
            }
        }
        matches!(
            cli.command,
            Commands::Doctor { .. }
                | Commands::Run { .. }
                | Commands::HostBench { .. }
                | Commands::RegisterCalidus { .. }
                | Commands::RegisterIp { .. }
                | Commands::WebAccessToken { .. }
        )
        .then(|| {
            let p = default_service_config_path();
            p.is_file().then_some(p)
        })
        .flatten()
    });

    let overrides = overrides_from(
        &cli,
        node_unit_name,
        tracer_log_file,
        node_kind,
        logfile_host_filter,
        node_systemd_unit,
    );
    let settings = load_settings(config_path.as_deref(), overrides.clone())?;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter_for_settings(&settings.log_level)?)
        .try_init();

    // Best-effort update banner on interactive CLI commands (not on `run`),
    // gated by check_updates (default notify).
    if !matches!(
        cli.command,
        Commands::Run { .. } | Commands::Version | Commands::HostBench { .. }
    )
        && settings.check_updates != openblockperf::config::CheckUpdates::Off
    {
        print_cli_update_banner().await;
    }

    match cli.command {
        Commands::Version | Commands::Update { .. } | Commands::Completions { .. } => {
            unreachable!()
        }
        Commands::Run { .. } => {
            let mut settings = settings;
            if let Some(path) = config_path.as_deref() {
                match openblockperf::config_migrate::apply_missing_defaults(path) {
                    Ok(audit) if !audit.is_empty() => {
                        audit.print_applied();
                        settings = load_settings(Some(path), overrides.clone())?;
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "config migrate on start failed"),
                }
            }
            info!(
                network = settings.network.as_str(),
                node = %settings.node_name,
                log_level = %settings.log_level,
                "starting blockperf"
            );
            let sidecar = openblockperf::host_bench::sidecar_for_runtime(config_path.as_deref());
            let submit_settings = settings.clone();
            let sidecar_submit = sidecar.clone();
            tokio::spawn(async move {
                let _ = openblockperf::host_bench::submit_pending_bench(
                    &submit_settings,
                    &sidecar_submit,
                )
                .await;
            });
            if settings.features.host_bench
                && openblockperf::host_bench::sidecar_needs_run(&sidecar, CLIENT_VERSION)
            {
                let bench_settings = settings.clone();
                let install_dir = sidecar
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from(DEFAULT_INSTALL_DIR));
                tokio::spawn(async move {
                    if let Err(e) = openblockperf::host_bench::run_persist_and_maybe_submit(
                        &bench_settings,
                        &install_dir,
                        CLIENT_VERSION,
                    )
                    .await
                    {
                        tracing::warn!(error = %e, "host bench on start failed");
                    }
                });
            }
            Blockperf::new(settings).start().await
        }
        Commands::HostBench { install_dir } => {
            openblockperf::host_bench::run_host_bench_cmd(settings, &install_dir).await
        }
        Commands::Doctor {
            window,
            max_lines,
            follow,
            ..
        } => {
            let report = run_doctor(
                &settings,
                DoctorOptions {
                    window_secs: window,
                    max_lines,
                    follow_secs: follow,
                    force_file: None,
                    interactive: true,
                },
            )
            .await?;
            report.print_human();
            if let Some(path) = config_path.as_deref() {
                match openblockperf::config_migrate::audit_config_file(path) {
                    Ok(audit) => audit.print_doctor(path),
                    Err(e) => println!("  config_keys: could not audit {}: {e}", path.display()),
                }
            } else {
                println!("  config_file: (none loaded; pass --config to audit keys)");
            }
            Ok(())
        }
        Commands::Init {
            install_dir,
            yes,
            dry_run,
            skip_doctor,
            apply_node_logging,
            service_user,
            service_group,
            local_build,
            node_name,
            node_unit_name,
            tracer_log_file,
            node_kind,
            logfile_host_filter,
            node_systemd_unit,
            pool_id,
            calidus_skey,
            bench,
            ..
        } => {
            let mut init_opts = InitOptions {
                install_dir,
                yes,
                dry_run,
                skip_doctor,
                apply_node_logging,
                bench,
                node_name,
                node_unit_name,
                tracer_log_file,
                node_kind,
                logfile_host_filter,
                node_systemd_unit,
                network: cli.network.clone(),
                api_key: cli.api_key.clone(),
                pool_id,
                calidus_skey,
                binary_source: if local_build {
                    BinaryProvenance::LocalBuild
                } else {
                    BinaryProvenance::OfficialRelease
                },
                binary_version: CLIENT_VERSION.to_string(),
                ..Default::default()
            };
            if let Some(u) = service_user {
                init_opts.service_user = u;
            }
            if let Some(g) = service_group {
                init_opts.service_group = g;
            }
            // Prefer existing install config when --config omitted.
            let mut settings = settings;
            let layout = InstallLayout::from_install_dir(&init_opts.install_dir);
            if cli.config.is_none() && layout.config_file.is_file() {
                openblockperf::config::apply_config_file(&mut settings, &layout.config_file)?;
            }
            run_init(settings, init_opts).await
        }
        Commands::RegisterCalidus {
            pool_id,
            calidus_skey,
        } => {
            let outcome =
                register_calidus_with_settings(&settings, &pool_id, &calidus_skey).await?;
            report_calidus_success(&outcome, &calidus_skey, config_path.as_deref())?;
            println!("API_KEY={}", outcome.api_key);
            Ok(())
        }
        Commands::RegisterIp {
            force_renewal,
            update_ip,
        } => {
            if force_renewal && update_ip {
                bail!("You cant provide --force-renewal and --update-ip together!");
            }
            if update_ip
                && settings
                    .api_key
                    .as_ref()
                    .filter(|k| !k.is_empty())
                    .is_none()
            {
                bail!(
                    "--update-ip requires an existing api_key in the config file \
                     or OPENBLOCKPERF_API_KEY."
                );
            }
            validate_node_name(&settings.node_name)?;
            println!(
                "Using node_name / X-Hostname: {:?} (must match [a-z0-9_-], 1-64 chars)",
                settings.node_name
            );
            let mut api = ApiClient::new(settings, false).await?;
            if let Some(url) = api.selected_base_url() {
                println!("API URL: {url}");
            }
            let (response, proofs, used_legacy) = api.register_ip(force_renewal, update_ip).await?;
            for (family, label) in [("v4", "IPv4"), ("v6", "IPv6")] {
                match proofs.get(family) {
                    Some(proof) => {
                        let detected = proof
                            .ip
                            .as_ref()
                            .map(|ip| format!(" (detected {ip})"))
                            .unwrap_or_default();
                        println!("{label} proof accepted{detected}");
                        let ip_value = proof.ip.as_deref().unwrap_or("validated");
                        println!("RELAY_IP_{}={ip_value}", family.to_ascii_uppercase());
                    }
                    None => println!("{label} proof unavailable"),
                }
            }
            if used_legacy {
                eprintln!(
                    "Fell back to legacy single-stack registration. \
                     The other address family may get 401 until you re-run with working proofs."
                );
            } else if proofs.len() == 1 {
                eprintln!(
                    "Only one address family was proven. \
                     The other family may get 401 until you run --update-ip with both proofs."
                );
            }
            let apikey = response
                .apikey
                .filter(|k| !k.is_empty())
                .ok_or_else(|| anyhow!("No registration response / apikey from API"))?;
            println!();
            println!("Registration succeeded.");
            println!();
            println!("API key:");
            println!("  {apikey}");
            println!();
            if let Some(path) = config_path.as_deref() {
                openblockperf::config::upsert_api_key(path, &apikey)?;
                println!("Stored as \"api_key\" in:");
                println!("  {}", path.display());
                println!();
                println!("Restart the collector so it reloads the key:");
                println!("  systemctl restart openblockperf.service");
            } else {
                println!("Config path unknown; key was NOT written automatically.");
                println!("Add it to config.json as \"api_key\", or re-run with --config.");
            }
            if let Some(ips) = response.ipaddress {
                println!();
                println!("IP: {ips}");
            }
            println!("API_KEY={apikey}");
            Ok(())
        }
        Commands::WebAccessToken { yes } => {
            if settings
                .api_key
                .as_ref()
                .filter(|k| !k.is_empty())
                .is_none()
            {
                bail!(
                    "web-access-token requires an api_key. Run `blockperf register-ip` or \
                     `blockperf register-calidus` first."
                );
            }
            validate_node_name(&settings.node_name)?;
            if !yes {
                eprint!(
                    "Request a new web access token? This invalidates any previous token \
                     for this API key. [y/N]: "
                );
                use std::io::{self, Write};
                io::stderr().flush().ok();
                let mut line = String::new();
                io::stdin().read_line(&mut line)?;
                let ok = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
                if !ok {
                    bail!("Aborted.");
                }
            }
            let network = settings.network.as_str().to_string();
            let mut api = ApiClient::new(settings, false).await?;
            if let Some(url) = api.selected_base_url() {
                eprintln!("API URL: {url}");
            }
            let resp = api.request_web_access_token().await?;
            println!("WEB_ACCESS_TOKEN={}", resp.token);
            println!("MANAGE_URL=https://network.cardano.org/{network}/manage");
            if let Some(exp) = resp.expires_at.as_ref().filter(|s| !s.is_empty()) {
                println!("EXPIRES_AT={exp}");
            }
            eprintln!(
                "This token is shown once and is not written to config. It grants SPO-scoped \
                 web insights for pools/relays bound to this API key. Store it securely."
            );
            Ok(())
        }
    }
}
