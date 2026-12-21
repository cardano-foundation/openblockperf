//! Node process + host resource snapshots (Haskell and Amaru).
//!
//! Prefer `/proc` so both node kinds share one path. Version reuse comes from
//! [`crate::node_version`]. Collect + INFO log, then POST to edge
//! `submit/nodestats` and `submit/hoststats`.

use crate::config::AppSettings;
use crate::listen::{derive_listen, ListenEndpoint};
use crate::node_logging::StartupContext;
use crate::node_version::resolve_node_version;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::{info, warn};

/// Default publish / log interval when features are enabled.
pub const DEFAULT_STATS_INTERVAL_SECS: u64 = 3600;

#[derive(Debug, Clone, Serialize)]
pub struct NodeStatsSnapshot {
    pub at: DateTime<Utc>,
    pub node_name: String,
    pub network: String,
    pub node_kind: String,
    pub node_systemd_unit: String,
    pub node_version: String,
    pub pid: Option<u32>,
    /// Resident set size (bytes). Primary comparable memory metric.
    pub rss_bytes: Option<u64>,
    /// Virtual memory size (bytes), optional.
    pub vsz_bytes: Option<u64>,
    pub threads: Option<u32>,
    /// Seconds since process start (from `/proc/<pid>/stat` starttime), optional.
    pub uptime_seconds: Option<u64>,
    /// From node startup logs when available.
    pub listen_addrs: Vec<String>,
    pub n2n_versions: Vec<i64>,
    pub startup_network: Option<String>,
    pub git_commit: Option<String>,
    /// Node-derived NtN listen set for hourly submit.
    pub listen_endpoints: Vec<ListenEndpoint>,
    pub listen_source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostStatsSnapshot {
    pub at: DateTime<Utc>,
    pub node_name: String,
    pub network: String,
    pub arch: String,
    pub os: String,
    pub cpu_cores: u32,
    pub mem_total_bytes: Option<u64>,
    pub mem_available_bytes: Option<u64>,
    pub mem_free_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_free_bytes: Option<u64>,
    pub disk_path: String,
    pub disk_total_bytes: Option<u64>,
    pub disk_available_bytes: Option<u64>,
    /// Tracer / Amaru host label from startup logs when available.
    pub startup_host: Option<String>,
}

pub fn primary_node_unit(settings: &AppSettings) -> String {
    let systemd = settings.node_systemd_unit.trim();
    if !systemd.is_empty() {
        return systemd.to_string();
    }
    settings.node_unit_name.trim().to_string()
}

pub fn unit_main_pid(unit: &str) -> Result<Option<u32>> {
    let unit = unit.trim();
    if unit.is_empty() {
        return Ok(None);
    }
    let out = Command::new("systemctl")
        .args(["show", unit, "-p", "MainPID", "--value"])
        .output()
        .context("systemctl show MainPID")?;
    if !out.status.success() {
        return Err(anyhow!(
            "systemctl show MainPID failed for {unit}: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() || raw == "0" {
        return Ok(None);
    }
    Ok(Some(raw.parse().context("parse MainPID")?))
}

/// Parse VmRSS / VmSize (kB) and Threads from `/proc/<pid>/status`.
pub fn read_proc_status(pid: u32) -> Result<(Option<u64>, Option<u64>, Option<u32>)> {
    let text = fs::read_to_string(format!("/proc/{pid}/status"))
        .with_context(|| format!("read /proc/{pid}/status"))?;
    let mut rss_kb = None;
    let mut vsz_kb = None;
    let mut threads = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kb = parse_kb_field(rest);
        } else if let Some(rest) = line.strip_prefix("VmSize:") {
            vsz_kb = parse_kb_field(rest);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest.trim().parse().ok();
        }
    }
    Ok((
        rss_kb.map(|k| k.saturating_mul(1024)),
        vsz_kb.map(|k| k.saturating_mul(1024)),
        threads,
    ))
}

fn parse_kb_field(rest: &str) -> Option<u64> {
    rest.split_whitespace().next()?.parse().ok()
}

/// MemTotal, MemFree, MemAvailable, SwapTotal, SwapFree (kB).
type ProcMeminfo = (
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
);

pub fn read_proc_meminfo() -> Result<ProcMeminfo> {
    let text = fs::read_to_string("/proc/meminfo").context("read /proc/meminfo")?;
    let mut total = None;
    let mut free = None;
    let mut avail = None;
    let mut swap_total = None;
    let mut swap_free = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let val: Option<u64> = parts.next().and_then(|s| s.parse().ok());
        // values are kB
        let bytes = val.map(|k| k.saturating_mul(1024));
        match key {
            "MemTotal:" => total = bytes,
            "MemFree:" => free = bytes,
            "MemAvailable:" => avail = bytes,
            "SwapTotal:" => swap_total = bytes,
            "SwapFree:" => swap_free = bytes,
            _ => {}
        }
    }
    Ok((total, avail, free, swap_total, swap_free))
}

pub fn read_disk_usage(path: &Path) -> Result<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| anyhow!("disk path contains NUL"))?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
    if rc != 0 {
        return Err(anyhow!(
            "statvfs({}) failed: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let fr = st.f_frsize as u64;
    let total = fr.saturating_mul(st.f_blocks as u64);
    let avail = fr.saturating_mul(st.f_bavail as u64);
    Ok((total, avail))
}

pub fn collect_host_stats(settings: &AppSettings, disk_path: &Path) -> Result<HostStatsSnapshot> {
    let (mem_total, mem_avail, mem_free, swap_total, swap_free) = read_proc_meminfo()?;
    let (disk_total, disk_avail) = match read_disk_usage(disk_path) {
        Ok(v) => (Some(v.0), Some(v.1)),
        Err(e) => {
            warn!(error = %e, path = %disk_path.display(), "disk stat failed");
            (None, None)
        }
    };
    Ok(HostStatsSnapshot {
        at: Utc::now(),
        node_name: settings.node_name.clone(),
        network: settings.network.as_str().to_string(),
        arch: std::env::consts::ARCH.to_string(),
        os: std::env::consts::OS.to_string(),
        cpu_cores: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
        mem_total_bytes: mem_total,
        mem_available_bytes: mem_avail,
        mem_free_bytes: mem_free,
        swap_total_bytes: swap_total,
        swap_free_bytes: swap_free,
        disk_path: disk_path.display().to_string(),
        disk_total_bytes: disk_total,
        disk_available_bytes: disk_avail,
        startup_host: None,
    })
}

pub async fn collect_node_stats(settings: &AppSettings) -> Result<NodeStatsSnapshot> {
    let unit = primary_node_unit(settings);
    let version = resolve_node_version(settings).await;
    let pid = match unit_main_pid(&unit) {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, %unit, "MainPID lookup failed");
            None
        }
    };
    let (mut rss, mut vsz, mut threads) = (None, None, None);
    let mut uptime = None;
    if let Some(pid) = pid {
        match read_proc_status(pid) {
            Ok(v) => {
                rss = v.0;
                vsz = v.1;
                threads = v.2;
            }
            Err(e) => warn!(error = %e, pid, "read /proc status failed"),
        }
        uptime = read_proc_uptime_seconds(pid).ok().flatten();
    }
    Ok(NodeStatsSnapshot {
        at: Utc::now(),
        node_name: settings.node_name.clone(),
        network: settings.network.as_str().to_string(),
        node_kind: settings.node_kind.clone(),
        node_systemd_unit: unit,
        node_version: version,
        pid,
        rss_bytes: rss,
        vsz_bytes: vsz,
        threads,
        uptime_seconds: uptime,
        listen_addrs: Vec::new(),
        n2n_versions: Vec::new(),
        startup_network: None,
        git_commit: None,
        listen_endpoints: Vec::new(),
        listen_source: "unknown".into(),
    })
}

/// Overlay identity fields captured from node startup logs.
pub fn apply_startup_context_node(snap: &mut NodeStatsSnapshot, ctx: &StartupContext) {
    if let Some(v) = &ctx.version {
        if !v.is_empty() && (snap.node_version == "unknown" || snap.node_version.is_empty()) {
            snap.node_version = v.clone();
        } else if !v.is_empty() {
            // Prefer startup log version when present (fresher sign of life).
            snap.node_version = v.clone();
        }
    }
    if !ctx.listen_addrs.is_empty() {
        snap.listen_addrs = ctx.listen_addrs.clone();
    }
    if !ctx.n2n_versions.is_empty() {
        snap.n2n_versions = ctx.n2n_versions.clone();
    }
    if let Some(n) = &ctx.network {
        snap.startup_network = Some(n.clone());
    }
    if let Some(g) = &ctx.git_commit {
        snap.git_commit = Some(g.clone());
    }
}

/// Fill listen endpoints from the running node (cmdline / config / traces / sockets).
pub fn apply_listen_set(
    snap: &mut NodeStatsSnapshot,
    settings: &AppSettings,
    startup: Option<&StartupContext>,
) {
    let set = derive_listen(settings, startup);
    if !set.endpoints.is_empty() {
        snap.listen_endpoints = set.endpoints.clone();
        snap.listen_source = set.source.to_string();
        if snap.listen_addrs.is_empty() {
            snap.listen_addrs = set
                .endpoints
                .iter()
                .map(|e| format!("{}:{}", e.addr, e.port))
                .collect();
        }
    } else if !snap.listen_addrs.is_empty() {
        snap.listen_source = "startup_log".into();
        snap.listen_endpoints = snap
            .listen_addrs
            .iter()
            .filter_map(|s| crate::listen::parse_hostport(s))
            .collect();
    }
}

pub fn apply_startup_context_host(snap: &mut HostStatsSnapshot, ctx: &StartupContext) {
    if let Some(a) = &ctx.arch {
        snap.arch = a.clone();
    }
    if let Some(o) = &ctx.os {
        snap.os = o.clone();
    }
    if let Some(h) = &ctx.host {
        snap.startup_host = Some(h.clone());
    }
}

fn read_proc_uptime_seconds(pid: u32) -> Result<Option<u64>> {
    // /proc/<pid>/stat field 22 = starttime (clock ticks since boot)
    let text = fs::read_to_string(format!("/proc/{pid}/stat"))
        .with_context(|| format!("read /proc/{pid}/stat"))?;
    let after_comm = text
        .rfind(')')
        .map(|i| &text[i + 1..])
        .ok_or_else(|| anyhow!("bad stat format"))?;
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // fields[0] is state (stat field 3); starttime is field 22 → index 19 after comm
    let start_ticks: u64 = fields
        .get(19)
        .ok_or_else(|| anyhow!("stat missing starttime"))?
        .parse()?;
    let ticks = ticks_per_second()?;
    let uptime_boot = read_system_uptime_seconds()?;
    let start_secs = start_ticks / ticks;
    Ok(Some(uptime_boot.saturating_sub(start_secs)))
}

fn ticks_per_second() -> Result<u64> {
    let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if t <= 0 {
        return Err(anyhow!("sysconf CLK_TCK failed"));
    }
    Ok(t as u64)
}

fn read_system_uptime_seconds() -> Result<u64> {
    let text = fs::read_to_string("/proc/uptime").context("read /proc/uptime")?;
    let secs_f: f64 = text
        .split_whitespace()
        .next()
        .ok_or_else(|| anyhow!("empty uptime"))?
        .parse()?;
    Ok(secs_f as u64)
}

pub fn log_node_stats(s: &NodeStatsSnapshot) {
    let rss_mib = s.rss_bytes.map(|b| b / (1024 * 1024));
    info!(
        kind = %s.node_kind,
        unit = %s.node_systemd_unit,
        version = %s.node_version,
        pid = ?s.pid,
        rss_mib = ?rss_mib,
        rss_bytes = ?s.rss_bytes,
        threads = ?s.threads,
        uptime_s = ?s.uptime_seconds,
        listen_addrs = ?s.listen_addrs,
        listen_endpoints = ?s.listen_endpoints,
        listen_source = %s.listen_source,
        n2n_versions = ?s.n2n_versions,
        startup_network = ?s.startup_network,
        git_commit = ?s.git_commit,
        "nodestats"
    );
}

pub fn log_host_stats(s: &HostStatsSnapshot) {
    let mem_total_mib = s.mem_total_bytes.map(|b| b / (1024 * 1024));
    let mem_avail_mib = s.mem_available_bytes.map(|b| b / (1024 * 1024));
    let disk_total_gib = s.disk_total_bytes.map(|b| b / (1024 * 1024 * 1024));
    let disk_avail_gib = s.disk_available_bytes.map(|b| b / (1024 * 1024 * 1024));
    info!(
        arch = %s.arch,
        os = %s.os,
        cpu_cores = s.cpu_cores,
        mem_total_mib = ?mem_total_mib,
        mem_available_mib = ?mem_avail_mib,
        disk_path = %s.disk_path,
        disk_total_gib = ?disk_total_gib,
        disk_available_gib = ?disk_avail_gib,
        startup_host = ?s.startup_host,
        "hoststats"
    );
}

/// Collect enabled stats, INFO-log them, and return snapshots for edge submit.
pub async fn collect_and_log(
    settings: &AppSettings,
    startup: Option<&StartupContext>,
) -> (Option<NodeStatsSnapshot>, Option<HostStatsSnapshot>) {
    let mut node = None;
    let mut host = None;
    if settings.features.node_stats {
        match collect_node_stats(settings).await {
            Ok(mut snap) => {
                if let Some(ctx) = startup {
                    apply_startup_context_node(&mut snap, ctx);
                }
                apply_listen_set(&mut snap, settings, startup);
                log_node_stats(&snap);
                node = Some(snap);
            }
            Err(e) => warn!(error = %e, "nodestats collect failed"),
        }
    }
    if settings.features.host_stats {
        let disk = PathBuf::from(if settings.stats_disk_path.trim().is_empty() {
            "/"
        } else {
            settings.stats_disk_path.as_str()
        });
        match collect_host_stats(settings, &disk) {
            Ok(mut snap) => {
                if let Some(ctx) = startup {
                    apply_startup_context_host(&mut snap, ctx);
                }
                log_host_stats(&snap);
                host = Some(snap);
            }
            Err(e) => warn!(error = %e, "hoststats collect failed"),
        }
    }
    (node, host)
}

fn sample_at_iso(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Edge `POST …/submit/nodestats` body (contract fields only).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NodeStatsSubmitBody {
    pub at: String,
    pub node_name: String,
    pub network: String,
    pub node_kind: String,
    pub node_version: String,
    pub pid: Option<u32>,
    pub rss_bytes: Option<u64>,
    pub vsz_bytes: Option<u64>,
    pub threads: Option<u32>,
    pub uptime_seconds: Option<u64>,
    pub listen_endpoints: Vec<ListenEndpoint>,
    pub listen_source: String,
}

/// Edge `POST …/submit/hoststats` body (contract fields only).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostStatsSubmitBody {
    pub at: String,
    pub node_name: String,
    pub network: String,
    pub arch: String,
    pub os: String,
    pub cpu_cores: u32,
    pub mem_total_bytes: Option<u64>,
    pub mem_available_bytes: Option<u64>,
    pub mem_free_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_free_bytes: Option<u64>,
    pub disk_path: String,
    pub disk_total_bytes: Option<u64>,
    pub disk_available_bytes: Option<u64>,
}

impl From<&NodeStatsSnapshot> for NodeStatsSubmitBody {
    fn from(s: &NodeStatsSnapshot) -> Self {
        Self {
            at: sample_at_iso(s.at),
            node_name: s.node_name.clone(),
            network: s.network.clone(),
            node_kind: s.node_kind.clone(),
            node_version: s.node_version.clone(),
            pid: s.pid,
            rss_bytes: s.rss_bytes,
            vsz_bytes: s.vsz_bytes,
            threads: s.threads,
            uptime_seconds: s.uptime_seconds,
            listen_endpoints: s.listen_endpoints.clone(),
            listen_source: s.listen_source.clone(),
        }
    }
}

impl From<&HostStatsSnapshot> for HostStatsSubmitBody {
    fn from(s: &HostStatsSnapshot) -> Self {
        let disk_total = s.disk_total_bytes;
        let disk_available = match (s.disk_available_bytes, disk_total) {
            (Some(a), Some(t)) if a > t => Some(t),
            (a, _) => a,
        };
        Self {
            at: sample_at_iso(s.at),
            node_name: s.node_name.clone(),
            network: s.network.clone(),
            arch: s.arch.clone(),
            os: s.os.clone(),
            cpu_cores: s.cpu_cores.max(1),
            mem_total_bytes: s.mem_total_bytes,
            mem_available_bytes: s.mem_available_bytes,
            mem_free_bytes: s.mem_free_bytes,
            swap_total_bytes: s.swap_total_bytes,
            swap_free_bytes: s.swap_free_bytes,
            disk_path: s.disk_path.clone(),
            disk_total_bytes: disk_total,
            disk_available_bytes: disk_available,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_kb_field_basic() {
        assert_eq!(parse_kb_field("  481396 kB"), Some(481396));
    }

    #[test]
    fn meminfo_and_self_proc_readable() {
        let (total, avail, free, _, _) = read_proc_meminfo().unwrap();
        assert!(total.unwrap() > 0);
        assert!(avail.is_some() || free.is_some());
        let pid = std::process::id();
        let (rss, _vsz, threads) = read_proc_status(pid).unwrap();
        assert!(rss.unwrap() > 0);
        assert!(threads.unwrap() >= 1);
    }

    #[test]
    fn disk_root_readable() {
        let (total, avail) = read_disk_usage(Path::new("/")).unwrap();
        assert!(total > 0);
        assert!(avail > 0);
        assert!(avail <= total);
    }

    #[test]
    fn startup_context_merges_into_snapshots() {
        let settings = AppSettings {
            node_name: "t".into(),
            node_kind: "amaru".into(),
            ..Default::default()
        };
        let disk = Path::new("/");
        let mut host = collect_host_stats(&settings, disk).unwrap();
        let mut node = NodeStatsSnapshot {
            at: Utc::now(),
            node_name: "t".into(),
            network: "mainnet".into(),
            node_kind: "amaru".into(),
            node_systemd_unit: "amaru.service".into(),
            node_version: "unknown".into(),
            pid: None,
            rss_bytes: None,
            vsz_bytes: None,
            threads: None,
            uptime_seconds: None,
            listen_addrs: vec![],
            n2n_versions: vec![],
            startup_network: None,
            git_commit: None,
            listen_endpoints: Vec::new(),
            listen_source: "unknown".into(),
        };
        let ctx = StartupContext {
            node_kind: "amaru".into(),
            version: Some("10.11.0".into()),
            network: Some("preview".into()),
            listen_addrs: vec!["0.0.0.0:3000".into()],
            n2n_versions: vec![14, 15],
            arch: Some("x86_64".into()),
            os: Some("linux".into()),
            git_commit: Some("abc".into()),
            git_dirty: Some(false),
            host: Some("relay".into()),
            amaru_trace_filter: None,
            amaru_trace_ok: true,
            haskell_startup_seen: false,
        };
        apply_startup_context_node(&mut node, &ctx);
        apply_startup_context_host(&mut host, &ctx);
        assert_eq!(node.node_version, "10.11.0");
        assert_eq!(node.listen_addrs, vec!["0.0.0.0:3000".to_string()]);
        assert_eq!(node.startup_network.as_deref(), Some("preview"));
        assert_eq!(host.arch, "x86_64");
        assert_eq!(host.startup_host.as_deref(), Some("relay"));
    }

    #[test]
    fn submit_bodies_match_edge_contract_shape() {
        let at = DateTime::parse_from_rfc3339("2026-12-02T15:44:00.000Z")
            .unwrap()
            .with_timezone(&Utc);
        let node = NodeStatsSnapshot {
            at,
            node_name: "cn011".into(),
            network: "mainnet".into(),
            node_kind: "haskell".into(),
            node_systemd_unit: "cnode.service".into(),
            node_version: "11.1.3 (938cba990357ae7c4b7f95c8f75dd9d31174bbeb)".into(),
            pid: Some(1477),
            rss_bytes: Some(5_372_567_552),
            vsz_bytes: None,
            threads: Some(27),
            uptime_seconds: Some(314_756),
            listen_addrs: vec!["0.0.0.0:3001".into()],
            n2n_versions: vec![14],
            startup_network: Some("mainnet".into()),
            git_commit: Some("deadbeef".into()),
            listen_endpoints: vec![ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 3001,
            }],
            listen_source: "cmdline".into(),
        };
        let body = NodeStatsSubmitBody::from(&node);
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(v["at"], "2026-12-02T15:44:00.000Z");
        assert_eq!(v["network"], "mainnet");
        assert_eq!(v["rss_bytes"], 5_372_567_552_u64);
        assert!(v.get("listen_addrs").is_none());
        assert!(v.get("git_commit").is_none());
        assert_eq!(v["listen_source"], "cmdline");
        assert_eq!(v["listen_endpoints"][0]["port"], 3001);

        let host = HostStatsSnapshot {
            at,
            node_name: "cn011".into(),
            network: "mainnet".into(),
            arch: "x86_64".into(),
            os: "linux".into(),
            cpu_cores: 8,
            mem_total_bytes: Some(8_453_619_712),
            mem_available_bytes: Some(2_414_870_528),
            mem_free_bytes: None,
            swap_total_bytes: None,
            swap_free_bytes: None,
            disk_path: "/".into(),
            disk_total_bytes: Some(10),
            disk_available_bytes: Some(20), // invalid; clamped
            startup_host: Some("cn011".into()),
        };
        let body = HostStatsSubmitBody::from(&host);
        let v = serde_json::to_value(&body).unwrap();
        assert_eq!(v["disk_available_bytes"], 10);
        assert!(v.get("startup_host").is_none());
        assert_eq!(v["cpu_cores"], 8);

        let fixture = crate::load_testdata_json("api/nodestats_listen.json").unwrap();
        assert_eq!(fixture["listen_source"], "cmdline");
        assert_eq!(fixture["listen_endpoints"][0]["port"], 3011);
    }
}
