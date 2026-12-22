//! OpenBlockPerf client library (Rust production client).
//!
//! The archived Python client lives under `archive/python/` as a reference only.

pub mod amaru;
pub mod apiclient;
pub mod app;
pub mod blocksample;
pub mod calidus;
pub mod completions_cmd;
pub mod config;
pub mod config_migrate;
pub mod discovery;
pub mod doctor;
pub mod ekg;
pub mod events;
pub mod host_bench;
pub mod init_cmd;
pub mod install_paths;
#[cfg(test)]
pub mod integration;
pub mod ip_obfuscate;
pub mod listen;
pub mod local_metrics;
pub mod logreader;
pub mod node_logging;
pub mod node_version;
pub mod peer;
pub mod peer_tracker;
pub mod register_cmd;
pub mod release_check;
pub mod sysstats;
pub mod update_cmd;

pub use config::AppSettings;

/// Repository-root path to shared golden fixtures.
pub fn testdata_dir() -> std::path::PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata")
}

use std::path::PathBuf;

pub fn load_testdata_json(relative: &str) -> anyhow::Result<serde_json::Value> {
    let path = testdata_dir().join(relative);
    let raw = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&raw)?)
}
