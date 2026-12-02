//! Resolve the running node binary version for clientinfo.
//!
//! Haskell: Prometheus/EKG metrics at `ekg_url`.
//! Amaru:
//! 1. Prometheus text at `ekg_url` when OTEL exporter is reachable
//! 2. `systemctl` MainPID → `/proc/<pid>/exe --version` (running binary)
//! 3. systemd ExecStart path → `"$path" --version` (on-disk binary)

use crate::config::AppSettings;
use crate::ekg::{version_from_prometheus_samples, EkgClient};
use std::path::PathBuf;
use std::process::Command;
use tracing::{debug, warn};

pub async fn resolve_node_version(settings: &AppSettings) -> String {
    match settings.node_kind.as_str() {
        "amaru" => resolve_amaru_version(settings).await,
        _ => resolve_haskell_version(settings).await,
    }
}

async fn resolve_haskell_version(settings: &AppSettings) -> String {
    match EkgClient::new(&settings.ekg_url) {
        Ok(ekg) => match ekg.get_node_version().await {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e, "EKG node version failed");
                "unknown".into()
            }
        },
        Err(e) => {
            warn!(error = %e, "EKG client init failed");
            "unknown".into()
        }
    }
}

async fn resolve_amaru_version(settings: &AppSettings) -> String {
    if let Some(v) = try_metrics_url(&settings.ekg_url).await {
        return v;
    }
    let unit = primary_unit(settings);
    if let Some(v) = try_unit_mainpid_exe_version(&unit) {
        return v;
    }
    if let Some(v) = try_systemd_exec_version(&unit) {
        return v;
    }
    warn!("amaru node version unavailable (metrics/MainPID/ExecStart); using unknown");
    "unknown".into()
}

fn primary_unit(settings: &AppSettings) -> String {
    let systemd = settings.node_systemd_unit.trim();
    if !systemd.is_empty() {
        return systemd.to_string();
    }
    settings.node_unit_name.trim().to_string()
}

async fn try_metrics_url(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let ekg = EkgClient::new(url).ok()?;
    match ekg.fetch().await {
        Ok(samples) => {
            let v = version_from_prometheus_samples(&samples);
            if v.is_some() {
                debug!(%url, version = ?v, "node version from metrics");
            } else {
                debug!(%url, "metrics reachable but no version samples");
            }
            v
        }
        Err(e) => {
            debug!(error = %e, %url, "metrics version scrape failed");
            None
        }
    }
}

/// Prefer the mapped running binary via MainPID (same-UID usually required).
fn try_unit_mainpid_exe_version(unit: &str) -> Option<String> {
    let unit = unit.trim();
    if unit.is_empty() {
        return None;
    }
    let show = Command::new("systemctl")
        .args(["show", unit, "-p", "MainPID", "--value"])
        .output()
        .ok()?;
    if !show.status.success() {
        return None;
    }
    let pid = String::from_utf8_lossy(&show.stdout).trim().to_string();
    if pid.is_empty() || pid == "0" {
        return None;
    }
    let exe = PathBuf::from(format!("/proc/{pid}/exe"));
    match run_version(&exe) {
        Some(v) => {
            debug!(%pid, %v, "node version from MainPID /proc/exe");
            Some(v)
        }
        None => {
            debug!(%pid, "MainPID /proc/exe --version unavailable (permissions?)");
            None
        }
    }
}

fn try_systemd_exec_version(unit: &str) -> Option<String> {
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
    let raw = String::from_utf8_lossy(&show.stdout);
    // ExecStart={ path=/usr/bin/amaru ; argv[]=/usr/bin/amaru node run ; ... }
    let path = raw
        .split_whitespace()
        .find_map(|tok| {
            tok.strip_prefix("path=")
                .map(|p| p.trim_end_matches(';').to_string())
        })
        .filter(|p| !p.is_empty())?;
    let v = run_version(PathBuf::from(&path).as_path())?;
    debug!(%path, %v, "node version from systemd ExecStart --version");
    Some(v)
}

fn run_version(bin: &std::path::Path) -> Option<String> {
    let out = Command::new(bin).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ekg::parse_prometheus_text;

    #[test]
    fn metrics_parser_used_for_amaru_shape() {
        let text = r#"cardano_node_metrics_cardano_build_info{revision="deadbeef",version="10.11.20261127"} 1"#;
        let samples = parse_prometheus_text(text);
        assert_eq!(
            version_from_prometheus_samples(&samples).as_deref(),
            Some("10.11.20261127 (deadbeef)")
        );
    }

    #[test]
    fn primary_unit_prefers_systemd_unit() {
        let s = AppSettings {
            node_systemd_unit: "amaru.service".into(),
            node_unit_name: "other.service".into(),
            ..Default::default()
        };
        assert_eq!(primary_unit(&s), "amaru.service");
    }
}
