//! OpenBlockPerf CLI (`blockperf`).

use anyhow::{anyhow, bail, Result};
use clap::{Parser, Subcommand};
use openblockperf::apiclient::ApiClient;
use openblockperf::app::{Blockperf, CLIENT_VERSION};
use openblockperf::calidus::sign_challenge_from_skey_file;
use openblockperf::config::{load_settings, CliOverrides};
use std::path::PathBuf;
use tracing::info;
use tracing_subscriber::EnvFilter;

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
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let cli = Cli::parse();

    let overrides = CliOverrides {
        network: cli.network.clone(),
        api_url: cli.api_url.clone(),
        api_key: cli.api_key.clone(),
        node_unit_name: match &cli.command {
            Commands::Run { node_unit_name, .. } => node_unit_name.clone(),
            _ => None,
        },
        tracer_log_file: match &cli.command {
            Commands::Run {
                tracer_log_file, ..
            } => tracer_log_file.clone(),
            _ => None,
        },
        node_kind: match &cli.command {
            Commands::Run { node_kind, .. } => node_kind.clone(),
            _ => None,
        },
    };

    let settings = load_settings(cli.config.as_deref(), overrides)?;

    match cli.command {
        Commands::Version => {
            println!("openblockperf {CLIENT_VERSION}");
            Ok(())
        }
        Commands::Run { .. } => {
            info!(
                network = settings.network.as_str(),
                node = %settings.node_name,
                "starting blockperf"
            );
            Blockperf::new(settings).start().await
        }
        Commands::RegisterCalidus {
            pool_id,
            calidus_skey,
        } => {
            let mut api = ApiClient::new(settings, false).await?;
            if let Some(url) = api.selected_base_url() {
                println!("API URL: {url}");
            }
            let challenge = api.request_calidus_challenge(&pool_id).await?;
            let signature = sign_challenge_from_skey_file(&calidus_skey, &challenge)?;
            let apikey = api.submit_calidus(&pool_id, &signature).await?;
            println!("API_KEY={apikey}");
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
            println!("API_KEY={apikey}");
            if let Some(ips) = response.ipaddress {
                println!("IP: {ips}");
            }
            Ok(())
        }
    }
}
