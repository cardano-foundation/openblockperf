//! One-shot host performance index (CPU, memory, disk).
//!
//! Scores live in `host-bench.json` next to config, not in operator-edited
//! `config.json`. Consent is `features.host_bench`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use tracing::{info, warn};

/// Recipe id. Bump when the workload changes so backends can compare like with like.
pub const BENCH_VERSION: u32 = 1;
pub const DISK_FILE_BYTES: u32 = 30_720;
pub const SIDECAR_NAME: &str = "host-bench.json";

const CPU_BUF_BYTES: usize = 1 << 20;
const MEM_BYTES: usize = 64 << 20;

/// Fixed production workload so scores stay comparable across hosts.
#[derive(Debug, Clone, Copy)]
struct BenchRecipe {
    cpu_single_iters: u32,
    cpu_multi_iters_per_thread: u32,
    mem_bytes: usize,
    disk_files: u32,
}

impl BenchRecipe {
    fn production() -> Self {
        Self {
            cpu_single_iters: 40_000,
            cpu_multi_iters_per_thread: 40_000,
            mem_bytes: MEM_BYTES,
            disk_files: 256,
        }
    }

    #[cfg(test)]
    fn quick() -> Self {
        Self {
            cpu_single_iters: 8,
            cpu_multi_iters_per_thread: 8,
            mem_bytes: 1 << 20,
            disk_files: 8,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostBenchResult {
    pub bench_version: u32,
    pub client_version: String,
    pub at: String,
    pub duration_ms: u64,
    pub cpu_single_ms: u64,
    pub cpu_multi_ms: u64,
    pub cpu_cores: u32,
    pub arch: String,
    pub os: String,
    pub mem_write_mib_s: f64,
    pub mem_read_mib_s: f64,
    pub disk_write_mib_s: f64,
    pub disk_read_mib_s: f64,
    pub disk_files: u32,
    pub disk_file_bytes: u32,
    pub score_sha256: String,
    #[serde(default)]
    pub submitted: bool,
}

impl HostBenchResult {
    pub fn scores_canonical(&self) -> String {
        format!(
            "v{}|{}|{}|{}|{}|{}|{:.6}|{:.6}|{:.6}|{:.6}|{}|{}",
            self.bench_version,
            self.cpu_single_ms,
            self.cpu_multi_ms,
            self.cpu_cores,
            self.arch,
            self.os,
            self.mem_write_mib_s,
            self.mem_read_mib_s,
            self.disk_write_mib_s,
            self.disk_read_mib_s,
            self.disk_files,
            self.disk_file_bytes
        )
    }

    pub fn compute_hash(&self) -> String {
        hex::encode(Sha256::digest(self.scores_canonical().as_bytes()))
    }

    pub fn hash_ok(&self) -> bool {
        !self.score_sha256.is_empty() && self.score_sha256 == self.compute_hash()
    }

    /// Submit body without local bookkeeping fields.
    pub fn submit_body(&self) -> serde_json::Value {
        serde_json::json!({
            "bench_version": self.bench_version,
            "client_version": self.client_version,
            "at": self.at,
            "duration_ms": self.duration_ms,
            "cpu_single_ms": self.cpu_single_ms,
            "cpu_multi_ms": self.cpu_multi_ms,
            "cpu_cores": self.cpu_cores,
            "arch": self.arch,
            "os": self.os,
            "mem_write_mib_s": self.mem_write_mib_s,
            "mem_read_mib_s": self.mem_read_mib_s,
            "disk_write_mib_s": self.disk_write_mib_s,
            "disk_read_mib_s": self.disk_read_mib_s,
            "disk_files": self.disk_files,
            "disk_file_bytes": self.disk_file_bytes,
        })
    }
}

pub fn sidecar_path(install_dir: &Path) -> PathBuf {
    install_dir.join(SIDECAR_NAME)
}

/// Sidecar next to the loaded config file, else the default install path.
pub fn sidecar_for_runtime(config_path: Option<&Path>) -> PathBuf {
    if let Some(cfg) = config_path {
        if let Some(parent) = cfg.parent() {
            return parent.join(SIDECAR_NAME);
        }
    }
    sidecar_path(Path::new(crate::install_paths::DEFAULT_INSTALL_DIR))
}

pub fn load_sidecar(path: &Path) -> Result<Option<HostBenchResult>> {
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let parsed: HostBenchResult =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", path.display()))?;
    if !parsed.hash_ok() {
        warn!(path = %path.display(), "host-bench.json hash mismatch; ignoring forged or edited scores");
        return Ok(None);
    }
    Ok(Some(parsed))
}

pub fn write_sidecar(path: &Path, result: &HostBenchResult) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_string_pretty(result)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, raw)?;
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o640));
    }
    Ok(())
}

/// Run the fixed recipe. `work_dir` is a writable temp parent (install dir).
pub fn run_host_bench(work_dir: &Path, client_version: &str) -> Result<HostBenchResult> {
    run_host_bench_recipe(work_dir, client_version, BenchRecipe::production())
}

fn run_host_bench_recipe(
    work_dir: &Path,
    client_version: &str,
    recipe: BenchRecipe,
) -> Result<HostBenchResult> {
    lower_priority();
    let started = Instant::now();
    let work_dir = writable_work_dir(work_dir)?;

    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let cpu_single_ms = bench_cpu_single(recipe.cpu_single_iters)?;
    print_progress("CPU single", cpu_single_ms);
    let cpu_multi_ms = bench_cpu_multi(cpu_cores.max(1), recipe.cpu_multi_iters_per_thread)?;
    print_progress("CPU multi", cpu_multi_ms);
    let (mem_write_mib_s, mem_read_mib_s) = bench_memory(recipe.mem_bytes)?;
    print_progress("Memory write", mem_write_mib_s.round() as u64);
    print_progress("Memory read", mem_read_mib_s.round() as u64);
    let (disk_write_mib_s, disk_read_mib_s) = bench_disk(&work_dir, recipe.disk_files)?;
    print_progress("Disk write", disk_write_mib_s.round() as u64);
    print_progress("Disk read", disk_read_mib_s.round() as u64);

    let mut result = HostBenchResult {
        bench_version: BENCH_VERSION,
        client_version: client_version.to_string(),
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        duration_ms: started.elapsed().as_millis() as u64,
        cpu_single_ms,
        cpu_multi_ms,
        cpu_cores,
        arch: std::env::consts::ARCH.to_string(),
        os: std::env::consts::OS.to_string(),
        mem_write_mib_s,
        mem_read_mib_s,
        disk_write_mib_s,
        disk_read_mib_s,
        disk_files: recipe.disk_files,
        disk_file_bytes: DISK_FILE_BYTES,
        score_sha256: String::new(),
        submitted: false,
    };
    result.score_sha256 = result.compute_hash();
    info!(
        duration_ms = result.duration_ms,
        cpu_single_ms = result.cpu_single_ms,
        cpu_multi_ms = result.cpu_multi_ms,
        mem_write_mib_s = result.mem_write_mib_s,
        disk_write_mib_s = result.disk_write_mib_s,
        "host bench complete"
    );
    Ok(result)
}

fn print_progress(label: &str, value: u64) {
    println!("{label}: {value}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

/// True when this client version has not yet stored a sidecar result.
pub fn sidecar_needs_run(path: &Path, client_version: &str) -> bool {
    match load_sidecar(path) {
        Ok(Some(r)) => r.client_version != client_version,
        _ => true,
    }
}

fn writable_work_dir(preferred: &Path) -> Result<PathBuf> {
    if fs::create_dir_all(preferred).is_ok() {
        let probe = preferred.join(".host-bench-write-probe");
        if fs::write(&probe, b"ok").is_ok() {
            let _ = fs::remove_file(&probe);
            return Ok(preferred.to_path_buf());
        }
    }
    let fallback = std::env::temp_dir().join("openblockperf-host-bench");
    fs::create_dir_all(&fallback)
        .with_context(|| format!("create bench work dir {}", fallback.display()))?;
    Ok(fallback)
}

fn lower_priority() {
    #[cfg(unix)]
    {
        unsafe {
            libc::nice(10);
        }
        let pid = std::process::id().to_string();
        let _ = Command::new("ionice")
            .args(["-c", "3", "-p", &pid])
            .status();
    }
}

fn bench_cpu_single(iters: u32) -> Result<u64> {
    let buf = vec![0x5Au8; CPU_BUF_BYTES];
    let t0 = Instant::now();
    cpu_hash_iters(&buf, iters);
    Ok(t0.elapsed().as_millis() as u64)
}

fn bench_cpu_multi(cores: u32, iters: u32) -> Result<u64> {
    let t0 = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..cores {
        handles.push(std::thread::spawn(move || {
            let buf = vec![0x5Au8; CPU_BUF_BYTES];
            cpu_hash_iters(&buf, iters);
        }));
    }
    for h in handles {
        h.join()
            .map_err(|_| anyhow::anyhow!("cpu bench thread panicked"))?;
    }
    Ok(t0.elapsed().as_millis() as u64)
}

fn cpu_hash_iters(buf: &[u8], iters: u32) {
    let mut acc = [0u8; 32];
    for i in 0..iters {
        let mut hasher = Sha256::new();
        hasher.update(buf);
        hasher.update(i.to_le_bytes());
        hasher.update(acc);
        acc.copy_from_slice(&hasher.finalize());
    }
    std::hint::black_box(acc);
}

fn bench_memory(bytes: usize) -> Result<(f64, f64)> {
    let mut buf = vec![0u8; bytes];
    let t0 = Instant::now();
    for (i, b) in buf.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    std::hint::black_box(&buf);
    let write_s = t0.elapsed().as_secs_f64().max(1e-9);
    let t1 = Instant::now();
    let mut sum = 0u64;
    for chunk in buf.chunks(4096) {
        sum = sum.wrapping_add(chunk.iter().map(|b| *b as u64).sum::<u64>());
    }
    std::hint::black_box(sum);
    let read_s = t1.elapsed().as_secs_f64().max(1e-9);
    let mib = bytes as f64 / (1024.0 * 1024.0);
    Ok((mib / write_s, mib / read_s))
}

fn bench_disk(work_dir: &Path, files: u32) -> Result<(f64, f64)> {
    let dir = work_dir.join(".host-bench-tmp");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let payload = vec![0xA5u8; DISK_FILE_BYTES as usize];
    let t0 = Instant::now();
    for i in 0..files {
        let path = dir.join(format!("b{i:04}.bin"));
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        f.write_all(&payload)?;
        f.sync_all()?;
    }
    let write_s = t0.elapsed().as_secs_f64().max(1e-9);
    let t1 = Instant::now();
    let mut buf = vec![0u8; DISK_FILE_BYTES as usize];
    for i in 0..files {
        let path = dir.join(format!("b{i:04}.bin"));
        let mut f = File::open(&path)?;
        f.read_exact(&mut buf)?;
        std::hint::black_box(&buf);
    }
    let read_s = t1.elapsed().as_secs_f64().max(1e-9);
    let _ = fs::remove_dir_all(&dir);
    let mib = (files as f64) * (DISK_FILE_BYTES as f64) / (1024.0 * 1024.0);
    Ok((mib / write_s, mib / read_s))
}

/// Run, persist sidecar, and submit when an ApiKey is present.
pub async fn run_persist_and_maybe_submit(
    settings: &crate::config::AppSettings,
    install_dir: &Path,
    client_version: &str,
) -> Result<()> {
    println!("running host performance bench (about 1 minute)...");
    let result = run_host_bench(install_dir, client_version)?;
    let sidecar = sidecar_path(install_dir);
    write_sidecar(&sidecar, &result)?;
    println!(
        "host bench written to {} (cpu_single_ms={} cpu_multi_ms={})",
        sidecar.display(),
        result.cpu_single_ms,
        result.cpu_multi_ms
    );
    if crate::config::has_api_key(settings) {
        let _ = submit_pending_bench(settings, &sidecar).await?;
    } else {
        println!("no api_key yet; host bench will submit on first run after registration");
    }
    Ok(())
}

/// CLI entry: `blockperf host-bench` (also used by update after the new binary is in place).
pub async fn run_host_bench_cmd(
    settings: crate::config::AppSettings,
    install_dir: &Path,
) -> Result<()> {
    if !settings.features.host_bench {
        println!("features.host_bench is false; skipping host bench");
        return Ok(());
    }
    run_persist_and_maybe_submit(&settings, install_dir, crate::app::CLIENT_VERSION).await
}

/// Load sidecar, submit if needed. Returns true when a submit succeeded.
pub async fn submit_pending_bench(
    settings: &crate::config::AppSettings,
    sidecar: &Path,
) -> Result<bool> {
    if !settings.features.host_bench {
        return Ok(false);
    }
    if !crate::config::has_api_key(settings) {
        return Ok(false);
    }
    let Some(mut result) = load_sidecar(sidecar)? else {
        return Ok(false);
    };
    if result.submitted {
        return Ok(false);
    }
    let mut api = crate::apiclient::ApiClient::new(settings.clone(), false).await?;
    match api.submit_hostbench(&result).await {
        Ok(()) => {
            result.submitted = true;
            write_sidecar(sidecar, &result)?;
            info!("hostbench submitted");
            Ok(true)
        }
        Err(e) => {
            warn!(error = %e, "hostbench submit failed; will retry on next start");
            Ok(false)
        }
    }
}

pub fn require_hash_ok(result: &HostBenchResult) -> Result<()> {
    if result.hash_ok() {
        Ok(())
    } else {
        bail!("host bench hash mismatch")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> HostBenchResult {
        let mut r = HostBenchResult {
            bench_version: 1,
            client_version: "3.11.261222".into(),
            at: "2026-12-22T08:00:00.000Z".into(),
            duration_ms: 1000,
            cpu_single_ms: 100,
            cpu_multi_ms: 40,
            cpu_cores: 4,
            arch: "x86_64".into(),
            os: "linux".into(),
            mem_write_mib_s: 1000.0,
            mem_read_mib_s: 2000.0,
            disk_write_mib_s: 50.0,
            disk_read_mib_s: 80.0,
            disk_files: 256,
            disk_file_bytes: DISK_FILE_BYTES,
            score_sha256: String::new(),
            submitted: false,
        };
        r.score_sha256 = r.compute_hash();
        r
    }

    #[test]
    fn hash_roundtrip_and_reject_tamper() {
        let r = sample();
        assert!(r.hash_ok());
        let mut bad = r.clone();
        bad.cpu_single_ms = 1;
        assert!(!bad.hash_ok());
    }

    #[test]
    fn sidecar_ignores_hash_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let path = sidecar_path(dir.path());
        let mut r = sample();
        write_sidecar(&path, &r).unwrap();
        assert!(load_sidecar(&path).unwrap().is_some());
        r.cpu_multi_ms = 9;
        let raw = serde_json::to_string_pretty(&r).unwrap();
        fs::write(&path, raw).unwrap();
        assert!(load_sidecar(&path).unwrap().is_none());
    }

    #[test]
    fn sidecar_needs_run_when_missing_or_other_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = sidecar_path(dir.path());
        assert!(sidecar_needs_run(&path, "3.11.261222"));
        let r = sample();
        write_sidecar(&path, &r).unwrap();
        assert!(!sidecar_needs_run(&path, "3.11.261222"));
        assert!(sidecar_needs_run(&path, "3.11.261223"));
    }

    #[test]
    fn recipe_writes_comparable_shape() {
        let dir = tempfile::tempdir().unwrap();
        let r = run_host_bench_recipe(dir.path(), "test", BenchRecipe::quick()).unwrap();
        assert_eq!(r.bench_version, BENCH_VERSION);
        assert_eq!(r.disk_file_bytes, DISK_FILE_BYTES);
        assert!(r.hash_ok());
        assert!(r.cpu_single_ms > 0 || r.duration_ms > 0);
        assert!(r.mem_read_mib_s > 0.0);
        assert!(r.disk_write_mib_s > 0.0);
        let body = r.submit_body();
        assert!(body.get("submitted").is_none());
        assert_eq!(body["disk_file_bytes"], 30720);
        assert_eq!(body["bench_version"], 1);
        require_hash_ok(&r).unwrap();
    }
}
