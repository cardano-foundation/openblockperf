//! Detect config keys that an older file never stored, suggest defaults, and fill them.
//!
//! Doctor reports the gaps. Interactive update asks. Unattended update / first
//! start of a newer binary writes the suggested defaults.

use crate::config::{load_config_value, AppSettings};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::io::{self, IsTerminal, Write};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Bool,
    String,
    Number,
}

#[derive(Debug, Clone)]
pub struct MissingKey {
    pub path: &'static str,
    pub explain: &'static str,
    pub suggested: Value,
    pub kind: KeyKind,
    /// When false, unattended fill still writes the suggestion, but interactive
    /// update applies it without a prompt (used for host_bench when host_stats is on).
    pub ask: bool,
}

#[derive(Debug, Clone)]
pub struct ConfigAudit {
    pub missing: Vec<MissingKey>,
}

impl ConfigAudit {
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty()
    }

    pub fn print_doctor(&self, path: &Path) {
        println!("  config_file: {}", path.display());
        if self.missing.is_empty() {
            println!("  config_keys: current schema present");
            return;
        }
        println!(
            "  config_keys: {} missing or never configured",
            self.missing.len()
        );
        for key in &self.missing {
            println!(
                "    {} missing; suggested {}",
                key.path,
                display_value(&key.suggested)
            );
            println!("      {}", key.explain);
        }
        println!(
            "      next: sudo blockperf update   # interactive asks; --yes writes these defaults"
        );
    }

    pub fn print_applied(&self) {
        if self.missing.is_empty() {
            return;
        }
        println!("new config keys written with defaults:");
        for key in &self.missing {
            println!(
                "  {} = {}  ({})",
                key.path,
                display_value(&key.suggested),
                key.explain
            );
        }
    }
}

/// Compare the on-disk file with the current schema. Does not write.
pub fn audit_config_file(path: &Path) -> Result<ConfigAudit> {
    let raw = load_config_value(path)?;
    let mut settings = AppSettings::default();
    crate::config::apply_config_file(&mut settings, path)?;
    Ok(audit_value(&raw, &settings))
}

pub fn audit_value(raw: &Value, settings: &AppSettings) -> ConfigAudit {
    let obj = raw.as_object();
    let mut missing = Vec::new();
    for spec in catalog(settings) {
        if !key_present(obj, spec.path, spec.aliases) {
            missing.push(MissingKey {
                path: spec.path,
                explain: spec.explain,
                suggested: spec.suggested,
                kind: spec.kind,
                ask: spec.ask,
            });
        }
    }
    ConfigAudit { missing }
}

/// Write suggested defaults for every missing key. Returns the audit that was applied.
pub fn apply_missing_defaults(path: &Path) -> Result<ConfigAudit> {
    let audit = audit_config_file(path)?;
    if audit.missing.is_empty() {
        return Ok(audit);
    }
    write_keys(path, &audit.missing)?;
    Ok(audit)
}

/// Interactive fill: ask when `ask` is true, otherwise take the suggestion.
pub fn prompt_missing_keys(path: &Path) -> Result<ConfigAudit> {
    let mut audit = audit_config_file(path)?;
    if audit.missing.is_empty() {
        return Ok(audit);
    }
    println!();
    println!("### New or never configured settings ###");
    println!(
        "This config is missing {} key(s) used by the current client.",
        audit.missing.len()
    );
    for key in &mut audit.missing {
        if !key.ask {
            println!(
                "{}: default {} ({})",
                key.path,
                display_value(&key.suggested),
                key.explain
            );
            continue;
        }
        key.suggested = prompt_one(key)?;
    }
    write_keys(path, &audit.missing)?;
    audit.print_applied();
    Ok(audit)
}

pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

struct KeySpec {
    path: &'static str,
    aliases: &'static [&'static str],
    explain: &'static str,
    suggested: Value,
    kind: KeyKind,
    ask: bool,
}

fn catalog(settings: &AppSettings) -> Vec<KeySpec> {
    let host_stats_on = settings.features.host_stats;
    vec![
        spec(
            "log_level",
            &[],
            "Rust client log level.",
            json!(settings.log_level),
            KeyKind::String,
            true,
        ),
        spec(
            "check_updates",
            &[],
            "GitHub release checks: off, notify, or auto.",
            json!(settings.check_updates.as_str()),
            KeyKind::String,
            true,
        ),
        spec(
            "node_kind",
            &[],
            "Node implementation: auto, haskell, or amaru.",
            json!(settings.node_kind),
            KeyKind::String,
            true,
        ),
        spec(
            "features.block_sample",
            &["features.blocksample"],
            "Collect block propagation samples.",
            json!(settings.features.block_sample),
            KeyKind::Bool,
            true,
        ),
        spec(
            "features.peer_events",
            &["features.peerevents"],
            "Track peer connection lifecycle.",
            json!(settings.features.peer_events),
            KeyKind::Bool,
            true,
        ),
        spec(
            "features.node_stats",
            &["features.nodestats"],
            "Hourly node process stats and listen endpoints.",
            json!(settings.features.node_stats),
            KeyKind::Bool,
            true,
        ),
        spec(
            "features.host_stats",
            &["features.hoststats"],
            "Hourly host CPU / memory / disk usage.",
            json!(settings.features.host_stats),
            KeyKind::Bool,
            true,
        ),
        spec(
            "features.host_bench",
            &["features.hostbench"],
            "One-shot CPU/memory/disk bench. Default Yes when host_stats is already enabled.",
            json!(host_stats_on),
            KeyKind::Bool,
            // Ask only when the operator previously opted out of host stats.
            !host_stats_on,
        ),
        spec(
            "features.peer_traceroute",
            &["features.traceroute"],
            "Peer traceroute enrichment. Kept off until implemented.",
            json!(false),
            KeyKind::Bool,
            false,
        ),
        spec(
            "stats_interval_secs",
            &[],
            "Seconds between node_stats / host_stats submits.",
            json!(settings.stats_interval_secs),
            KeyKind::Number,
            true,
        ),
        spec(
            "stats_disk_path",
            &[],
            "Filesystem path for host_stats disk usage.",
            json!(settings.stats_disk_path),
            KeyKind::String,
            true,
        ),
        spec(
            "client_edge_poll_interval_secs",
            &[],
            "How often the client polls the edge for cached data.",
            json!(settings.client_edge_poll_interval_secs),
            KeyKind::Number,
            true,
        ),
        spec(
            "obfuscate_internal_ips",
            &["obfuscate_ips"],
            "Extra public IPs rewritten before submit.",
            json!(settings.obfuscate_internal_ips),
            KeyKind::String,
            false,
        ),
    ]
}

fn spec(
    path: &'static str,
    aliases: &'static [&'static str],
    explain: &'static str,
    suggested: Value,
    kind: KeyKind,
    ask: bool,
) -> KeySpec {
    KeySpec {
        path,
        aliases,
        explain,
        suggested,
        kind,
        ask,
    }
}

fn key_present(obj: Option<&Map<String, Value>>, path: &str, aliases: &[&str]) -> bool {
    if path_present(obj, path) {
        return true;
    }
    aliases.iter().any(|a| path_present(obj, a))
}

fn path_present(obj: Option<&Map<String, Value>>, path: &str) -> bool {
    let Some(root) = obj else {
        return false;
    };
    if let Some((head, tail)) = path.split_once('.') {
        return root
            .get(head)
            .and_then(|v| v.as_object())
            .is_some_and(|child| child.contains_key(tail));
    }
    root.contains_key(path)
}

fn prompt_one(key: &MissingKey) -> Result<Value> {
    println!();
    println!("### {} ###", key.path);
    println!("{}", key.explain);
    println!("Suggested default: {}", display_value(&key.suggested));
    match key.kind {
        KeyKind::Bool => {
            let default_yes = key.suggested.as_bool().unwrap_or(false);
            Ok(json!(confirm_yn(default_yes)?))
        }
        KeyKind::String | KeyKind::Number => {
            let raw = prompt_line("Value", &display_value(&key.suggested))?;
            parse_typed(&raw, key.kind)
        }
    }
}

fn parse_typed(raw: &str, kind: KeyKind) -> Result<Value> {
    match kind {
        KeyKind::Bool => match raw.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" | "true" | "1" => Ok(json!(true)),
            "n" | "no" | "false" | "0" => Ok(json!(false)),
            other => bail!("expected yes/no, got {other:?}"),
        },
        KeyKind::Number => {
            let n: u64 = raw
                .trim()
                .parse()
                .map_err(|_| anyhow!("expected a number, got {raw:?}"))?;
            Ok(json!(n))
        }
        KeyKind::String => Ok(json!(raw.trim())),
    }
}

fn confirm_yn(default_yes: bool) -> Result<bool> {
    if default_yes {
        print!("Enable? [Y/n] ");
    } else {
        print!("Enable? [y/N] ");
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

fn prompt_line(prompt: &str, default: &str) -> Result<String> {
    print!("{prompt} [{default}]: ");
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

fn write_keys(path: &Path, keys: &[MissingKey]) -> Result<()> {
    let mut value = load_config_value(path)?;
    let obj = value
        .as_object_mut()
        .ok_or_else(|| anyhow!("config root must be a JSON/YAML object"))?;
    for key in keys {
        insert_path(obj, key.path, key.suggested.clone());
    }
    write_config_value(path, &value)
}

fn insert_path(obj: &mut Map<String, Value>, path: &str, value: Value) {
    if let Some((head, tail)) = path.split_once('.') {
        let entry = obj
            .entry(head.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        if let Some(child) = entry.as_object_mut() {
            child.insert(tail.to_string(), value);
        }
        return;
    }
    obj.insert(path.to_string(), value);
}

fn write_config_value(path: &Path, value: &Value) -> Result<()> {
    let suffix = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = match suffix.as_str() {
        "yaml" | "yml" => serde_yaml::to_string(value)?,
        _ => serde_json::to_string_pretty(value)?,
    };
    let tmp = path.with_extension("migrate.tmp");
    std::fs::write(&tmp, body).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename onto {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o640));
    }
    Ok(())
}

fn display_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_host_bench_defaults_yes_when_host_stats_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"features":{"host_stats":true,"block_sample":true}}"#,
        )
        .unwrap();
        let audit = audit_config_file(&path).unwrap();
        let bench = audit
            .missing
            .iter()
            .find(|k| k.path == "features.host_bench")
            .expect("host_bench missing");
        assert_eq!(bench.suggested, json!(true));
        assert!(!bench.ask);
    }

    #[test]
    fn missing_host_bench_asks_when_host_stats_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, r#"{"features":{"host_stats":false}}"#).unwrap();
        let audit = audit_config_file(&path).unwrap();
        let bench = audit
            .missing
            .iter()
            .find(|k| k.path == "features.host_bench")
            .expect("host_bench missing");
        assert_eq!(bench.suggested, json!(false));
        assert!(bench.ask);
    }

    #[test]
    fn apply_defaults_writes_host_bench_and_keeps_api_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"api_key":"keep-me","features":{"host_stats":true}}"#,
        )
        .unwrap();
        let audit = apply_missing_defaults(&path).unwrap();
        assert!(audit
            .missing
            .iter()
            .any(|k| k.path == "features.host_bench"));
        let raw = load_config_value(&path).unwrap();
        assert_eq!(raw["api_key"], "keep-me");
        assert_eq!(raw["features"]["host_bench"], true);
        assert_eq!(raw["features"]["host_stats"], true);
        let again = audit_config_file(&path).unwrap();
        assert!(again
            .missing
            .iter()
            .all(|k| k.path != "features.host_bench"));
    }

    #[test]
    fn explicit_host_bench_false_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"features":{"host_stats":true,"host_bench":false}}"#,
        )
        .unwrap();
        apply_missing_defaults(&path).unwrap();
        let raw = load_config_value(&path).unwrap();
        assert_eq!(raw["features"]["host_bench"], false);
    }
}
