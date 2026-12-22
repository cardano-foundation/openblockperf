//! App settings and config file loading (JSON / YAML).
//!
//! Precedence: defaults < config file < environment < CLI flags.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    #[default]
    Mainnet,
    Preprod,
    Preview,
}

impl Network {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Preprod => "preprod",
            Self::Preview => "preview",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "mainnet" => Some(Self::Mainnet),
            "preprod" => Some(Self::Preprod),
            "preview" => Some(Self::Preview),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NetworkConfig {
    pub magic: u64,
    pub starttime: i64,
}

impl Network {
    pub fn config(self) -> NetworkConfig {
        match self {
            Self::Mainnet => NetworkConfig {
                magic: 764_824_073,
                starttime: 1_591_566_291,
            },
            Self::Preprod => NetworkConfig {
                magic: 1,
                starttime: 1_654_041_600,
            },
            Self::Preview => NetworkConfig {
                magic: 2,
                starttime: 1_666_656_000,
            },
        }
    }
}

pub const DEFAULT_API_SRV: &str = "_obpf._tcp.network.cardano.org";

/// Backend `X-Hostname` / `node_name` rule (registration + telemetry).
/// Matches: 1–64 chars, `[a-z0-9_-]`, start and end alphanumeric.
pub fn validate_node_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 {
        bail!(
            "node_name must be 1..=64 characters (got len {}); \
             allowed: [a-z0-9_-], start/end alphanumeric",
            n.len()
        );
    }
    if n == "localhost" || n.ends_with(".local") || n.ends_with("-local") {
        bail!(
            "node_name {n:?} is not a stable relay hostname; \
             use a unique lowercase label such as the machine hostname"
        );
    }
    let bytes = n.as_bytes();
    let start_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let end_ok = bytes[n.len() - 1].is_ascii_lowercase() || bytes[n.len() - 1].is_ascii_digit();
    let mid_ok = n
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !start_ok || !end_ok || !mid_ok {
        bail!(
            "node_name {n:?} is invalid for X-Hostname: use [a-z0-9_-] only \
             (1-64 chars, start/end alphanumeric). Example fix: {:?}",
            sanitize_node_name_candidate(n)
        );
    }
    Ok(())
}

/// Best-effort lowercase + replace invalid chars for a suggested node_name.
pub fn sanitize_node_name_candidate(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            out.push(c);
        } else if c == '.' || c == ' ' {
            out.push('-');
        }
    }
    while out.starts_with('_') || out.starts_with('-') {
        out.remove(0);
    }
    while out.ends_with('_') || out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "node".into()
    } else {
        out.chars().take(64).collect()
    }
}

/// How the client reacts to newer GitHub Releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CheckUpdates {
    /// Never query GitHub Releases.
    Off,
    /// Log / print a banner when a newer stable exists (default).
    #[default]
    Notify,
    /// Attempt `blockperf update --yes` when a newer stable exists; fall back to notify on failure.
    Auto,
}

impl CheckUpdates {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Notify => "notify",
            Self::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "false" | "0" | "disabled" | "no" => Some(Self::Off),
            "notify" | "info" | "banner" | "yes" | "true" | "1" => Some(Self::Notify),
            "auto" | "update" | "autoupdate" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// Operator toggles for collector functions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureFlags {
    pub block_sample: bool,
    pub peer_events: bool,
    /// Node process stats (version + RSS).
    pub node_stats: bool,
    /// Host resource stats (CPU/mem/disk).
    pub host_stats: bool,
    /// Consent for the one-shot CPU/memory/disk bench (scores live in host-bench.json).
    pub host_bench: bool,
    /// TCP traceroute enrichment on peer_events; requires peer_events.
    pub peer_traceroute: bool,
}

impl Default for FeatureFlags {
    fn default() -> Self {
        Self {
            block_sample: true,
            peer_events: true,
            node_stats: true,
            host_stats: true,
            host_bench: false,
            peer_traceroute: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub api_url: Option<String>,
    pub api_srv: String,
    pub api_key: Option<String>,
    pub api_request_timeout_ms: u64,
    pub api_request_retries: u32,
    pub peer_event_stable_seconds: u64,
    pub peer_signal_ttl_seconds: u64,
    pub peer_prune_idle_seconds: u64,
    /// Legacy alias of `features.peer_traceroute` (kept for older configs).
    pub peer_traceroute_enabled: bool,
    pub peer_count_stats_interval: u64,
    pub block_sample_check_interval: u64,
    pub min_age: u64,
    pub node_name: String,
    /// Journal source unit when `tracer_log_file` is unset.
    pub node_unit_name: String,
    /// Node systemd unit (discovery + openblockperf After=/PartOf=).
    pub node_systemd_unit: String,
    /// Content filter for logfile mode. Empty = accept all lines.
    pub logfile_host_filter: String,
    pub tracer_log_file: Option<PathBuf>,
    pub node_kind: String,
    /// Prometheus text scrape URL (Haskell EKG or Amaru OTEL exporter).
    pub ekg_url: String,
    pub sync_check_interval: u64,
    pub sync_check_enabled: bool,
    pub sync_check_threshold: f64,
    /// Fallback local endpoint identity for peer/block_sample payloads (not a node connect target).
    pub local_addr: String,
    pub local_port: u16,
    /// Addresses rewritten to 0.0.0.0 / :: before submit (typically internal/private).
    pub obfuscate_internal_ips: Vec<String>,
    pub network: Network,
    pub local_metrics_enabled: bool,
    pub local_metrics_host: String,
    pub local_metrics_port: u16,
    /// How often the client polls the edge for client-scoped cached data.
    /// Hard floor: [`CLIENT_EDGE_POLL_INTERVAL_MIN_SECS`].
    pub client_edge_poll_interval_secs: u64,
    /// Rust log level: error|warn|info|debug|trace. Final override after RUST_LOG.
    pub log_level: String,
    pub features: FeatureFlags,
    /// Interval for node_stats/host_stats log and submit. Default 3600.
    pub stats_interval_secs: u64,
    /// Filesystem path for host_stats disk usage (default `/`).
    pub stats_disk_path: String,
    /// GitHub Releases check policy: off | notify | auto.
    pub check_updates: CheckUpdates,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            api_url: None,
            api_srv: DEFAULT_API_SRV.to_string(),
            api_key: None,
            api_request_timeout_ms: 8000,
            api_request_retries: 2,
            peer_event_stable_seconds: 15,
            peer_signal_ttl_seconds: 1800,
            peer_prune_idle_seconds: 600,
            peer_traceroute_enabled: false,
            peer_count_stats_interval: 5,
            block_sample_check_interval: 2,
            min_age: 10,
            node_name: hostname::get()
                .ok()
                .and_then(|h| h.into_string().ok())
                .map(|h| sanitize_node_name_candidate(&h))
                .filter(|h| validate_node_name(h).is_ok())
                .unwrap_or_else(|| "unknown".into()),
            node_unit_name: "cardano-tracer".into(),
            node_systemd_unit: String::new(),
            logfile_host_filter: String::new(),
            tracer_log_file: None,
            node_kind: "auto".into(),
            ekg_url: "http://localhost:12798/metrics".into(),
            sync_check_interval: 15,
            sync_check_enabled: true,
            sync_check_threshold: 99.9,
            local_addr: "0.0.0.0".into(),
            local_port: 3001,
            obfuscate_internal_ips: vec![],
            network: Network::Mainnet,
            local_metrics_enabled: false,
            local_metrics_host: "127.0.0.1".into(),
            local_metrics_port: 14041,
            client_edge_poll_interval_secs: CLIENT_EDGE_POLL_INTERVAL_DEFAULT_SECS,
            log_level: "info".into(),
            features: FeatureFlags::default(),
            stats_interval_secs: crate::sysstats::DEFAULT_STATS_INTERVAL_SECS,
            stats_disk_path: "/".into(),
            check_updates: CheckUpdates::default(),
        }
    }
}

impl AppSettings {
    pub fn network_config(&self) -> NetworkConfig {
        self.network.config()
    }

    pub fn validate(&self) -> Result<()> {
        validate_node_name(&self.node_name)?;
        if self.block_sample_check_interval == 0 {
            bail!("block_sample_check_interval must be >= 1");
        }
        if self.api_request_timeout_ms == 0 {
            bail!("api_request_timeout_ms must be >= 1");
        }
        if self.peer_prune_idle_seconds < 60 {
            bail!("peer_prune_idle_seconds must be >= 60");
        }
        if !(0.0..=100.0).contains(&self.sync_check_threshold) {
            bail!("sync_check_threshold must be between 0 and 100");
        }
        match self.node_kind.as_str() {
            "auto" | "haskell" | "amaru" => {}
            other => bail!("node_kind must be auto|haskell|amaru, got {other}"),
        }
        if self.local_port == 0 {
            bail!("local_port must be 1..=65535");
        }
        normalize_log_level(&self.log_level).map(|_| ())?;
        if self.features.peer_traceroute && !self.features.peer_events {
            bail!("features.peer_traceroute requires features.peer_events");
        }
        if self.stats_interval_secs == 0 {
            bail!("stats_interval_secs must be >= 1");
        }
        if self.client_edge_poll_interval_secs < CLIENT_EDGE_POLL_INTERVAL_MIN_SECS {
            bail!("client_edge_poll_interval_secs must be >= {CLIENT_EDGE_POLL_INTERVAL_MIN_SECS}");
        }
        Ok(())
    }
}

/// Hardcoded lower limit for client→edge client-scoped polls (seconds).
pub const CLIENT_EDGE_POLL_INTERVAL_MIN_SECS: u64 = 60;
/// Default client→edge client-scoped poll interval (seconds).
pub const CLIENT_EDGE_POLL_INTERVAL_DEFAULT_SECS: u64 = 300;

/// Normalize config / installer spellings to a Rust `tracing` level name.
pub fn normalize_log_level(raw: &str) -> Result<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "error" => Ok("error".into()),
        "warn" | "warning" => Ok("warn".into()),
        "info" => Ok("info".into()),
        "debug" => Ok("debug".into()),
        "trace" => Ok("trace".into()),
        other => bail!("log_level must be error|warn|info|debug|trace (got {other:?})"),
    }
}

/// Build an [`EnvFilter`]: default `warn`, then `RUST_LOG` if set, then config level.
pub fn env_filter_for_settings(log_level: &str) -> Result<tracing_subscriber::EnvFilter> {
    use tracing_subscriber::EnvFilter;
    let level = normalize_log_level(log_level)?;
    let mut filter = EnvFilter::new("warn");
    if let Ok(rust_log) = std::env::var("RUST_LOG") {
        if !rust_log.trim().is_empty() {
            filter = EnvFilter::try_new(rust_log).map_err(|e| anyhow!("invalid RUST_LOG: {e}"))?;
        }
    }
    // Config is the final overwrite (global directive last).
    filter = filter.add_directive(level.parse().map_err(|e| anyhow!("log_level: {e}"))?);
    Ok(filter)
}

/// Optional CLI / env overrides applied after the config file.
#[derive(Debug, Default, Clone)]
pub struct CliOverrides {
    pub network: Option<String>,
    pub api_url: Option<String>,
    pub api_key: Option<String>,
    pub node_unit_name: Option<String>,
    pub node_systemd_unit: Option<String>,
    pub logfile_host_filter: Option<String>,
    pub tracer_log_file: Option<PathBuf>,
    pub node_kind: Option<String>,
}

/// Load settings: defaults, then optional file, then env extras, then CLI overrides.
///
/// Clap also maps a subset of `OPENBLOCKPERF_*` into `CliOverrides`. Additional
/// env keys (EKG, sync, ports, …) are applied here so file values lose to env.
pub fn load_settings(config_path: Option<&Path>, overrides: CliOverrides) -> Result<AppSettings> {
    let mut settings = AppSettings::default();
    if let Some(path) = config_path {
        apply_config_file(&mut settings, path)?;
    }
    apply_env_extras(&mut settings)?;
    apply_overrides(&mut settings, overrides)?;
    normalize_api_key(&mut settings);
    settings.validate()?;
    Ok(settings)
}

fn apply_env_extras(settings: &mut AppSettings) -> Result<()> {
    if let Ok(v) = std::env::var("OPENBLOCKPERF_EKG_URL") {
        if !v.is_empty() {
            settings.ekg_url = v;
        }
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_SYNC_CHECK_ENABLED") {
        settings.sync_check_enabled = parse_env_bool(&v, "OPENBLOCKPERF_SYNC_CHECK_ENABLED")?;
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_SYNC_CHECK_INTERVAL") {
        settings.sync_check_interval = parse_env_u64(&v, "OPENBLOCKPERF_SYNC_CHECK_INTERVAL")?;
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_SYNC_CHECK_THRESHOLD") {
        settings.sync_check_threshold = v.parse().map_err(|_| {
            anyhow!("OPENBLOCKPERF_SYNC_CHECK_THRESHOLD must be a number, got {v:?}")
        })?;
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_LOCAL_PORT") {
        let n = parse_env_u64(&v, "OPENBLOCKPERF_LOCAL_PORT")?;
        if n == 0 || n > 65535 {
            bail!("OPENBLOCKPERF_LOCAL_PORT must be 1..=65535, got {n}");
        }
        settings.local_port = n as u16;
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_LOCAL_ADDR") {
        if !v.is_empty() {
            settings.local_addr = v;
        }
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_NODE_NAME") {
        if !v.is_empty() {
            settings.node_name = v;
        }
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_API_SRV") {
        if !v.is_empty() {
            settings.api_srv = v;
        }
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_OBFUSCATE_INTERNAL_IPS")
        .or_else(|_| std::env::var("OPENBLOCKPERF_OBFUSCATE_IPS"))
    {
        // Comma-separated allowlist.
        settings.obfuscate_internal_ips = v
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Ok(v) = std::env::var("OPENBLOCKPERF_CHECK_UPDATES") {
        if !v.is_empty() {
            settings.check_updates = CheckUpdates::parse(&v).ok_or_else(|| {
                anyhow!("OPENBLOCKPERF_CHECK_UPDATES must be off|notify|auto, got {v:?}")
            })?;
        }
    }
    Ok(())
}

fn parse_env_bool(raw: &str, name: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("{name} must be true/false, got {raw:?}"),
    }
}

fn parse_env_u64(raw: &str, name: &str) -> Result<u64> {
    raw.trim()
        .parse()
        .map_err(|_| anyhow!("{name} must be a non-negative integer, got {raw:?}"))
}

fn apply_overrides(settings: &mut AppSettings, o: CliOverrides) -> Result<()> {
    if let Some(net) = o.network.as_deref() {
        settings.network = Network::parse(net)
            .ok_or_else(|| anyhow!("invalid network {net:?}; use mainnet|preprod|preview"))?;
    }
    if let Some(url) = o.api_url {
        settings.api_url = Some(url);
    }
    // Empty CLI/env must not wipe a real key loaded from config (`Some("")` is not a key).
    if let Some(key) = o.api_key.filter(|k| !k.trim().is_empty()) {
        settings.api_key = Some(key);
    }
    if let Some(u) = o.node_unit_name {
        settings.node_unit_name = u;
    }
    if let Some(u) = o.node_systemd_unit {
        settings.node_systemd_unit = u;
    }
    if let Some(f) = o.logfile_host_filter {
        settings.logfile_host_filter = f;
    }
    if let Some(p) = o.tracer_log_file {
        settings.tracer_log_file = Some(p);
    }
    if let Some(k) = o.node_kind {
        settings.node_kind = k;
    }
    Ok(())
}

pub fn apply_config_file(settings: &mut AppSettings, path: &Path) -> Result<()> {
    if !path.is_file() {
        bail!("config file not found: {}", path.display());
    }
    let value = load_config_value(path)?;
    merge_config_value(settings, &value)?;
    Ok(())
}

/// Parse a JSON/YAML config file into a raw value (no defaults applied).
pub fn load_config_value(path: &Path) -> Result<serde_json::Value> {
    if !path.is_file() {
        bail!("config file not found: {}", path.display());
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| anyhow!("cannot read {}: {e}", path.display()))?;
    parse_config_value(&raw, path)
}

fn parse_config_value(raw: &str, path: &Path) -> Result<serde_json::Value> {
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match suffix.as_str() {
        "yaml" | "yml" => {
            let v: serde_json::Value = serde_yaml::from_str(raw)
                .map_err(|e| anyhow!("YAML config parse failed ({}): {e}", path.display()))?;
            Ok(v)
        }
        "json" | "" => serde_json::from_str(raw)
            .or_else(|_| serde_json::from_str(&raw.replace('\t', " ")))
            .map_err(|e| anyhow!("JSON config parse failed ({}): {e}", path.display())),
        other => bail!(
            "unsupported config extension .{other}; use .json, .yaml, or .yml ({})",
            path.display()
        ),
    }
}

fn merge_config_value(settings: &mut AppSettings, value: &serde_json::Value) -> Result<()> {
    let obj = value
        .as_object()
        .ok_or_else(|| anyhow!("config root must be a JSON/YAML object"))?;

    if let Some(v) = obj.get("api_url") {
        settings.api_url = optional_string(v, "api_url")?;
    }
    if let Some(v) = obj.get("api_key") {
        settings.api_key = optional_string(v, "api_key")?;
    }
    if let Some(v) = obj.get("api_srv") {
        settings.api_srv = require_string(v, "api_srv")?;
    }
    if let Some(v) = obj.get("network") {
        let s = require_string(v, "network")?;
        settings.network = Network::parse(&s)
            .ok_or_else(|| anyhow!("invalid network {s:?}; use mainnet|preprod|preview"))?;
    }
    if let Some(v) = obj.get("node_name") {
        settings.node_name = require_string(v, "node_name")?;
    }
    let mut saw_logfile_host_filter = false;
    if let Some(v) = obj.get("node_unit_name") {
        settings.node_unit_name = require_string(v, "node_unit_name")?;
    }
    if let Some(v) = obj.get("node_systemd_unit") {
        settings.node_systemd_unit = require_string(v, "node_systemd_unit")?;
    }
    if let Some(v) = obj.get("logfile_host_filter") {
        settings.logfile_host_filter = require_string(v, "logfile_host_filter")?;
        saw_logfile_host_filter = true;
    }
    if let Some(v) = obj.get("tracer_log_file") {
        settings.tracer_log_file = match v {
            serde_json::Value::Null => None,
            serde_json::Value::String(s) if s.is_empty() => None,
            serde_json::Value::String(s) => Some(PathBuf::from(s)),
            _ => bail!("tracer_log_file must be a string path or null"),
        };
    }
    if let Some(v) = obj.get("node_kind") {
        settings.node_kind = require_string(v, "node_kind")?;
    }
    // Legacy file-mode configs stored the host filter in node_unit_name.
    migrate_legacy_logfile_host_filter(settings, saw_logfile_host_filter);
    if let Some(v) = obj.get("ekg_url") {
        settings.ekg_url = require_string(v, "ekg_url")?;
    }
    if let Some(v) = obj.get("sync_check_enabled") {
        settings.sync_check_enabled = require_bool(v, "sync_check_enabled")?;
    }
    if let Some(v) = obj.get("sync_check_interval") {
        settings.sync_check_interval = require_u64(v, "sync_check_interval")?;
    }
    if let Some(v) = obj.get("sync_check_threshold") {
        settings.sync_check_threshold = require_f64(v, "sync_check_threshold")?;
    }
    if let Some(v) = obj.get("local_addr") {
        settings.local_addr = require_string(v, "local_addr")?;
    }
    if let Some(v) = obj.get("local_port") {
        let n = require_u64(v, "local_port")?;
        if n == 0 || n > 65535 {
            bail!("local_port must be 1..=65535, got {n}");
        }
        settings.local_port = n as u16;
    }
    if let Some(v) = obj
        .get("obfuscate_internal_ips")
        .or_else(|| obj.get("obfuscate_ips"))
    {
        settings.obfuscate_internal_ips = require_string_list(v, "obfuscate_internal_ips")?;
    }
    if let Some(v) = obj.get("check_updates") {
        let raw = require_string(v, "check_updates")?;
        settings.check_updates = CheckUpdates::parse(&raw)
            .ok_or_else(|| anyhow!("check_updates must be off|notify|auto, got {raw:?}"))?;
    }
    if let Some(v) = obj.get("api_request_timeout_ms") {
        settings.api_request_timeout_ms = require_u64(v, "api_request_timeout_ms")?;
    }
    if let Some(v) = obj.get("api_request_retries") {
        settings.api_request_retries = require_u64(v, "api_request_retries")? as u32;
    }
    if let Some(v) = obj.get("peer_event_stable_seconds") {
        settings.peer_event_stable_seconds = require_u64(v, "peer_event_stable_seconds")?;
    }
    if let Some(v) = obj.get("peer_signal_ttl_seconds") {
        settings.peer_signal_ttl_seconds = require_u64(v, "peer_signal_ttl_seconds")?;
    }
    if let Some(v) = obj.get("peer_prune_idle_seconds") {
        settings.peer_prune_idle_seconds = require_u64(v, "peer_prune_idle_seconds")?;
    }
    let mut saw_peer_traceroute_top = false;
    if let Some(v) = obj.get("peer_traceroute_enabled") {
        settings.peer_traceroute_enabled = require_bool(v, "peer_traceroute_enabled")?;
        settings.features.peer_traceroute = settings.peer_traceroute_enabled;
        saw_peer_traceroute_top = true;
    }
    if let Some(v) = obj.get("peer_count_stats_interval") {
        settings.peer_count_stats_interval = require_u64(v, "peer_count_stats_interval")?;
    }
    if let Some(v) = obj.get("block_sample_check_interval") {
        settings.block_sample_check_interval = require_u64(v, "block_sample_check_interval")?;
    }
    if let Some(v) = obj.get("min_age") {
        settings.min_age = require_u64(v, "min_age")?;
    }
    if let Some(v) = obj.get("local_metrics_enabled") {
        settings.local_metrics_enabled = require_bool(v, "local_metrics_enabled")?;
    }
    // Installers emit local_metrics_bind; accept host alias too.
    if let Some(v) = obj
        .get("local_metrics_bind")
        .or_else(|| obj.get("local_metrics_host"))
    {
        settings.local_metrics_host = require_string(v, "local_metrics_bind")?;
    }
    if let Some(v) = obj.get("local_metrics_port") {
        let n = require_u64(v, "local_metrics_port")?;
        if n == 0 || n > 65535 {
            bail!("local_metrics_port must be 1..=65535, got {n}");
        }
        settings.local_metrics_port = n as u16;
    }
    if let Some(v) = obj.get("client_edge_poll_interval_secs") {
        let n = require_u64(v, "client_edge_poll_interval_secs")?;
        // Clamp up to the hardcoded floor (operators may set too-low values).
        settings.client_edge_poll_interval_secs = n.max(CLIENT_EDGE_POLL_INTERVAL_MIN_SECS);
    }
    if let Some(v) = obj.get("log_level") {
        let raw = require_string(v, "log_level")?;
        settings.log_level = normalize_log_level(&raw)?;
    }
    if let Some(v) = obj.get("features") {
        merge_features(&mut settings.features, v)?;
        if !saw_peer_traceroute_top {
            settings.peer_traceroute_enabled = settings.features.peer_traceroute;
        } else {
            // Top-level peer_traceroute_enabled wins if both present.
            settings.features.peer_traceroute = settings.peer_traceroute_enabled;
        }
    }
    if let Some(v) = obj.get("stats_interval_secs") {
        settings.stats_interval_secs = require_u64(v, "stats_interval_secs")?;
    }
    if let Some(v) = obj.get("stats_disk_path") {
        settings.stats_disk_path = require_string(v, "stats_disk_path")?;
    }
    Ok(())
}

fn merge_features(flags: &mut FeatureFlags, value: &serde_json::Value) -> Result<()> {
    let obj = value
        .as_object()
        .ok_or_else(|| anyhow!("features must be an object"))?;
    // Prefer underscore names; accept legacy keys for older configs.
    if let Some(v) = obj.get("block_sample").or_else(|| obj.get("blocksample")) {
        flags.block_sample = require_bool(v, "features.block_sample")?;
    }
    if let Some(v) = obj.get("peer_events").or_else(|| obj.get("peerevents")) {
        flags.peer_events = require_bool(v, "features.peer_events")?;
    }
    if let Some(v) = obj.get("node_stats").or_else(|| obj.get("nodestats")) {
        flags.node_stats = require_bool(v, "features.node_stats")?;
    }
    if let Some(v) = obj.get("host_stats").or_else(|| obj.get("hoststats")) {
        flags.host_stats = require_bool(v, "features.host_stats")?;
    }
    if let Some(v) = obj.get("host_bench").or_else(|| obj.get("hostbench")) {
        flags.host_bench = require_bool(v, "features.host_bench")?;
    }
    if let Some(v) = obj.get("peer_traceroute").or_else(|| obj.get("traceroute")) {
        flags.peer_traceroute = require_bool(v, "features.peer_traceroute")?;
    }
    Ok(())
}

/// Legacy file-mode configs put the JSON `host` filter in `node_unit_name`.
/// When logfile mode is on and `logfile_host_filter` was absent, move a
/// non-unit-looking value into `logfile_host_filter` and restore a journal default.
fn migrate_legacy_logfile_host_filter(settings: &mut AppSettings, saw_logfile_host_filter: bool) {
    if saw_logfile_host_filter || settings.tracer_log_file.is_none() {
        return;
    }
    if looks_like_systemd_unit(&settings.node_unit_name) {
        return;
    }
    if settings.node_unit_name.is_empty() {
        return;
    }
    settings.logfile_host_filter = std::mem::take(&mut settings.node_unit_name);
    settings.node_unit_name = "cardano-tracer".into();
}

fn looks_like_systemd_unit(name: &str) -> bool {
    let n = name.trim();
    n.ends_with(".service")
        || n.ends_with(".socket")
        || n.eq_ignore_ascii_case("cardano-tracer")
        || n.eq_ignore_ascii_case("amaru")
}

fn optional_string(v: &serde_json::Value, field: &str) -> Result<Option<String>> {
    match v {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(s) if s.trim().is_empty() => Ok(None),
        serde_json::Value::String(s) => Ok(Some(s.clone())),
        _ => bail!("{field} must be a string or null"),
    }
}

/// True when `api_key` is present and non-blank.
pub fn has_api_key(settings: &AppSettings) -> bool {
    settings
        .api_key
        .as_ref()
        .is_some_and(|k| !k.trim().is_empty())
}

/// Collapse blank `api_key` to `None` (config/CLI/env can leave `Some("")`).
pub fn normalize_api_key(settings: &mut AppSettings) {
    if settings
        .api_key
        .as_ref()
        .is_some_and(|k| k.trim().is_empty())
    {
        settings.api_key = None;
    }
}

/// Set `api_key` in an existing JSON config file (other fields preserved).
pub fn upsert_api_key(path: &std::path::Path, api_key: &str) -> Result<()> {
    let key = api_key.trim();
    if key.is_empty() {
        bail!("api_key must be non-empty");
    }
    let raw =
        std::fs::read_to_string(path).with_context(|| format!("read config {}", path.display()))?;
    let mut value: serde_json::Value = serde_json::from_str(&raw)
        .with_context(|| format!("parse config JSON {}", path.display()))?;
    let obj = value
        .as_object_mut()
        .ok_or_else(|| anyhow!("config root must be a JSON object"))?;
    obj.insert(
        "api_key".to_string(),
        serde_json::Value::String(key.to_string()),
    );
    let body = serde_json::to_string_pretty(&value)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &body).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename onto {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o640));
    }
    Ok(())
}

fn require_string(v: &serde_json::Value, field: &str) -> Result<String> {
    v.as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("{field} must be a string"))
}

fn require_bool(v: &serde_json::Value, field: &str) -> Result<bool> {
    v.as_bool()
        .ok_or_else(|| anyhow!("{field} must be a boolean"))
}

fn require_u64(v: &serde_json::Value, field: &str) -> Result<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|n| *n >= 0).map(|n| n as u64))
        .ok_or_else(|| anyhow!("{field} must be a non-negative integer"))
}

fn require_f64(v: &serde_json::Value, field: &str) -> Result<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .ok_or_else(|| anyhow!("{field} must be a number"))
}

fn require_string_list(v: &serde_json::Value, field: &str) -> Result<Vec<String>> {
    let arr = v
        .as_array()
        .ok_or_else(|| anyhow!("{field} must be an array of strings"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(
            item.as_str()
                .map(|s| s.to_string())
                .ok_or_else(|| anyhow!("{field} entries must be strings"))?,
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn clear_test_env() {
        for k in [
            "OPENBLOCKPERF_EKG_URL",
            "OPENBLOCKPERF_SYNC_CHECK_ENABLED",
            "OPENBLOCKPERF_SYNC_CHECK_INTERVAL",
            "OPENBLOCKPERF_SYNC_CHECK_THRESHOLD",
            "OPENBLOCKPERF_LOCAL_PORT",
            "OPENBLOCKPERF_LOCAL_ADDR",
            "OPENBLOCKPERF_NODE_NAME",
            "OPENBLOCKPERF_API_SRV",
            "OPENBLOCKPERF_OBFUSCATE_IPS",
            "OPENBLOCKPERF_OBFUSCATE_INTERNAL_IPS",
            "OPENBLOCKPERF_CHECK_UPDATES",
        ] {
            std::env::remove_var(k);
        }
    }

    #[test]
    fn file_then_cli_precedence() {
        let _guard = env_lock().lock().unwrap();
        clear_test_env();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut f = std::fs::File::create(&path).unwrap();
        write!(
            f,
            r#"{{
              "network": "preprod",
              "api_key": "from-file",
              "local_port": 4001,
              "obfuscate_internal_ips": [],
              "sync_check_enabled": false,
              "node_kind": "amaru",
              "local_metrics_enabled": true,
              "local_metrics_bind": "127.0.0.1",
              "tracer_log_file": null
            }}"#
        )
        .unwrap();

        let settings = load_settings(
            Some(&path),
            CliOverrides {
                api_key: Some("from-cli".into()),
                network: Some("preview".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(settings.api_key.as_deref(), Some("from-cli"));
        assert_eq!(settings.network, Network::Preview);
        assert_eq!(settings.local_port, 4001);
        assert!(!settings.sync_check_enabled);
        assert_eq!(settings.node_kind, "amaru");
        assert!(settings.local_metrics_enabled);
        assert!(settings.tracer_log_file.is_none());
        assert!(settings.obfuscate_internal_ips.is_empty());

        let kept = load_settings(
            Some(&path),
            CliOverrides {
                api_key: Some("".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(kept.api_key.as_deref(), Some("from-file"));
        assert!(has_api_key(&kept));
        clear_test_env();
    }

    #[test]
    fn upsert_api_key_preserves_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"network":"mainnet","node_name":"relay1","api_key":null}"#,
        )
        .unwrap();
        upsert_api_key(&path, "pk_new").unwrap();
        let loaded: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(loaded["api_key"], "pk_new");
        assert_eq!(loaded["network"], "mainnet");
        assert_eq!(loaded["node_name"], "relay1");
    }

    #[test]
    fn yaml_config_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        std::fs::write(
            &path,
            "network: preview\nlocal_port: 3000\nobfuscate_ips: [\"10.0.0.1\"]\n",
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.network, Network::Preview);
        assert_eq!(settings.local_port, 3000);
        // Legacy key obfuscate_ips still loads into obfuscate_internal_ips.
        assert_eq!(
            settings.obfuscate_internal_ips,
            vec!["10.0.0.1".to_string()]
        );
    }

    #[test]
    fn invalid_network_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.json");
        std::fs::write(&path, r#"{"network":"testnet"}"#).unwrap();
        let err = load_settings(Some(&path), CliOverrides::default()).unwrap_err();
        assert!(err.to_string().contains("network"));
    }

    #[test]
    fn installer_haskell_golden_loads() {
        let _guard = env_lock().lock().unwrap();
        clear_test_env();
        let path = crate::testdata_dir().join("config/installer_haskell.json");
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.network, Network::Preprod);
        assert_eq!(settings.local_port, 3001);
        assert!(settings.sync_check_enabled);
        assert_eq!(settings.node_kind, "auto"); // absent in Haskell template
        assert!(settings.tracer_log_file.is_none());
        assert!(settings.obfuscate_internal_ips.is_empty());
        assert!(!settings.peer_traceroute_enabled);
        assert_eq!(settings.peer_count_stats_interval, 5);
        assert!(!settings.local_metrics_enabled);
        assert_eq!(settings.local_metrics_host, "127.0.0.1");
        assert_eq!(
            settings.client_edge_poll_interval_secs,
            CLIENT_EDGE_POLL_INTERVAL_DEFAULT_SECS
        );
        assert_eq!(settings.api_key.as_deref(), Some("test-api-key"));
    }

    #[test]
    fn client_edge_poll_interval_clamps_to_floor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("poll.json");
        std::fs::write(&path, r#"{"client_edge_poll_interval_secs": 10}"#).unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(
            settings.client_edge_poll_interval_secs,
            CLIENT_EDGE_POLL_INTERVAL_MIN_SECS
        );
        settings.validate().unwrap();
    }

    #[test]
    fn installer_amaru_golden_loads() {
        let _guard = env_lock().lock().unwrap();
        clear_test_env();
        let path = crate::testdata_dir().join("config/installer_amaru.json");
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.network, Network::Preview);
        assert_eq!(settings.local_port, 3000);
        assert!(!settings.sync_check_enabled);
        assert_eq!(settings.node_kind, "amaru");
        assert_eq!(settings.node_unit_name, "amaru.service");
        assert!(settings.logfile_host_filter.is_empty());
        assert_eq!(settings.peer_count_stats_interval, 5);
        assert_eq!(settings.log_level, "info");
        assert!(settings.features.block_sample);
        assert!(settings.features.peer_events);
        assert!(settings.features.node_stats);
        assert!(settings.features.host_stats);
        assert!(!settings.features.host_bench);
        assert_eq!(settings.ekg_url, "http://127.0.0.1:8889/metrics");
    }

    #[test]
    fn log_level_warning_normalizes_and_features_merge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feat.json");
        std::fs::write(
            &path,
            r#"{
              "log_level": "WARNING",
              "features": { "peerevents": false, "nodestats": true },
              "local_port": 3001
            }"#,
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.log_level, "warn");
        assert!(!settings.features.peer_events);
        assert!(settings.features.node_stats);
        assert!(settings.features.block_sample);
    }

    #[test]
    fn underscore_feature_keys_and_check_updates_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feat2.json");
        std::fs::write(
            &path,
            r#"{
              "check_updates": "auto",
              "features": {
                "block_sample": true,
                "peer_events": false,
                "node_stats": true,
                "host_stats": true
              },
              "local_port": 3001
            }"#,
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.check_updates, CheckUpdates::Auto);
        assert!(settings.features.block_sample);
        assert!(!settings.features.peer_events);
        assert!(settings.features.node_stats);
        assert!(settings.features.host_stats);
    }

    #[test]
    fn host_bench_consent_loads_and_score_keys_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bench.json");
        std::fs::write(
            &path,
            r#"{
              "features": { "host_bench": true, "cpu_single_ms": 1 },
              "cpu_single_ms": 12,
              "score_sha256": "deadbeef",
              "mem_write_mib_s": 999
            }"#,
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert!(settings.features.host_bench);
        assert!(settings.features.host_stats);
    }

    #[test]
    fn check_updates_parse() {
        assert_eq!(CheckUpdates::parse("notify"), Some(CheckUpdates::Notify));
        assert_eq!(CheckUpdates::parse("off"), Some(CheckUpdates::Off));
        assert_eq!(CheckUpdates::parse("auto"), Some(CheckUpdates::Auto));
        assert!(CheckUpdates::parse("nope").is_none());
    }

    #[test]
    fn node_name_rules_match_backend_hostname() {
        assert!(validate_node_name("cwebpro").is_ok());
        assert!(validate_node_name("cwebPro").is_err()); // uppercase rejected
        assert!(validate_node_name("relay_1").is_ok());
        assert!(validate_node_name("localhost").is_err());
        assert!(validate_node_name("-bad").is_err());
        assert_eq!(sanitize_node_name_candidate("cwebPro"), "cwebpro");
    }

    #[test]
    fn legacy_file_mode_host_in_node_unit_name_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.json");
        std::fs::write(
            &path,
            r#"{
              "tracer_log_file": "/var/log/tracer.json",
              "node_unit_name": "hh-hongkong",
              "local_port": 3001
            }"#,
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.logfile_host_filter, "hh-hongkong");
        assert_eq!(settings.node_unit_name, "cardano-tracer");
        assert!(settings.tracer_log_file.is_some());
    }

    #[test]
    fn explicit_logfile_host_filter_wins_over_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("split.json");
        std::fs::write(
            &path,
            r#"{
              "tracer_log_file": "/var/log/tracer.json",
              "node_unit_name": "cardano-tracer.service",
              "logfile_host_filter": "relay-a",
              "node_systemd_unit": "cardano-node.service",
              "local_port": 3001
            }"#,
        )
        .unwrap();
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        assert_eq!(settings.logfile_host_filter, "relay-a");
        assert_eq!(settings.node_unit_name, "cardano-tracer.service");
        assert_eq!(settings.node_systemd_unit, "cardano-node.service");
    }

    #[test]
    fn env_overrides_file_for_ekg_and_sync() {
        let _guard = env_lock().lock().unwrap();
        clear_test_env();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{"ekg_url":"http://from-file:1/metrics","sync_check_enabled":true,"local_port":3001}"#,
        )
        .unwrap();
        std::env::set_var("OPENBLOCKPERF_EKG_URL", "http://from-env:9/metrics");
        std::env::set_var("OPENBLOCKPERF_SYNC_CHECK_ENABLED", "false");
        std::env::set_var("OPENBLOCKPERF_LOCAL_PORT", "3999");
        let settings = load_settings(Some(&path), CliOverrides::default()).unwrap();
        clear_test_env();
        assert_eq!(settings.ekg_url, "http://from-env:9/metrics");
        assert!(!settings.sync_check_enabled);
        assert_eq!(settings.local_port, 3999);
    }
}
