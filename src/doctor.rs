//! Read-only local diagnostics (`blockperf doctor`).
//!
//! No registration and no telemetry submission.

use crate::amaru::{is_amaru_message, AmaruPeerBridge};
use crate::blocksample::BlockSampleGroup;
use crate::config::AppSettings;
use crate::events::{parse_event, ParsedEvent};
use crate::node_logging::{self, assess_lines, LoggingReadiness, StartupContext};
use crate::peer::EventRole;
use crate::peer_tracker::PeerTracker;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub use crate::node_logging::{EvidenceKind, Finding};

const DEFAULT_MAX_LINES: usize = 2_000;
const DEFAULT_WINDOW_SECS: u64 = 900;
const HARD_MAX_LINES: usize = 5_000;
/// Startup markers (`run` / `build.version` / `trace.filter`) are emitted once
/// at boot and are quickly buried by Amaru DEBUG noise; search a wider span.
const STARTUP_GREP_WINDOW_SECS: u64 = 6 * 3600;
/// Amaru journals are very chatty; a plain `-n` tail often contains no
/// blocksample lines. Pull these with journalctl --grep as a second pass.
const AMARU_BLOCKSAMPLE_GREP: &str = r#"header\.announced|block\.requested|block\.received|block\.adopted|amaru::openblockperf|amaru::blockperf"#;
/// Pull Amaru identity / trace-filter startup lines even when buried past `-n`.
const AMARU_STARTUP_GREP: &str = r#""message":"(run|build\.version|trace\.filter)""#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    HaskellTracer,
    AmaruJson,
    Mixed,
    Unknown,
}

#[derive(Debug, Clone, Default)]
pub struct SignalCounts {
    pub headers: u64,
    pub requests: u64,
    pub completes: u64,
    pub adopts: u64,
    pub peer_open: u64,
    pub peer_temperature: u64,
    pub peer_close: u64,
}

#[derive(Debug, Clone)]
pub struct DoctorReport {
    pub source_label: String,
    pub source_access: EvidenceKind,
    pub source_access_detail: String,
    pub log_format: LogFormat,
    pub detected_node: String,
    pub lines_read: usize,
    pub signals: SignalCounts,
    pub complete_sample: bool,
    pub findings: Vec<Finding>,
    pub startup: Option<StartupContext>,
    pub logging_readiness: Option<LoggingReadiness>,
}

impl DoctorReport {
    pub fn print_human(&self) {
        println!("blockperf doctor");
        println!("  source: {}", self.source_label);
        println!(
            "  source_access: {:?} — {}",
            self.source_access, self.source_access_detail
        );
        println!("  log_format: {:?}", self.log_format);
        println!("  detected_node: {}", self.detected_node);
        println!("  lines_read: {}", self.lines_read);
        println!(
            "  block_signals: header={} request={} complete={} adopt={}",
            self.signals.headers,
            self.signals.requests,
            self.signals.completes,
            self.signals.adopts
        );
        println!(
            "  peer_signals: open={} temperature={} close={}",
            self.signals.peer_open, self.signals.peer_temperature, self.signals.peer_close
        );
        println!(
            "  complete_sample_observed: {}",
            if self.complete_sample { "yes" } else { "no" }
        );
        if let Some(s) = &self.startup {
            println!(
                "  startup: version={} network={:?} listen={:?} amaru_trace_ok={} haskell_startup={}",
                s.version.as_deref().unwrap_or("-"),
                s.network,
                s.listen_addrs,
                s.amaru_trace_ok,
                s.haskell_startup_seen
            );
            if let Some(trace) = &s.amaru_trace_filter {
                println!("  amaru_trace_filter: {trace}");
            }
        }
        if self.findings.is_empty() {
            println!("  findings: (none)");
        } else {
            println!("  findings:");
            for f in &self.findings {
                println!("    [{:?}] {}: {}", f.kind, f.topic, f.detail);
                if let Some(a) = &f.next_action {
                    println!("      next: {a}");
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct DoctorOptions {
    pub window_secs: u64,
    pub max_lines: usize,
    pub follow_secs: Option<u64>,
    /// When set, read this file instead of settings.tracer_log_file / journal.
    pub force_file: Option<PathBuf>,
    /// Offer restart / skip-startup recovery when startup markers are missing.
    pub interactive: bool,
}

impl Default for DoctorOptions {
    fn default() -> Self {
        Self {
            window_secs: DEFAULT_WINDOW_SECS,
            max_lines: DEFAULT_MAX_LINES,
            follow_secs: None,
            force_file: None,
            interactive: false,
        }
    }
}

pub async fn run_doctor(settings: &AppSettings, opts: DoctorOptions) -> Result<DoctorReport> {
    let mut report = run_doctor_once(settings, &opts).await?;
    if opts.interactive {
        report = maybe_recover_startup_evidence(settings, &opts, report).await?;
    }
    Ok(report)
}

async fn run_doctor_once(settings: &AppSettings, opts: &DoctorOptions) -> Result<DoctorReport> {
    let max_lines = opts.max_lines.clamp(1, HARD_MAX_LINES);
    let mut findings = Vec::new();

    let (source_label, access_kind, access_detail, lines) =
        collect_source_lines(settings, opts, max_lines, &mut findings).await?;

    let mut report = DoctorReport {
        source_label,
        source_access: access_kind,
        source_access_detail: access_detail,
        log_format: LogFormat::Unknown,
        detected_node: "undetermined".into(),
        lines_read: lines.len(),
        signals: SignalCounts::default(),
        complete_sample: false,
        findings,
        startup: None,
        logging_readiness: None,
    };

    if report.source_access == EvidenceKind::ConfigError {
        return Ok(report);
    }

    if lines.is_empty() {
        report.findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "observation_window".into(),
            detail: format!(
                "readable source but no JSON lines in the last ~{}s / {} lines",
                opts.window_secs, max_lines
            ),
            next_action: Some(
                "widen --window, use --follow, or confirm the node is emitting traces".into(),
            ),
        });
        return Ok(report);
    }

    analyze_lines(settings, &lines, &mut report);
    Ok(report)
}

fn startup_insufficient(report: &DoctorReport) -> bool {
    report.findings.iter().any(|f| {
        f.kind == EvidenceKind::InsufficientEvidence
            && (f.topic == "haskell_startup" || f.topic == "amaru_startup")
    })
}

async fn maybe_recover_startup_evidence(
    settings: &AppSettings,
    opts: &DoctorOptions,
    mut report: DoctorReport,
) -> Result<DoctorReport> {
    use std::io::{self, IsTerminal, Write};

    if !startup_insufficient(&report) {
        return Ok(report);
    }
    if !io::stdin().is_terminal() {
        return Ok(report);
    }

    let unit = if settings.node_systemd_unit.is_empty() {
        settings.node_unit_name.clone()
    } else {
        settings.node_systemd_unit.clone()
    };

    println!();
    println!("### Startup evidence ###");
    println!(
        "Startup markers were not found in the current log window \
         (common if the node was not restarted recently)."
    );
    println!();
    println!("1) Restart node unit {unit}, wait, re-scan for startup + first block samples");
    println!(
        "2) Skip startup/version check; verify live block samples{}",
        if settings.node_kind == "haskell" || settings.node_kind == "auto" {
            " (and metrics for Haskell)"
        } else {
            ""
        }
    );
    println!("A) Abort (keep current findings)");
    print!("Choice [1/2/A]: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let choice = line.trim().to_ascii_lowercase();

    match choice.as_str() {
        "1" => {
            report = recover_via_node_restart(settings, opts, &unit).await?;
        }
        "2" => {
            apply_skip_startup_check(settings, &mut report).await;
        }
        _ => {
            println!("keeping current doctor findings.");
        }
    }
    Ok(report)
}

async fn recover_via_node_restart(
    settings: &AppSettings,
    opts: &DoctorOptions,
    unit: &str,
) -> Result<DoctorReport> {
    if unit.is_empty() {
        bail!("no node systemd unit configured to restart");
    }
    println!("restarting {unit} via systemctl…");
    let status = Command::new("systemctl")
        .args(["restart", unit])
        .status()
        .with_context(|| format!("systemctl restart {unit}"))?;
    if !status.success() {
        bail!(
            "systemctl restart {unit} failed (need privileges?). \
             Re-run doctor as root/sudo or choose option 2 to skip startup check."
        );
    }

    const WAIT_SECS: u64 = 150;
    const POLL_SECS: u64 = 15;
    println!("waiting up to {WAIT_SECS}s for startup markers / block samples…");
    let mut waited = 0u64;
    let mut last = None;
    while waited <= WAIT_SECS {
        tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
        waited += POLL_SECS;
        let widened = DoctorOptions {
            window_secs: opts.window_secs.max(WAIT_SECS + 60),
            max_lines: opts.max_lines.max(2000),
            follow_secs: None,
            force_file: opts.force_file.clone(),
            interactive: false,
        };
        let report = run_doctor_once(settings, &widened).await?;
        let startup_ok = !startup_insufficient(&report);
        let samples_ok =
            report.complete_sample || report.signals.headers > 0 || report.signals.completes > 0;
        println!(
            "  t+{waited}s: startup_ok={startup_ok} samples_ok={samples_ok} lines={}",
            report.lines_read
        );
        if startup_ok || samples_ok {
            return Ok(report);
        }
        last = Some(report);
    }
    Ok(last.unwrap_or_else(|| DoctorReport {
        source_label: String::new(),
        source_access: EvidenceKind::InsufficientEvidence,
        source_access_detail: "restart wait timed out".into(),
        log_format: LogFormat::Unknown,
        detected_node: "undetermined".into(),
        lines_read: 0,
        signals: SignalCounts::default(),
        complete_sample: false,
        findings: vec![Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "startup_recovery".into(),
            detail: format!(
                "restarted {unit} but no startup markers or block samples within {WAIT_SECS}s"
            ),
            next_action: Some(
                "check node logging TraceOptions / journal unit; widen window; re-run doctor"
                    .into(),
            ),
        }],
        startup: None,
        logging_readiness: None,
    }))
}

async fn apply_skip_startup_check(settings: &AppSettings, report: &mut DoctorReport) {
    report.findings.retain(|f| {
        !(f.kind == EvidenceKind::InsufficientEvidence
            && (f.topic == "haskell_startup" || f.topic == "amaru_startup"))
    });
    report.findings.push(Finding {
        kind: EvidenceKind::Ok,
        topic: "startup_check".into(),
        detail:
            "startup/version check skipped by operator; relying on live block samples / metrics"
                .into(),
        next_action: None,
    });

    let live = report.complete_sample
        || report.signals.headers > 0
        || report.signals.completes > 0
        || report.signals.requests > 0;
    if live {
        report.findings.push(Finding {
            kind: EvidenceKind::Ok,
            topic: "block_sample".into(),
            detail: format!(
                "live block signals in window (header={} request={} complete={})",
                report.signals.headers, report.signals.requests, report.signals.completes
            ),
            next_action: None,
        });
    } else {
        report.findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "block_sample".into(),
            detail:
                "no live block_sample signals in the current window after skipping startup check"
                    .into(),
            next_action: Some(
                "wait for traffic, widen --window / --max-lines, or `blockperf doctor --follow` \
                 (follows ~30s by default) while the node is propagating"
                    .into(),
            ),
        });
    }

    if matches!(settings.node_kind.as_str(), "haskell" | "auto") {
        match crate::ekg::EkgClient::new(&settings.ekg_url) {
            Ok(client) => match client.get_node_version().await {
                Ok(v) => {
                    report.findings.push(Finding {
                        kind: EvidenceKind::Ok,
                        topic: "metrics".into(),
                        detail: format!(
                            "Haskell metrics reachable at {}; version={v}",
                            settings.ekg_url
                        ),
                        next_action: None,
                    });
                }
                Err(e) => {
                    report.findings.push(Finding {
                        kind: EvidenceKind::InsufficientEvidence,
                        topic: "metrics".into(),
                        detail: format!(
                            "could not read node version from {}: {e}",
                            settings.ekg_url
                        ),
                        next_action: Some(
                            "confirm ekg_url / Prometheus scrape endpoint is reachable".into(),
                        ),
                    });
                }
            },
            Err(e) => {
                report.findings.push(Finding {
                    kind: EvidenceKind::ConfigError,
                    topic: "metrics".into(),
                    detail: format!("invalid ekg_url {}: {e}", settings.ekg_url),
                    next_action: None,
                });
            }
        }
    }
}

/// Collect recent JSON lines from configured file or journal (shared with runtime).
pub async fn collect_source_lines(
    settings: &AppSettings,
    opts: &DoctorOptions,
    max_lines: usize,
    findings: &mut Vec<Finding>,
) -> Result<(String, EvidenceKind, String, Vec<Value>)> {
    let file_path = opts
        .force_file
        .clone()
        .or_else(|| settings.tracer_log_file.clone());

    if let Some(path) = file_path {
        let label = format!("file:{}", path.display());
        match check_file_access(&path) {
            Ok(()) => {}
            Err(detail) => {
                findings.push(Finding {
                    kind: EvidenceKind::ConfigError,
                    topic: "source_access".into(),
                    detail: detail.clone(),
                    next_action: Some(format!(
                        "ensure the OpenBlockPerf service user can read {} (group/ACL after rotate)",
                        path.display()
                    )),
                });
                return Ok((label, EvidenceKind::ConfigError, detail, vec![]));
            }
        }
        let mut lines = read_file_tail_json(&path, max_lines, &settings.logfile_host_filter)?;
        if let Some(secs) = opts.follow_secs {
            let more = follow_file_json(&path, secs, max_lines.saturating_sub(lines.len())).await?;
            lines.extend(more);
        }
        return Ok((label, EvidenceKind::Ok, "file readable".into(), lines));
    }

    let unit = settings.node_unit_name.clone();
    let label = format!("journal:{unit}");
    match read_journal_recent(&unit, opts.window_secs, max_lines) {
        Ok(mut lines) => {
            // Supplemental pass: Amaru DEBUG noise buries blocksample lines in a short
            // tail. Also useful when node_kind is still auto.
            if matches!(settings.node_kind.as_str(), "amaru" | "auto" | "") {
                let startup_window = opts.window_secs.max(STARTUP_GREP_WINDOW_SECS);
                if let Ok(extra) =
                    read_journal_grep(&unit, startup_window, max_lines, AMARU_STARTUP_GREP)
                {
                    merge_json_lines(&mut lines, extra, HARD_MAX_LINES);
                }
                if let Ok(extra) =
                    read_journal_grep(&unit, opts.window_secs, max_lines, AMARU_BLOCKSAMPLE_GREP)
                {
                    merge_json_lines(&mut lines, extra, HARD_MAX_LINES);
                }
            }
            if let Some(secs) = opts.follow_secs {
                match follow_journal_json(
                    &unit,
                    secs,
                    max_lines.saturating_sub(lines.len()).max(50),
                )
                .await
                {
                    Ok(more) => lines.extend(more),
                    Err(e) => findings.push(Finding {
                        kind: EvidenceKind::InsufficientEvidence,
                        topic: "follow".into(),
                        detail: format!("journal follow failed: {e}"),
                        next_action: Some(
                            "retry without --follow, or fix journal permissions".into(),
                        ),
                    }),
                }
            }
            Ok((
                label,
                EvidenceKind::Ok,
                format!("journalctl readable for unit {unit}"),
                lines,
            ))
        }
        Err(e) => {
            let detail = e.to_string();
            findings.push(Finding {
                kind: EvidenceKind::ConfigError,
                topic: "source_access".into(),
                detail: detail.clone(),
                next_action: Some(format!(
                    "fix node_unit_name={unit}, or add the service user to the systemd-journal group"
                )),
            });
            Ok((label, EvidenceKind::ConfigError, detail, vec![]))
        }
    }
}

fn check_file_access(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }
    fs::File::open(path)
        .map(|_| ())
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

fn read_file_tail_json(path: &Path, max_lines: usize, host_filter: &str) -> Result<Vec<Value>> {
    let raw = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut collected = Vec::new();
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !host_filter.is_empty() && !trimmed.contains(host_filter) {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            collected.push(v);
            if collected.len() >= max_lines {
                break;
            }
        }
    }
    collected.reverse();
    Ok(collected)
}

async fn follow_file_json(path: &Path, secs: u64, budget: usize) -> Result<Vec<Value>> {
    if budget == 0 {
        return Ok(vec![]);
    }
    use tokio::io::{AsyncBufReadExt, AsyncSeekExt};
    let mut out = Vec::new();
    let mut file = tokio::fs::OpenOptions::new().read(true).open(path).await?;
    let len = file.metadata().await?.len();
    file.seek(std::io::SeekFrom::Start(len)).await?;
    let mut reader = tokio::io::BufReader::new(file);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs.max(1));
    let mut buf = String::new();
    while out.len() < budget && tokio::time::Instant::now() < deadline {
        buf.clear();
        let read =
            tokio::time::timeout(Duration::from_millis(200), reader.read_line(&mut buf)).await;
        match read {
            Ok(Ok(0)) => tokio::time::sleep(Duration::from_millis(50)).await,
            Ok(Ok(_)) => {
                if let Ok(v) = serde_json::from_str::<Value>(buf.trim()) {
                    out.push(v);
                }
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {}
        }
    }
    Ok(out)
}

fn read_journal_recent(unit: &str, window_secs: u64, max_lines: usize) -> Result<Vec<Value>> {
    let since = format!("{} seconds ago", window_secs.max(1));
    let output = Command::new("journalctl")
        .args([
            "--unit",
            unit,
            "-o",
            "cat",
            "--no-pager",
            "--since",
            &since,
            "-n",
            &max_lines.to_string(),
        ])
        .output()
        .context("spawn journalctl")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("journalctl failed for unit {unit}: {stderr}");
    }
    Ok(parse_journal_cat_stdout(&output.stdout))
}

fn read_journal_grep(
    unit: &str,
    window_secs: u64,
    max_lines: usize,
    pattern: &str,
) -> Result<Vec<Value>> {
    let since = format!("{} seconds ago", window_secs.max(1));
    let output = Command::new("journalctl")
        .args([
            "--unit",
            unit,
            "-o",
            "cat",
            "--no-pager",
            "--since",
            &since,
            "--grep",
            pattern,
            "-n",
            &max_lines.to_string(),
        ])
        .output()
        .context("spawn journalctl --grep")?;
    if !output.status.success() {
        // Older journalctl / empty match can fail; treat as no supplemental lines.
        return Ok(vec![]);
    }
    Ok(parse_journal_cat_stdout(&output.stdout))
}

fn parse_journal_cat_stdout(stdout: &[u8]) -> Vec<Value> {
    let stdout = String::from_utf8_lossy(stdout);
    let mut lines = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            lines.push(v);
        }
    }
    lines
}

fn merge_json_lines(into: &mut Vec<Value>, extra: Vec<Value>, cap: usize) {
    if extra.is_empty() {
        return;
    }
    into.extend(extra);
    if into.len() > cap {
        let skip = into.len() - cap;
        into.drain(0..skip);
    }
}

async fn follow_journal_json(unit: &str, secs: u64, budget: usize) -> Result<Vec<Value>> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Command as TokioCommand;

    if budget == 0 {
        return Ok(vec![]);
    }
    let mut child = TokioCommand::new("journalctl")
        .args([
            "-f",
            "--unit",
            unit,
            "-o",
            "cat",
            "--no-pager",
            "--since",
            "now",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("spawn journalctl -f")?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("journalctl stdout missing"))?;
    let mut reader = BufReader::new(stdout).lines();
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs.max(1));
    while out.len() < budget && tokio::time::Instant::now() < deadline {
        let read = tokio::time::timeout(Duration::from_millis(250), reader.next_line()).await;
        match read {
            Ok(Ok(Some(line))) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                    out.push(v);
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => {}
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
    Ok(out)
}

fn analyze_lines(settings: &AppSettings, lines: &[Value], report: &mut DoctorReport) {
    let mut haskell = 0u64;
    let mut amaru = 0u64;
    let mut groups: HashMap<String, BlockSampleGroup> = HashMap::new();
    let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
    let mut bridge = AmaruPeerBridge::new(settings.local_addr.clone(), settings.local_port as i32);

    for raw in lines {
        let amaru_msg = is_amaru_message(raw);
        if amaru_msg {
            amaru += 1;
        } else if raw.get("ns").and_then(|v| v.as_str()).is_some() {
            haskell += 1;
        }

        if amaru_msg {
            if let Ok(Some(events)) = bridge.parse_block_events(raw) {
                for ev in events {
                    count_parsed(&ev, &mut report.signals);
                    apply_to_groups(settings, &mut groups, ev, &mut report.complete_sample);
                }
            }
            let reports = bridge.apply_message(&mut tracker, raw);
            for r in reports {
                match r.event_role {
                    EventRole::Open => report.signals.peer_open += 1,
                    EventRole::Temperature => report.signals.peer_temperature += 1,
                    EventRole::Close => report.signals.peer_close += 1,
                    _ => {}
                }
            }
            continue;
        }

        if let Ok(ev) = parse_event(raw) {
            count_parsed(&ev, &mut report.signals);
            apply_peer_haskell(&mut tracker, &ev, &mut report.signals);
            apply_to_groups(settings, &mut groups, ev, &mut report.complete_sample);
        }
    }

    report.log_format = match (haskell > 0, amaru > 0) {
        (true, true) => LogFormat::Mixed,
        (true, false) => LogFormat::HaskellTracer,
        (false, true) => LogFormat::AmaruJson,
        (false, false) => LogFormat::Unknown,
    };

    report.detected_node = match settings.node_kind.as_str() {
        "haskell" | "amaru" => settings.node_kind.clone(),
        _ => match report.log_format {
            LogFormat::HaskellTracer => "haskell".into(),
            LogFormat::AmaruJson => "amaru".into(),
            LogFormat::Mixed => "mixed".into(),
            LogFormat::Unknown => "undetermined".into(),
        },
    };

    let readiness = assess_lines(settings, lines);
    report.startup = Some(readiness.startup.clone());
    report.findings.extend(readiness.findings.iter().cloned());
    report.logging_readiness = Some(readiness);

    if report.log_format == LogFormat::Unknown {
        report.findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "log_format".into(),
            detail: "lines were JSON but neither Haskell tracer ns nor Amaru fields.message matched"
                .into(),
            next_action: Some(
                "confirm tracer/Amaru JSON logging; check logfile_host_filter if sharing a tracer file"
                    .into(),
            ),
        });
    }

    let prop = report.signals.headers
        + report.signals.requests
        + report.signals.completes
        + report.signals.adopts;
    let peers =
        report.signals.peer_open + report.signals.peer_temperature + report.signals.peer_close;

    if prop == 0 && peers == 0 && report.log_format != LogFormat::Unknown {
        report.findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "propagation_signals".into(),
            detail: "recognized node logs but no block propagation or peer session signals in window"
                .into(),
            next_action: Some(match report.detected_node.as_str() {
                "amaru" => format!(
                    "set {} and {}, restart Amaru, widen --window / use --follow",
                    node_logging::AMARU_LOG_JSON_HINT,
                    node_logging::AMARU_TRACE_HINT
                ),
                _ => {
                    "confirm TraceOptions / cardano-tracer emit ChainSync/BlockFetch and HandshakeSuccess"
                        .into()
                }
            }),
        });
    }

    if prop > 0 && !report.complete_sample {
        report.findings.push(Finding {
            kind: EvidenceKind::InsufficientEvidence,
            topic: "complete_sample".into(),
            detail: "saw partial block propagation signals but no complete is_ok sample".into(),
            next_action: Some(
                "widen the window around a tip block, or check slot/time alignment and min_age"
                    .into(),
            ),
        });
    }

    if !settings.node_systemd_unit.is_empty() {
        // Informational only; doctor does not require the node unit to parse logs.
        let _ = DateTime::<Utc>::from_timestamp(0, 0);
    }
}

fn count_parsed(ev: &ParsedEvent, signals: &mut SignalCounts) {
    match ev {
        ParsedEvent::DownloadedHeader(_) => signals.headers += 1,
        ParsedEvent::SendFetchRequest(_) => signals.requests += 1,
        ParsedEvent::CompletedBlockFetch(_) => signals.completes += 1,
        ParsedEvent::ChainAdopt(_) => signals.adopts += 1,
        _ => {}
    }
}

fn apply_to_groups(
    settings: &AppSettings,
    groups: &mut HashMap<String, BlockSampleGroup>,
    ev: ParsedEvent,
    complete: &mut bool,
) {
    let hash = match &ev {
        ParsedEvent::DownloadedHeader(e) => e.block_hash.clone(),
        ParsedEvent::SendFetchRequest(e) => e.block_hash.clone(),
        ParsedEvent::CompletedBlockFetch(e) => e.block_hash.clone(),
        ParsedEvent::ChainAdopt(e) => e.block_hash.clone(),
        _ => return,
    };
    let group = groups
        .entry(hash.clone())
        .or_insert_with(|| BlockSampleGroup::new(hash, settings.clone()));
    let _ = group.add_parsed(ev);
    if group.is_ok() {
        *complete = true;
    }
}

fn apply_peer_haskell(tracker: &mut PeerTracker, ev: &ParsedEvent, signals: &mut SignalCounts) {
    match ev {
        ParsedEvent::HandshakeSuccess(e) => {
            let reports = tracker.open_handshake(
                &e.endpoints.local_addr,
                e.endpoints.local_port,
                &e.endpoints.remote_addr,
                e.endpoints.remote_port,
                e.n2n_version,
                e.diffusion_mode.clone(),
                e.peer_sharing.clone(),
                e.peras_support.clone(),
                e.at,
                &e.ns,
            );
            if !reports.is_empty() {
                signals.peer_open += 1;
            }
        }
        ParsedEvent::Peer(e) => {
            use crate::events::PeerEventChangeType;
            match e.change_type {
                PeerEventChangeType::ColdWarm
                | PeerEventChangeType::WarmHot
                | PeerEventChangeType::HotWarm
                | PeerEventChangeType::WarmCold
                | PeerEventChangeType::HotCooling
                | PeerEventChangeType::WarmCooling
                | PeerEventChangeType::CoolingCold => {
                    let _ = tracker.set_outbound_temperature(
                        &e.endpoints.local_addr,
                        e.endpoints.local_port,
                        &e.endpoints.remote_addr,
                        e.endpoints.remote_port,
                        e.state,
                        e.at,
                        &e.ns,
                        None,
                    );
                    signals.peer_temperature += 1;
                }
            }
        }
        _ => {}
    }
}

/// Resolve default config path for post-install doctor runs.
pub fn default_service_config_path() -> PathBuf {
    crate::install_paths::InstallLayout::default_layout().config_file
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdata_dir;

    fn base_settings() -> AppSettings {
        AppSettings {
            sync_check_enabled: false,
            min_age: 0,
            network: crate::config::Network::Mainnet,
            local_addr: "198.51.100.10".into(),
            local_port: 3001,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn doctor_haskell_aligned_file_complete_sample() {
        let path = testdata_dir().join("events/phase3_haskell_aligned.ndjson");
        let mut settings = base_settings();
        settings.node_kind = "haskell".into();
        settings.tracer_log_file = Some(path.clone());
        let report = run_doctor(
            &settings,
            DoctorOptions {
                max_lines: 50,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(report.source_access, EvidenceKind::Ok);
        assert_eq!(report.log_format, LogFormat::HaskellTracer);
        assert_eq!(report.detected_node, "haskell");
        assert!(report.signals.headers > 0);
        assert!(report.signals.peer_open > 0);
        assert!(report.complete_sample, "aligned fixture should is_ok");
    }

    #[tokio::test]
    async fn doctor_amaru_file_block_and_peer() {
        // Concatenate amaru fixtures into a temp ndjson.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("amaru.ndjson");
        let mut out = String::new();
        for name in ["amaru/blocksample_86202e50.json", "amaru/peer_session.json"] {
            let v = crate::load_testdata_json(name).unwrap();
            for line in v.as_array().unwrap() {
                out.push_str(&serde_json::to_string(line).unwrap());
                out.push('\n');
            }
        }
        std::fs::write(&path, out).unwrap();
        let mut settings = base_settings();
        settings.node_kind = "amaru".into();
        settings.local_addr = "0.0.0.0".into();
        settings.local_port = 3000;
        settings.tracer_log_file = Some(path);
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.log_format, LogFormat::AmaruJson);
        assert!(report.signals.headers > 0);
        assert!(report.signals.peer_open > 0);
    }

    #[tokio::test]
    async fn doctor_quiet_readable_is_insufficient_not_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quiet.json");
        std::fs::write(&path, b"").unwrap();
        let mut settings = base_settings();
        settings.tracer_log_file = Some(path);
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.source_access, EvidenceKind::Ok);
        assert!(report
            .findings
            .iter()
            .any(|f| f.kind == EvidenceKind::InsufficientEvidence));
        assert!(!report
            .findings
            .iter()
            .any(|f| f.kind == EvidenceKind::ConfigError));
    }

    #[tokio::test]
    async fn doctor_unreadable_source_is_config_error() {
        let mut settings = base_settings();
        settings.tracer_log_file = Some(PathBuf::from("/no/such/openblockperf-doctor-path.json"));
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.source_access, EvidenceKind::ConfigError);
        assert!(report
            .findings
            .iter()
            .any(|f| f.topic == "source_access" && f.next_action.is_some()));
    }

    #[tokio::test]
    async fn doctor_shared_tracer_host_filter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.ndjson");
        std::fs::write(
            &path,
            r#"{"at":"2026-01-01T00:00:00Z","ns":"Net.Server.Remote.Started","data":{},"host":"other"}
{"at":"2026-01-01T00:00:01Z","ns":"Net.ConnectionManager.Remote.ConnectionHandler.HandshakeSuccess","data":{"connectionHandler":{"agreedOptions":{"diffusionMode":"InitiatorAndResponderDiffusionMode","peerSharing":"PeerSharingEnabled"},"versionNumber":14},"connectionId":{"localAddress":{"address":"198.51.100.10","port":"3001"},"remoteAddress":{"address":"203.0.113.50","port":"3001"}},"kind":"ConnectionHandler"},"host":"keep-me"}
"#,
        )
        .unwrap();
        let mut settings = base_settings();
        settings.tracer_log_file = Some(path);
        settings.logfile_host_filter = "keep-me".into();
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.lines_read, 1);
        assert!(report.signals.peer_open > 0);
    }

    #[tokio::test]
    async fn doctor_recognizable_without_propagation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noise_only.ndjson");
        std::fs::write(
            &path,
            r#"{"at":"2026-01-01T00:00:00Z","ns":"Net.Server.Remote.Started","data":{"kind":"test"},"host":"t"}
"#,
        )
        .unwrap();
        let mut settings = base_settings();
        settings.tracer_log_file = Some(path);
        settings.node_kind = "haskell".into();
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.log_format, LogFormat::HaskellTracer);
        assert_eq!(report.signals.headers, 0);
        assert_eq!(report.signals.peer_open, 0);
        assert!(report.findings.iter().any(|f| {
            f.topic == "propagation_signals" && f.kind == EvidenceKind::InsufficientEvidence
        }));
        assert!(!report.complete_sample);
        assert!(report
            .startup
            .as_ref()
            .is_some_and(|s| s.haskell_startup_seen));
    }

    #[tokio::test]
    async fn doctor_amaru_trace_missing_openblockperf_is_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("amaru_bad_trace.ndjson");
        std::fs::write(
            &path,
            r#"{"timestamp":"2026-12-01T17:30:04.695990Z","level":"INFO","fields":{"message":"trace.filter","provided_by_user":true,"value":"error,amaru=info,amaru::consensus=debug","var":"AMARU_TRACE"},"target":"amaru::setup"}
"#,
        )
        .unwrap();
        let mut settings = base_settings();
        settings.node_kind = "amaru".into();
        settings.tracer_log_file = Some(path);
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        assert_eq!(report.log_format, LogFormat::AmaruJson);
        assert!(report
            .findings
            .iter()
            .any(|f| f.topic == "amaru_trace" && f.kind == EvidenceKind::ConfigError));
        assert!(report
            .logging_readiness
            .as_ref()
            .is_some_and(|r| r.has_config_error));
    }

    #[tokio::test]
    async fn doctor_amaru_trace_ok_captures_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("amaru_ok_trace.ndjson");
        std::fs::write(
            &path,
            r#"{"timestamp":"2026-12-01T17:30:04.695990Z","level":"INFO","fields":{"message":"trace.filter","provided_by_user":true,"value":"error,amaru=info,amaru::blockperf=debug","var":"AMARU_TRACE"},"target":"amaru::setup"}
{"timestamp":"2026-12-01T17:35:21.131413Z","level":"INFO","fields":{"arch":"x86_64","git_commit":"abc","git_dirty":false,"message":"build.version","os":"linux","version":"10.11.0"},"target":"amaru::setup"}
{"timestamp":"2026-12-01T17:35:23.643986Z","level":"INFO","fields":{"listen_addrs":["0.0.0.0:3000"],"message":"run","n2n_versions":[14,15],"network":"preview","version":"10.11.0"},"target":"amaru::node"}
"#,
        )
        .unwrap();
        let mut settings = base_settings();
        settings.node_kind = "amaru".into();
        settings.tracer_log_file = Some(path);
        let report = run_doctor(&settings, DoctorOptions::default())
            .await
            .unwrap();
        let startup = report.startup.expect("startup context");
        assert!(startup.amaru_trace_ok);
        assert_eq!(startup.network.as_deref(), Some("preview"));
        assert_eq!(startup.listen_addrs, vec!["0.0.0.0:3000".to_string()]);
        assert!(!report
            .logging_readiness
            .as_ref()
            .is_some_and(|r| r.has_config_error));
    }
}
