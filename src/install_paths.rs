//! Managed install layout and binary provenance.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_INSTALL_DIR: &str = "/opt/cardano/openblockperf";
pub const DEFAULT_SERVICE_NAME: &str = "openblockperf.service";
pub const DEFAULT_WRAPPER: &str = "/usr/local/bin/blockperf";
pub const PROVENANCE_FILE: &str = "install-provenance.json";
pub const UPDATE_LOCK_FILE: &str = "update.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BinaryProvenance {
    OfficialRelease,
    LocalBuild,
    External,
}

impl BinaryProvenance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OfficialRelease => "official-release",
            Self::LocalBuild => "local-build",
            Self::External => "external",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallProvenance {
    pub source: BinaryProvenance,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InstallLayout {
    pub install_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub bin_path: PathBuf,
    pub prev_bin_path: PathBuf,
    pub config_file: PathBuf,
    pub host_bench_file: PathBuf,
    pub provenance_path: PathBuf,
    pub lock_path: PathBuf,
    pub service_file: PathBuf,
    pub prev_service_file: PathBuf,
    pub wrapper_path: PathBuf,
}

impl InstallLayout {
    pub fn from_install_dir(install_dir: impl Into<PathBuf>) -> Self {
        let install_dir = install_dir.into();
        let bin_dir = install_dir.join("bin");
        let bin_path = bin_dir.join("blockperf");
        // Tests / alternative layouts can redirect the unit path.
        let service_file = std::env::var_os("OPENBLOCKPERF_SERVICE_FILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(format!("/etc/systemd/system/{DEFAULT_SERVICE_NAME}"))
            });
        let prev_service_file = {
            let mut p = service_file.clone().into_os_string();
            p.push(".prev");
            PathBuf::from(p)
        };
        let wrapper_path = std::env::var_os("OPENBLOCKPERF_WRAPPER")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_WRAPPER));
        Self {
            prev_bin_path: bin_dir.join("blockperf.prev"),
            provenance_path: install_dir.join(PROVENANCE_FILE),
            lock_path: install_dir.join(UPDATE_LOCK_FILE),
            config_file: install_dir.join("config.json"),
            host_bench_file: install_dir.join(crate::host_bench::SIDECAR_NAME),
            prev_service_file,
            wrapper_path,
            service_file,
            bin_path,
            bin_dir,
            install_dir,
        }
    }

    pub fn default_layout() -> Self {
        Self::from_install_dir(DEFAULT_INSTALL_DIR)
    }

    pub fn exists(&self) -> bool {
        self.config_file.is_file() || self.bin_path.is_file()
    }

    pub fn read_provenance(&self) -> Result<Option<InstallProvenance>> {
        if !self.provenance_path.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&self.provenance_path)
            .with_context(|| format!("read {}", self.provenance_path.display()))?;
        Ok(Some(serde_json::from_str(&raw)?))
    }

    pub fn write_provenance(&self, prov: &InstallProvenance) -> Result<()> {
        fs::create_dir_all(&self.install_dir)?;
        let raw = serde_json::to_string_pretty(prov)?;
        let tmp = self.provenance_path.with_extension("json.tmp");
        fs::write(&tmp, raw)?;
        fs::rename(&tmp, &self.provenance_path)?;
        Ok(())
    }
}

/// Exclusive update lock (pid file). Stale locks older than `stale_after` are stolen.
pub struct UpdateLock {
    path: PathBuf,
    _file: File,
}

impl UpdateLock {
    pub fn acquire(layout: &InstallLayout, stale_after: Duration) -> Result<Self> {
        fs::create_dir_all(&layout.install_dir)?;
        let path = layout.lock_path.clone();
        if path.is_file() {
            if let Ok(meta) = fs::metadata(&path) {
                if let Ok(modified) = meta.modified() {
                    if modified.elapsed().unwrap_or(Duration::ZERO) > stale_after {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
        let started = Instant::now();
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    writeln!(f, "{}", std::process::id())?;
                    return Ok(Self { path, _file: f });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if started.elapsed() > Duration::from_secs(30) {
                        bail!(
                            "another update holds {}; wait or remove a stale lock",
                            path.display()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) => return Err(e).with_context(|| format!("create {}", path.display())),
            }
        }
    }
}

impl Drop for UpdateLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn verify_sha256sums(dir: &Path, archive_name: &str) -> Result<()> {
    let sums_path = dir.join("SHA256SUMS");
    let raw =
        fs::read_to_string(&sums_path).with_context(|| format!("read {}", sums_path.display()))?;
    let mut expected = None;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts.next().ok_or_else(|| anyhow!("bad SHA256SUMS line"))?;
        let name = parts.next().ok_or_else(|| anyhow!("bad SHA256SUMS line"))?;
        let name = name.trim_start_matches('*');
        if name == archive_name {
            expected = Some(hash.to_ascii_lowercase());
            break;
        }
    }
    let expected = expected.ok_or_else(|| anyhow!("no checksum entry for {archive_name}"))?;
    let actual = sha256_file(&dir.join(archive_name))?;
    if actual != expected {
        bail!("checksum mismatch for {archive_name}: expected {expected}, got {actual}");
    }
    Ok(())
}

pub fn redact_settings_json(settings: &crate::config::AppSettings) -> serde_json::Value {
    serde_json::json!({
        "network": settings.network.as_str(),
        "api_url": settings.api_url,
        "api_key": settings
            .api_key
            .as_ref()
            .filter(|k| !k.trim().is_empty())
            .map(|_| "***"),
        "api_srv": settings.api_srv,
        "log_level": settings.log_level,
        "node_name": settings.node_name,
        "node_kind": settings.node_kind,
        "node_systemd_unit": settings.node_systemd_unit,
        "node_unit_name": settings.node_unit_name,
        "logfile_host_filter": settings.logfile_host_filter,
        "tracer_log_file": settings.tracer_log_file.as_ref().map(|p| p.display().to_string()),
        "local_addr": settings.local_addr,
        "local_port": settings.local_port,
        "ekg_url": settings.ekg_url,
        "sync_check_enabled": settings.sync_check_enabled,
        "obfuscate_internal_ips": settings.obfuscate_internal_ips,
        "check_updates": settings.check_updates.as_str(),
        "features": {
            "block_sample": settings.features.block_sample,
            "peer_events": settings.features.peer_events,
            "node_stats": settings.features.node_stats,
            "host_stats": settings.features.host_stats,
            "host_bench": settings.features.host_bench,
            "peer_traceroute": settings.features.peer_traceroute,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstallLayout::from_install_dir(dir.path());
        let p = InstallProvenance {
            source: BinaryProvenance::LocalBuild,
            version: "0.1.0".into(),
            tag: None,
            recorded_at: Some("2026-01-01T00:00:00Z".into()),
        };
        layout.write_provenance(&p).unwrap();
        let got = layout.read_provenance().unwrap().unwrap();
        assert_eq!(got.source, BinaryProvenance::LocalBuild);
        assert_eq!(got.version, "0.1.0");
    }

    #[test]
    fn update_lock_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let layout = InstallLayout::from_install_dir(dir.path());
        let a = UpdateLock::acquire(&layout, Duration::from_secs(3600)).unwrap();
        assert!(layout.lock_path.is_file());
        drop(a);
        assert!(!layout.lock_path.is_file());
        let b = UpdateLock::acquire(&layout, Duration::from_secs(3600)).unwrap();
        drop(b);
    }

    #[test]
    fn verify_sha256sums_ok() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("blockperf.tar.gz");
        fs::write(&archive, b"hello").unwrap();
        let hash = sha256_file(&archive).unwrap();
        fs::write(
            dir.path().join("SHA256SUMS"),
            format!("{hash}  blockperf.tar.gz\n"),
        )
        .unwrap();
        verify_sha256sums(dir.path(), "blockperf.tar.gz").unwrap();
    }
}
