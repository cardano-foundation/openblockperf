//! Shared node-logging readiness for doctor, init, and collector startup.
//!
//! Log-first checks: Amaru `AMARU_LOG_JSON` + `AMARU_TRACE` (`amaru::blockperf`),
//! Haskell MachineFormat TraceOptions surface via startup + propagation markers.

use crate::amaru::is_amaru_message;
use crate::config::AppSettings;
use serde_json::Value;

/// Canonical Amaru target for blocksample DEBUG steps (current Amaru builds).
pub const AMARU_BLOCKPERF_FILTER: &str = "amaru::blockperf=debug";

/// Legacy name still accepted if an older AMARU_TRACE CSV used it.
pub const AMARU_OPENBLOCKPERF_FILTER_LEGACY: &str = "amaru::openblockperf=debug";

/// Recommended full `AMARU_TRACE` CSV. Always suggest this assignment as a whole;
/// never tell operators to set only the blockperf segment alone.
pub const AMARU_TRACE_RECOMMENDED: &str = "error,amaru=info,amaru::blockperf=debug";

/// Suggested Amaru env for SPO setup.
pub const AMARU_LOG_JSON_HINT: &str = "AMARU_LOG_JSON=true";
// Keep in sync with AMARU_TRACE_RECOMMENDED (concat! cannot take other consts).
pub const AMARU_TRACE_HINT: &str = "AMARU_TRACE=error,amaru=info,amaru::blockperf=debug";

/// Enforce recommended `AMARU_TRACE` in doctor / init suggestions.
pub const ENFORCE_AMARU_TRACE: bool = true;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    Ok,
    ConfigError,
    InsufficientEvidence,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub kind: EvidenceKind,
    pub topic: String,
    pub detail: String,
    pub next_action: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct StartupContext {
    pub node_kind: String,
    pub version: Option<String>,
    pub network: Option<String>,
    pub listen_addrs: Vec<String>,
    pub n2n_versions: Vec<i64>,
    pub arch: Option<String>,
    pub os: Option<String>,
    pub git_commit: Option<String>,
    pub git_dirty: Option<bool>,
    /// Haskell tracer `host` field when seen.
    pub host: Option<String>,
    pub amaru_trace_filter: Option<String>,
    pub amaru_trace_ok: bool,
    pub haskell_startup_seen: bool,
}

#[derive(Debug, Clone)]
pub struct LoggingReadiness {
    pub findings: Vec<Finding>,
    pub startup: StartupContext,
    pub has_config_error: bool,
}

impl LoggingReadiness {
    pub fn suggestions(&self, settings: &AppSettings) -> Vec<String> {
        let mut out = Vec::new();
        match settings.node_kind.as_str() {
            "amaru" => {
                out.push(format!("set {AMARU_LOG_JSON_HINT}"));
                out.push(format!("set {AMARU_TRACE_HINT}"));
                out.push("restart the Amaru node, then re-run `blockperf doctor`".into());
            }
            _ => {
                out.push(
                    "enable TraceOptions per docs/blockperf-traceoptions.md \
                     (IntersectMBO/cardano-node#6701 oBPF relay/producer set)"
                        .into(),
                );
                out.push(
                    "emit Stdout MachineFormat to journal, or set tracer_log_file \
                     (+ optional logfile_host_filter)"
                        .into(),
                );
                out.push(format!(
                    "journal unit={} logfile={:?} host_filter={:?}",
                    settings.node_unit_name, settings.tracer_log_file, settings.logfile_host_filter
                ));
            }
        }
        out
    }

    pub fn warn_lines(&self) -> Vec<String> {
        self.findings
            .iter()
            .filter(|f| f.kind != EvidenceKind::Ok)
            .map(|f| {
                let mut s = format!("{}: {}", f.topic, f.detail);
                if let Some(a) = &f.next_action {
                    s.push_str(&format!("; next: {a}"));
                }
                s
            })
            .collect()
    }
}

/// Assess recent JSON log lines for logging readiness and startup identity.
pub fn assess_lines(settings: &AppSettings, lines: &[Value]) -> LoggingReadiness {
    let mut startup = StartupContext {
        node_kind: settings.node_kind.clone(),
        ..Default::default()
    };
    let mut findings = Vec::new();

    let mut haskell = 0u64;
    let mut amaru = 0u64;
    let mut saw_trace_filter = false;
    let mut saw_amaru_json_shape = false;

    for raw in lines {
        if is_amaru_message(raw) {
            amaru += 1;
            saw_amaru_json_shape = true;
            parse_amaru_startup(raw, &mut startup, &mut saw_trace_filter);
        } else if raw.get("ns").and_then(|v| v.as_str()).is_some() {
            haskell += 1;
            parse_haskell_startup(raw, &mut startup);
        }
    }

    if settings.node_kind == "amaru"
        || (settings.node_kind != "haskell" && amaru > 0 && haskell == 0)
    {
        assess_amaru(
            &mut findings,
            &mut startup,
            saw_trace_filter,
            saw_amaru_json_shape,
            amaru > 0,
        );
    } else if settings.node_kind == "haskell"
        || (settings.node_kind != "amaru" && haskell > 0 && amaru == 0)
    {
        assess_haskell(&mut findings, &startup, haskell > 0);
    } else if amaru > 0 && haskell > 0 {
        // Mixed: run both lightly.
        assess_amaru(
            &mut findings,
            &mut startup,
            saw_trace_filter,
            saw_amaru_json_shape,
            true,
        );
        assess_haskell(&mut findings, &startup, true);
    }

    let has_config_error = findings.iter().any(|f| f.kind == EvidenceKind::ConfigError);

    LoggingReadiness {
        findings,
        startup,
        has_config_error,
    }
}

fn assess_amaru(
    findings: &mut Vec<Finding>,
    startup: &mut StartupContext,
    saw_trace_filter: bool,
    saw_json_shape: bool,
    saw_any_amaru: bool,
) {
    startup.node_kind = "amaru".into();

    if !saw_any_amaru {
        findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "amaru_log_json".into(),
            detail: "no Amaru JSON log lines in the observation window".into(),
            next_action: Some(format!(
                "set {AMARU_LOG_JSON_HINT}, restart Amaru, widen --window"
            )),
        });
        return;
    }

    if !saw_json_shape {
        findings.push(Finding {
            kind: EvidenceKind::ConfigError,
            topic: "amaru_log_json".into(),
            detail: "Amaru lines present but missing fields.message JSON shape".into(),
            next_action: Some(format!("set {AMARU_LOG_JSON_HINT} and restart Amaru")),
        });
    }

    if ENFORCE_AMARU_TRACE {
        if !saw_trace_filter {
            findings.push(Finding {
                kind: EvidenceKind::ConfigError,
                topic: "amaru_trace".into(),
                detail: "no trace.filter startup line for AMARU_TRACE in window".into(),
                next_action: Some(format!(
                    "set {AMARU_TRACE_HINT}, keep {AMARU_LOG_JSON_HINT}, restart Amaru so startup logs include trace.filter, re-run doctor"
                )),
            });
            startup.amaru_trace_ok = false;
        } else {
            let value = startup
                .amaru_trace_filter
                .clone()
                .unwrap_or_else(|| "(empty)".into());
            if !startup.amaru_trace_ok {
                findings.push(Finding {
                    kind: EvidenceKind::ConfigError,
                    topic: "amaru_trace".into(),
                    detail: format!(
                        "AMARU_TRACE is set but missing {AMARU_BLOCKPERF_FILTER}; value={value}"
                    ),
                    next_action: Some(format!(
                        "set {AMARU_TRACE_HINT} (replace current value), keep {AMARU_LOG_JSON_HINT}, restart Amaru"
                    )),
                });
            } else if !filter_has_recommended_baseline(&value) {
                // e.g. operator set only amaru::blockperf=debug after a partial hint
                findings.push(Finding {
                    kind: EvidenceKind::ConfigError,
                    topic: "amaru_trace".into(),
                    detail: format!(
                        "AMARU_TRACE is too narrow; need the full recommended filter. value={value}"
                    ),
                    next_action: Some(format!(
                        "set {AMARU_TRACE_HINT} (replace current value), keep {AMARU_LOG_JSON_HINT}, restart Amaru"
                    )),
                });
                // Functional blockperf target is present, but SPO setup is incomplete.
                startup.amaru_trace_ok = false;
            }
        }
    } else if !saw_trace_filter {
        // Enforcement off: still capture filter for doctor display.
        startup.amaru_trace_ok = true;
    }

    if startup.version.is_none() && startup.listen_addrs.is_empty() {
        findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "amaru_startup".into(),
            detail: "no build.version / run startup lines in window".into(),
            next_action: Some(
                "widen the window across a node restart to capture build.version and run".into(),
            ),
        });
    }
}

fn assess_haskell(findings: &mut Vec<Finding>, startup: &StartupContext, saw_haskell: bool) {
    if !saw_haskell {
        findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "haskell_startup".into(),
            detail: "no Haskell tracer JSON (ns) lines in the observation window".into(),
            next_action: Some(
                "enable Stdout MachineFormat TraceOptions (docs/blockperf-traceoptions.md), \
                 confirm journal unit or tracer_log_file"
                    .into(),
            ),
        });
        return;
    }

    if !startup.haskell_startup_seen && startup.version.is_none() {
        findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "haskell_startup".into(),
            detail: "recognized tracer JSON but no Version.NodeVersion / Startup.DiffusionInit / Net.Server.*.Started in window"
                .into(),
            next_action: Some(
                "ensure Version.NodeVersion, Startup.DiffusionInit, and Net.Server are at Info; \
                 widen window across a node restart"
                    .into(),
            ),
        });
    }
}

fn parse_amaru_startup(raw: &Value, startup: &mut StartupContext, saw_trace_filter: &mut bool) {
    let Some(fields) = raw.get("fields") else {
        return;
    };
    let Some(msg) = fields.get("message").and_then(|v| v.as_str()) else {
        return;
    };

    match msg {
        "trace.filter" => {
            *saw_trace_filter = true;
            let var = fields.get("var").and_then(|v| v.as_str()).unwrap_or("");
            let value = fields
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if var == "AMARU_TRACE" || var.is_empty() {
                startup.amaru_trace_filter = Some(value.clone());
                startup.amaru_trace_ok = filter_has_openblockperf_debug(&value);
            }
        }
        "build.version" => {
            if let Some(v) = fields.get("version").and_then(|v| v.as_str()) {
                startup.version = Some(v.to_string());
            }
            if let Some(v) = fields.get("arch").and_then(|v| v.as_str()) {
                startup.arch = Some(v.to_string());
            }
            if let Some(v) = fields.get("os").and_then(|v| v.as_str()) {
                startup.os = Some(v.to_string());
            }
            if let Some(v) = fields.get("git_commit").and_then(|v| v.as_str()) {
                startup.git_commit = Some(v.to_string());
            }
            if let Some(v) = fields.get("git_dirty").and_then(|v| v.as_bool()) {
                startup.git_dirty = Some(v);
            }
        }
        "run" => {
            if let Some(v) = fields.get("version").and_then(|v| v.as_str()) {
                startup.version = Some(v.to_string());
            }
            if let Some(v) = fields.get("network").and_then(|v| v.as_str()) {
                startup.network = Some(v.to_string());
            }
            if let Some(arr) = fields.get("listen_addrs").and_then(|v| v.as_array()) {
                startup.listen_addrs = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect();
            }
            if let Some(arr) = fields.get("n2n_versions").and_then(|v| v.as_array()) {
                startup.n2n_versions = arr.iter().filter_map(|x| x.as_i64()).collect();
            }
        }
        _ => {}
    }
}

fn parse_haskell_startup(raw: &Value, startup: &mut StartupContext) {
    let Some(ns) = raw.get("ns").and_then(|v| v.as_str()) else {
        return;
    };
    if let Some(host) = raw.get("host").and_then(|v| v.as_str()) {
        if !host.is_empty() {
            startup.host = Some(host.to_string());
        }
    }

    let data = raw.get("data");

    match ns {
        "Version.NodeVersion" => {
            startup.haskell_startup_seen = true;
            if let Some(v) = version_from_haskell_data(data) {
                startup.version = Some(v);
            }
        }
        "Startup.DiffusionInit" | "Net.Server.Remote.Started" | "Net.Server.Local.Started" => {
            startup.haskell_startup_seen = true;
            if let Some(addrs) = listen_from_haskell_data(data) {
                if !addrs.is_empty() {
                    startup.listen_addrs = addrs;
                }
            }
        }
        _ => {}
    }
}

fn version_from_haskell_data(data: Option<&Value>) -> Option<String> {
    let data = data?;
    // Common shapes: data.version / data.nodeVersion / data.NodeVersion / plain string fields.
    for key in ["version", "nodeVersion", "NodeVersion", "pkgVersion"] {
        if let Some(s) = data.get(key).and_then(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    if let Some(obj) = data.as_object() {
        for (_k, v) in obj {
            if let Some(s) = v.as_str() {
                if s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

fn listen_from_haskell_data(data: Option<&Value>) -> Option<Vec<String>> {
    let data = data?;
    for key in ["addresses", "listenAddresses", "addr", "address"] {
        if let Some(arr) = data.get(key).and_then(|v| v.as_array()) {
            let addrs: Vec<String> = arr
                .iter()
                .filter_map(|x| {
                    if let Some(s) = x.as_str() {
                        Some(s.to_string())
                    } else if let Some(obj) = x.as_object() {
                        let a = obj.get("address").and_then(|v| v.as_str())?;
                        let p = obj.get("port").and_then(|v| {
                            v.as_str()
                                .map(|s| s.to_string())
                                .or_else(|| v.as_u64().map(|n| n.to_string()))
                        })?;
                        Some(format!("{a}:{p}"))
                    } else {
                        None
                    }
                })
                .collect();
            if !addrs.is_empty() {
                return Some(addrs);
            }
        }
        if let Some(s) = data.get(key).and_then(|v| v.as_str()) {
            return Some(vec![s.to_string()]);
        }
    }
    None
}

/// True when the AMARU_TRACE CSV includes `amaru::blockperf=debug` (or legacy openblockperf).
pub fn filter_has_openblockperf_debug(value: &str) -> bool {
    trace_csv_parts(value)
        .any(|p| p == AMARU_BLOCKPERF_FILTER || p == AMARU_OPENBLOCKPERF_FILTER_LEGACY)
}

/// True when AMARU_TRACE includes the recommended baseline segments
/// (`error`, `amaru=info`, and `amaru::blockperf=debug`). Extra targets are fine.
pub fn filter_has_recommended_baseline(value: &str) -> bool {
    let parts: Vec<&str> = trace_csv_parts(value).collect();
    parts.contains(&"error")
        && parts.contains(&"amaru=info")
        && parts
            .iter()
            .any(|p| *p == AMARU_BLOCKPERF_FILTER || *p == AMARU_OPENBLOCKPERF_FILTER_LEGACY)
}

fn trace_csv_parts(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(|p| p.trim()).filter(|p| !p.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn amaru_settings() -> AppSettings {
        AppSettings {
            node_kind: "amaru".into(),
            ..Default::default()
        }
    }

    #[test]
    fn filter_detects_openblockperf_debug() {
        assert!(filter_has_openblockperf_debug(
            "error,amaru=info,amaru::blockperf=debug,amaru::consensus::tip=debug"
        ));
        // Legacy openblockperf name still accepted.
        assert!(filter_has_openblockperf_debug(
            "error,amaru=info,amaru::openblockperf=debug"
        ));
        assert!(!filter_has_openblockperf_debug(
            "error,amaru=info,amaru::blockperf=info"
        ));
    }

    #[test]
    fn filter_recommended_baseline_requires_full_set() {
        assert!(filter_has_recommended_baseline(AMARU_TRACE_RECOMMENDED));
        assert!(filter_has_recommended_baseline(
            "error,amaru=info,amaru::blockperf=debug,amaru::consensus::tip=debug"
        ));
        assert!(!filter_has_recommended_baseline(AMARU_BLOCKPERF_FILTER));
        assert!(!filter_has_recommended_baseline(
            "amaru=info,amaru::blockperf=debug"
        ));
        assert!(filter_has_openblockperf_debug(AMARU_BLOCKPERF_FILTER));
    }

    #[test]
    fn assess_amaru_trace_filter_only_is_config_error() {
        let lines = vec![json!({
            "timestamp":"2026-12-01T17:30:04.695990Z",
            "level":"INFO",
            "fields":{
                "message":"trace.filter",
                "value":"amaru::blockperf=debug",
                "var":"AMARU_TRACE"
            },
            "target":"amaru::setup"
        })];
        let r = assess_lines(&amaru_settings(), &lines);
        assert!(r.has_config_error);
        // Target present but baseline too narrow → amaru_trace_ok cleared.
        assert!(!r.startup.amaru_trace_ok);
        let finding = r
            .findings
            .iter()
            .find(|f| f.topic == "amaru_trace")
            .expect("amaru_trace finding");
        let next = finding.next_action.as_deref().unwrap_or("");
        assert!(next.contains(AMARU_TRACE_HINT));
        assert!(!next.contains(&format!("add {AMARU_BLOCKPERF_FILTER}")));
    }

    #[test]
    fn assess_amaru_trace_ok() {
        let lines = vec![
            json!({
                "timestamp":"2026-12-01T17:30:04.695990Z",
                "level":"INFO",
                "fields":{
                    "message":"trace.filter",
                    "provided_by_user":true,
                    "value":"error,amaru=info,amaru::blockperf=debug",
                    "var":"AMARU_TRACE"
                },
                "target":"amaru::setup"
            }),
            json!({
                "timestamp":"2026-12-01T17:35:21.131413Z",
                "level":"INFO",
                "fields":{
                    "arch":"x86_64",
                    "git_commit":"2c94ba03b64baae4628a0db5e5ff7273a4194f44",
                    "git_dirty":false,
                    "message":"build.version",
                    "os":"linux",
                    "version":"10.11.20261127"
                },
                "target":"amaru::setup"
            }),
            json!({
                "timestamp":"2026-12-01T17:35:23.643986Z",
                "level":"INFO",
                "fields":{
                    "listen_addrs":["0.0.0.0:3000"],
                    "message":"run",
                    "n2n_versions":[11,12,13,14,15],
                    "network":"preview",
                    "version":"10.11.20261127 (2c94ba0)"
                },
                "target":"amaru::node"
            }),
        ];
        let r = assess_lines(&amaru_settings(), &lines);
        assert!(!r.has_config_error);
        assert!(r.startup.amaru_trace_ok);
        assert_eq!(r.startup.arch.as_deref(), Some("x86_64"));
        assert_eq!(r.startup.os.as_deref(), Some("linux"));
        assert_eq!(r.startup.network.as_deref(), Some("preview"));
        assert_eq!(r.startup.listen_addrs, vec!["0.0.0.0:3000".to_string()]);
        assert_eq!(r.startup.n2n_versions, vec![11, 12, 13, 14, 15]);
    }

    #[test]
    fn assess_amaru_run_alone_clears_startup_insufficient() {
        // Production Amaru often shows `run` without a nearby `build.version`
        // once DEBUG noise fills a short journal tail.
        let lines = vec![json!({
            "timestamp":"2026-12-09T15:58:30.737840Z",
            "level":"INFO",
            "fields":{
                "listen_addrs":["0.0.0.0:3011"],
                "message":"run",
                "n2n_versions":[11,12,13,14,15],
                "network":"mainnet",
                "version":"10.11.20261204 (d1f9771)"
            },
            "target":"amaru::node"
        })];
        let r = assess_lines(&amaru_settings(), &lines);
        assert!(
            !r.findings
                .iter()
                .any(|f| f.topic == "amaru_startup"),
            "run with version+listen_addrs must satisfy amaru_startup"
        );
        assert_eq!(
            r.startup.version.as_deref(),
            Some("10.11.20261204 (d1f9771)")
        );
        assert_eq!(r.startup.listen_addrs, vec!["0.0.0.0:3011".to_string()]);
        assert_eq!(r.startup.network.as_deref(), Some("mainnet"));
    }

    #[test]
    fn assess_amaru_trace_wrong_target_is_config_error() {
        let lines = vec![json!({
            "timestamp":"2026-12-01T17:30:04.695990Z",
            "level":"INFO",
            "fields":{
                "message":"trace.filter",
                "value":"error,amaru=info,amaru::consensus=debug",
                "var":"AMARU_TRACE"
            },
            "target":"amaru::setup"
        })];
        let r = assess_lines(&amaru_settings(), &lines);
        assert!(!r.startup.amaru_trace_ok);
        assert!(r.has_config_error);
        assert!(r.findings.iter().any(|f| f.topic == "amaru_trace"));
    }

    #[test]
    fn assess_haskell_startup_version() {
        let s = AppSettings {
            node_kind: "haskell".into(),
            ..Default::default()
        };
        let lines = vec![
            json!({
                "at":"2026-01-01T00:00:00Z",
                "ns":"Version.NodeVersion",
                "data":{"version":"10.5.1"},
                "host":"relay-a"
            }),
            json!({
                "at":"2026-01-01T00:00:01Z",
                "ns":"Net.Server.Remote.Started",
                "data":{"addresses":[{"address":"0.0.0.0","port":"3001"}]},
                "host":"relay-a"
            }),
        ];
        let r = assess_lines(&s, &lines);
        assert!(!r.has_config_error);
        assert!(r.startup.haskell_startup_seen);
        assert_eq!(r.startup.version.as_deref(), Some("10.5.1"));
        assert_eq!(r.startup.host.as_deref(), Some("relay-a"));
        assert_eq!(r.startup.listen_addrs, vec!["0.0.0.0:3001".to_string()]);
    }
}
