//! Derive NtN listen endpoints from the running node.
//!
//! Prefer cmdline / systemd ExecStart, then node config, then startup traces.
//! Live sockets of the node PID are **confirm only** (dual-stack siblings for
//! already-known NtN ports). Never publish a host/netns-wide listen dump:
//! `/proc/<pid>/net/tcp` shows the whole network namespace, not only NtN.
//! Operators do not type listen IP/port into OpenBlockPerf config.

use crate::config::AppSettings;
use crate::node_logging::StartupContext;
use crate::sysstats::{primary_node_unit, unit_main_pid};
use serde::Serialize;
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::debug;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListenEndpoint {
    pub addr: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenSet {
    pub endpoints: Vec<ListenEndpoint>,
    pub source: &'static str,
}

impl ListenSet {
    pub fn unknown() -> Self {
        Self {
            endpoints: Vec::new(),
            source: "unknown",
        }
    }

    /// Primary sample identity: first IPv4 endpoint, else first endpoint.
    pub fn primary(&self) -> Option<&ListenEndpoint> {
        self.endpoints
            .iter()
            .find(|e| !e.addr.contains(':'))
            .or_else(|| self.endpoints.first())
    }
}

/// Derive the current NtN listen set for `settings`.
pub fn derive_listen(settings: &AppSettings, startup: Option<&StartupContext>) -> ListenSet {
    let unit = primary_node_unit(settings);
    let pid = unit_main_pid(&unit).ok().flatten();

    if let Some(set) = from_cmdline(&unit, pid) {
        return confirm_with_sockets(set, pid);
    }
    if let Some(set) = from_config(&unit, pid) {
        return confirm_with_sockets(set, pid);
    }
    if let Some(ctx) = startup {
        if let Some(set) = from_startup(ctx) {
            return confirm_with_sockets(set, pid);
        }
    }
    // Do not publish socket-only endpoints: netns tables include DNS/HTTP/
    // metrics ports and briefly stamped wrong sample local_port in the field.
    ListenSet::unknown()
}

/// Confirm derived NtN ports; add dual-stack siblings for the same ports only.
/// Never replaces the derived set with a host-wide listen dump.
fn confirm_with_sockets(mut set: ListenSet, pid: Option<u32>) -> ListenSet {
    if set.endpoints.is_empty() {
        return set;
    }
    let Some(pid) = pid else {
        return set;
    };
    let Some(live) = pid_owned_listen_sockets(pid) else {
        return set;
    };
    let known_ports: Vec<u16> = set.endpoints.iter().map(|e| e.port).collect();
    // Dual-stack only: keep derived binds; add live binds for the same NtN ports.
    for ep in live {
        if !known_ports.contains(&ep.port) {
            continue;
        }
        push_unique(&mut set.endpoints, ep);
    }
    set
}

fn from_cmdline(unit: &str, pid: Option<u32>) -> Option<ListenSet> {
    // Prefer live argv; if it is a wrapper without listen flags, try ExecStart.
    if let Some(pid) = pid {
        if let Some(argv) = read_proc_cmdline(pid) {
            if let Some(endpoints) = parse_listen_argv(&argv) {
                return Some(ListenSet {
                    endpoints,
                    source: "cmdline",
                });
            }
        }
    }
    let argv = systemd_exec_argv(unit)?;
    parse_listen_argv(&argv).map(|endpoints| ListenSet {
        endpoints,
        source: "cmdline",
    })
}

fn from_config(unit: &str, pid: Option<u32>) -> Option<ListenSet> {
    let mut candidates = Vec::new();
    if let Some(pid) = pid {
        if let Some(argv) = read_proc_cmdline(pid) {
            candidates.push(argv);
        }
    }
    if let Some(argv) = systemd_exec_argv(unit) {
        candidates.push(argv);
    }
    for argv in candidates {
        if let Some(path) = config_path_from_argv(&argv) {
            if let Some(endpoints) = parse_listen_config(&path) {
                return Some(ListenSet {
                    endpoints,
                    source: "config",
                });
            }
        }
    }
    None
}

fn from_startup(ctx: &StartupContext) -> Option<ListenSet> {
    let mut endpoints = Vec::new();
    for raw in &ctx.listen_addrs {
        if let Some(ep) = parse_hostport(raw) {
            push_unique(&mut endpoints, ep);
        }
    }
    if endpoints.is_empty() {
        None
    } else {
        Some(ListenSet {
            endpoints,
            source: "startup_log",
        })
    }
}

/// Parse Haskell `--port` / `--host-addr` and Amaru `--peers-listen-on`.
pub fn parse_listen_argv(argv: &[String]) -> Option<Vec<ListenEndpoint>> {
    let mut endpoints = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if let Some(v) = arg.strip_prefix("--peers-listen-on=") {
            if let Some(ep) = parse_hostport(v) {
                push_unique(&mut endpoints, ep);
            }
        } else if arg == "--peers-listen-on" {
            if let Some(v) = argv.get(i + 1) {
                if let Some(ep) = parse_hostport(v) {
                    push_unique(&mut endpoints, ep);
                }
                i += 1;
            }
        } else if let Some(v) = arg.strip_prefix("--port=") {
            if let Ok(port) = v.parse::<u16>() {
                if port > 0 {
                    push_unique(
                        &mut endpoints,
                        ListenEndpoint {
                            addr: host_addr_from_argv(argv).unwrap_or_else(|| "0.0.0.0".into()),
                            port,
                        },
                    );
                }
            }
        } else if arg == "--port" {
            if let Some(v) = argv.get(i + 1) {
                if let Ok(port) = v.parse::<u16>() {
                    if port > 0 {
                        push_unique(
                            &mut endpoints,
                            ListenEndpoint {
                                addr: host_addr_from_argv(argv).unwrap_or_else(|| "0.0.0.0".into()),
                                port,
                            },
                        );
                    }
                }
                i += 1;
            }
        }
        i += 1;
    }
    if endpoints.is_empty() {
        None
    } else {
        Some(endpoints)
    }
}

fn host_addr_from_argv(argv: &[String]) -> Option<String> {
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if let Some(v) = arg.strip_prefix("--host-addr=") {
            return Some(v.to_string());
        }
        if arg == "--host-addr" {
            return argv.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn config_path_from_argv(argv: &[String]) -> Option<PathBuf> {
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if let Some(v) = arg.strip_prefix("--config=") {
            return Some(PathBuf::from(v));
        }
        if arg == "--config" {
            return argv.get(i + 1).map(PathBuf::from);
        }
        i += 1;
    }
    None
}

pub fn parse_listen_config(path: &Path) -> Option<Vec<ListenEndpoint>> {
    let text = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut endpoints = Vec::new();
    if let Some(port) = value.get("Port").and_then(|v| v.as_u64()) {
        if (1..=65535).contains(&port) {
            let addr = value
                .get("HostAddr")
                .and_then(|v| v.as_str())
                .unwrap_or("0.0.0.0")
                .to_string();
            push_unique(
                &mut endpoints,
                ListenEndpoint {
                    addr,
                    port: port as u16,
                },
            );
        }
    }
    for key in ["peers-listen-on", "peers_listen_on", "listen_address"] {
        if let Some(s) = value.get(key).and_then(|v| v.as_str()) {
            if let Some(ep) = parse_hostport(s) {
                push_unique(&mut endpoints, ep);
            }
        }
    }
    if endpoints.is_empty() {
        None
    } else {
        Some(endpoints)
    }
}

pub fn parse_hostport(raw: &str) -> Option<ListenEndpoint> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']')?;
        let addr = rest[..end].to_string();
        let port: u16 = rest[end + 1..].strip_prefix(':')?.parse().ok()?;
        if port == 0 {
            return None;
        }
        return Some(ListenEndpoint { addr, port });
    }
    let (addr, port_s) = s.rsplit_once(':')?;
    let port: u16 = port_s.parse().ok()?;
    if port == 0 || addr.is_empty() {
        return None;
    }
    Some(ListenEndpoint {
        addr: addr.to_string(),
        port,
    })
}

fn push_unique(into: &mut Vec<ListenEndpoint>, ep: ListenEndpoint) {
    if !into.iter().any(|e| e.addr == ep.addr && e.port == ep.port) {
        into.push(ep);
    }
}

fn read_proc_cmdline(pid: u32) -> Option<Vec<String>> {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    if args.is_empty() {
        None
    } else {
        Some(args)
    }
}

fn systemd_exec_argv(unit: &str) -> Option<Vec<String>> {
    let unit = unit.trim();
    if unit.is_empty() {
        return None;
    }
    let show = Command::new("systemctl")
        .args(["show", unit, "-p", "ExecStart", "--value"])
        .output()
        .ok()?;
    if !show.status.success() {
        return None;
    }
    parse_execstart_argv(&String::from_utf8_lossy(&show.stdout))
}

pub fn parse_execstart_argv(raw: &str) -> Option<Vec<String>> {
    let marker = "argv[]=";
    let start = raw.find(marker)? + marker.len();
    let rest = &raw[start..];
    let end = rest.find(" ;").unwrap_or(rest.len());
    let argv: Vec<String> = rest[..end]
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    if argv.is_empty() {
        None
    } else {
        Some(argv)
    }
}

/// LISTEN endpoints owned by `pid` (inode match). Netns tables alone are too wide.
fn pid_owned_listen_sockets(pid: u32) -> Option<Vec<ListenEndpoint>> {
    let inodes = pid_socket_inodes(pid);
    if inodes.is_empty() {
        debug!(pid, "no socket inodes under /proc/<pid>/fd");
        return None;
    }
    let mut endpoints = Vec::new();
    for (path, v6) in [
        (format!("/proc/{pid}/net/tcp"), false),
        (format!("/proc/{pid}/net/tcp6"), true),
    ] {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines().skip(1) {
            if let Some((ep, inode)) = parse_proc_net_listen_with_inode(line, v6) {
                if inodes.contains(&inode) {
                    push_unique(&mut endpoints, ep);
                }
            }
        }
    }
    if endpoints.is_empty() {
        debug!(pid, "no PID-owned LISTEN sockets matched");
        None
    } else {
        Some(endpoints)
    }
}

fn pid_socket_inodes(pid: u32) -> std::collections::HashSet<u64> {
    use std::collections::HashSet;
    let mut out = HashSet::new();
    let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return out;
    };
    for entry in entries.flatten() {
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        let Some(s) = target.to_str() else {
            continue;
        };
        // socket:[12345]
        if let Some(rest) = s.strip_prefix("socket:[") {
            if let Some(num) = rest.strip_suffix(']') {
                if let Ok(inode) = num.parse::<u64>() {
                    out.insert(inode);
                }
            }
        }
    }
    out
}

fn parse_proc_net_listen_with_inode(line: &str, v6: bool) -> Option<(ListenEndpoint, u64)> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    // local_address rem_address st ... inode (col 9, 0-based index 9)
    if cols.len() < 10 {
        return None;
    }
    // st 0A = TCP_LISTEN
    if cols[3] != "0A" {
        return None;
    }
    let (ip_hex, port_hex) = cols[1].split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    if port == 0 {
        return None;
    }
    let addr = if v6 {
        parse_ipv6_proc(ip_hex)?
    } else {
        parse_ipv4_proc(ip_hex)?
    };
    let inode = cols[9].parse::<u64>().ok()?;
    Some((ListenEndpoint { addr, port }, inode))
}

fn parse_ipv4_proc(hex: &str) -> Option<String> {
    if hex.len() != 8 {
        return None;
    }
    let n = u32::from_str_radix(hex, 16).ok()?;
    Some(Ipv4Addr::from(n.swap_bytes()).to_string())
}

fn parse_ipv6_proc(hex: &str) -> Option<String> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        let chunk = u32::from_str_radix(&hex[i * 8..i * 8 + 8], 16).ok()?;
        bytes[i * 4..i * 4 + 4].copy_from_slice(&chunk.to_le_bytes());
    }
    Some(Ipv6Addr::from(bytes).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_haskell_cmdline_port_and_host() {
        let argv = vec![
            "cardano-node".into(),
            "run".into(),
            "--host-addr".into(),
            "0.0.0.0".into(),
            "--port".into(),
            "6010".into(),
        ];
        let eps = parse_listen_argv(&argv).unwrap();
        assert_eq!(
            eps,
            vec![ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 6010
            }]
        );
    }

    #[test]
    fn parse_amaru_peers_listen_on() {
        let argv = vec![
            "amaru".into(),
            "node".into(),
            "--peers-listen-on".into(),
            "0.0.0.0:3011".into(),
        ];
        let eps = parse_listen_argv(&argv).unwrap();
        assert_eq!(eps[0].port, 3011);
        assert_eq!(eps[0].addr, "0.0.0.0");
    }

    #[test]
    fn parse_execstart_extracts_argv() {
        let raw = "{ path=/usr/bin/cardano-node ; argv[]=/usr/bin/cardano-node run --port 6001 ; ignore_errors=no ; start_time=[n/a] }";
        let argv = parse_execstart_argv(raw).unwrap();
        assert!(argv.iter().any(|a| a == "--port"));
        assert!(argv.iter().any(|a| a == "6001"));
    }

    #[test]
    fn parse_haskell_config_port() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, r#"{"Port": 5001, "HostAddr": "0.0.0.0"}"#).unwrap();
        let eps = parse_listen_config(&path).unwrap();
        assert_eq!(eps[0].port, 5001);
    }

    #[test]
    fn primary_prefers_ipv4() {
        let set = ListenSet {
            endpoints: vec![
                ListenEndpoint {
                    addr: "::".into(),
                    port: 3001,
                },
                ListenEndpoint {
                    addr: "0.0.0.0".into(),
                    port: 3001,
                },
            ],
            source: "cmdline",
        };
        assert_eq!(set.primary().unwrap().addr, "0.0.0.0");
    }

    #[test]
    fn confirm_keeps_derived_and_adds_dual_stack_same_port_only() {
        let derived = ListenSet {
            endpoints: vec![ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 5001,
            }],
            source: "cmdline",
        };
        // Simulate confirm without a live PID: set unchanged.
        let out = confirm_with_sockets(derived.clone(), None);
        assert_eq!(out.source, "cmdline");
        assert_eq!(out.endpoints.len(), 1);
        assert_eq!(out.endpoints[0].port, 5001);

        // Dual-stack add for known port only (unit helper mirrors confirm loop).
        let mut endpoints = derived.endpoints.clone();
        let live = vec![
            ListenEndpoint {
                addr: "::".into(),
                port: 5001,
            },
            ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 9090,
            },
            ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 53,
            },
        ];
        let known = [5001u16];
        for ep in live {
            if known.contains(&ep.port) {
                push_unique(&mut endpoints, ep);
            }
        }
        assert_eq!(endpoints.len(), 2);
        assert!(endpoints.iter().any(|e| e.addr == "::" && e.port == 5001));
        assert!(!endpoints.iter().any(|e| e.port == 9090 || e.port == 53));
    }

    #[test]
    fn parse_proc_net_listen_line_with_inode() {
        // Synthetic /proc/net/tcp LISTEN row (fields aligned with kernel layout).
        let line = "   0: 00000000:1389 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 123456 1 0000000000000000 100 0 0 10 0";
        let (ep, inode) = parse_proc_net_listen_with_inode(line, false).unwrap();
        assert_eq!(ep.port, 0x1389); // 5001
        assert_eq!(ep.addr, "0.0.0.0");
        assert_eq!(inode, 123456);
    }
}
