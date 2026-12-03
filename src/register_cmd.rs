//! Shared registration helpers (Calidus challenge signing + config persistence).

use crate::apiclient::ApiClient;
use crate::calidus::load_calidus_skey_file;
use crate::config::{self, AppSettings};
use anyhow::{Context, Result};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct CalidusRegisterOutcome {
    pub api_key: String,
    pub challenge_len: usize,
    pub challenge_prefix: String,
    pub key_kind: String,
    pub pubkey_hex: String,
    pub signature_hex: String,
    pub submit_url: Option<String>,
}

/// Request challenge, sign with Calidus skey, submit; return issued API key + diagnostics.
pub async fn register_calidus(
    api: &mut ApiClient,
    pool_id: &str,
    calidus_skey: &Path,
) -> Result<CalidusRegisterOutcome> {
    let submit_url = api
        .selected_base_url()
        .map(|base| format!("{base}registration/calidus/submit"));
    let challenge = api.request_calidus_challenge(pool_id).await?;
    let challenge_prefix: String = challenge.chars().take(16).collect();
    let key = load_calidus_skey_file(calidus_skey)?;
    let signature_hex = key.sign_challenge(&challenge);
    let api_key = api.submit_calidus(pool_id, &signature_hex).await?;
    Ok(CalidusRegisterOutcome {
        api_key,
        challenge_len: challenge.len(),
        challenge_prefix,
        key_kind: key.kind().as_str().to_string(),
        pubkey_hex: key.public_key_hex(),
        signature_hex,
        submit_url,
    })
}

/// Print diagnostics + success block; optionally persist `api_key` into config.
pub fn report_calidus_success(
    outcome: &CalidusRegisterOutcome,
    calidus_skey: &Path,
    config_path: Option<&Path>,
) -> Result<()> {
    println!();
    println!("Calidus registration diagnostics");
    println!("--------------------------------");
    if let Some(url) = &outcome.submit_url {
        println!("submit URL:  {url}");
    }
    println!(
        "challenge:   len={} prefix={}...",
        outcome.challenge_len, outcome.challenge_prefix
    );
    println!("sign bytes:  UTF-8 challenge string (not hex-decoded; not pool+challenge)");
    println!(
        "skey:        {} (kind={}, pubkey={})",
        calidus_skey.display(),
        outcome.key_kind,
        outcome.pubkey_hex
    );
    println!("signature:   {}", outcome.signature_hex);

    println!();
    println!("Registration succeeded.");
    println!();
    println!("API key:");
    println!("  {}", outcome.api_key);
    println!();

    match config_path {
        Some(path) => {
            config::upsert_api_key(path, &outcome.api_key)
                .with_context(|| format!("store api_key in {}", path.display()))?;
            println!("Stored as \"api_key\" in:");
            println!("  {}", path.display());
            println!();
            println!("Restart the collector so it reloads the key:");
            println!("  systemctl restart openblockperf.service");
        }
        None => {
            println!("Config path unknown; key was NOT written automatically.");
            println!("Add it to your install config as \"api_key\", for example:");
            println!("  /opt/cardano/openblockperf/config.json");
            println!("Or re-run with --config /path/to/config.json (or OPENBLOCKPERF_CONFIG).");
        }
    }
    Ok(())
}

/// Run Calidus registration using current settings (network / SRV / api_url).
pub async fn register_calidus_with_settings(
    settings: &AppSettings,
    pool_id: &str,
    calidus_skey: &Path,
) -> Result<CalidusRegisterOutcome> {
    let mut api = ApiClient::new(settings.clone(), false).await?;
    if let Some(url) = api.selected_base_url() {
        println!("API URL: {url}");
    }
    register_calidus(&mut api, pool_id, calidus_skey).await
}
