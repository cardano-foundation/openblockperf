//! Log source readers (journalctl subprocess + file tail).

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use futures::stream::{self, BoxStream, StreamExt};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncSeekExt, BufReader, SeekFrom};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Duration};
use tracing::{debug, warn};

const STARTUP_MARKER: &str = r#""ns":"Net.Server.Local.Started""#;

fn truncate_for_log(s: &str, max_chars: usize) -> String {
    let collapsed: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = collapsed.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[async_trait]
pub trait NodeLogReader: Send {
    async fn connect(&mut self) -> Result<()>;
    async fn close(&mut self) -> Result<()>;
    fn read_messages(&mut self) -> BoxStream<'_, Result<Value>>;
}

pub struct JournalCtlLogReader {
    unit: String,
    process: Option<Child>,
}

impl JournalCtlLogReader {
    pub fn new(unit: impl Into<String>) -> Self {
        Self {
            unit: unit.into(),
            process: None,
        }
    }
}

#[async_trait]
impl NodeLogReader for JournalCtlLogReader {
    async fn connect(&mut self) -> Result<()> {
        let child = Command::new("journalctl")
            .args([
                "-f",
                "--unit",
                &self.unit,
                "-o",
                "cat",
                "--no-pager",
                "--since",
                "now",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("failed to spawn journalctl for {}", self.unit))?;
        self.process = Some(child);
        debug!(unit = %self.unit, "JournalCtlLogReader connected");
        Ok(())
    }

    async fn close(&mut self) -> Result<()> {
        if let Some(mut child) = self.process.take() {
            // journalctl -f exits promptly on SIGKILL; wait with timeout.
            let _ = child.start_kill();
            match timeout(Duration::from_secs(3), child.wait()).await {
                Ok(Ok(status)) => {
                    debug!(?status, "journalctl exited");
                }
                Ok(Err(e)) => {
                    warn!(error = %e, "journalctl wait failed");
                }
                Err(_) => {
                    warn!("journalctl did not exit in time; forcing kill");
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
        }
        Ok(())
    }

    fn read_messages(&mut self) -> BoxStream<'_, Result<Value>> {
        let Some(child) = self.process.as_mut() else {
            return stream::once(async { Err(anyhow!("journalctl not connected")) }).boxed();
        };
        let stdout = child.stdout.take();
        let Some(stdout) = stdout else {
            return stream::once(async { Err(anyhow!("journalctl stdout missing")) }).boxed();
        };
        let reader = BufReader::new(stdout);
        let lines = reader.lines();
        stream::unfold(lines, |mut lines| async move {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        return Some((Ok(Value::Null), lines));
                    }
                    match serde_json::from_str::<Value>(&line) {
                        Ok(v) => Some((Ok(v), lines)),
                        Err(e) => {
                            let preview = truncate_for_log(&line, 160);
                            warn!(
                                error = %e,
                                line = %preview,
                                "skip non-json journal line"
                            );
                            Some((Ok(Value::Null), lines))
                        }
                    }
                }
                Ok(None) => None,
                Err(e) => Some((Err(anyhow!("journalctl read failed: {e}")), lines)),
            }
        })
        .filter_map(|item| async move {
            match item {
                Ok(Value::Null) => None,
                other => Some(other),
            }
        })
        .boxed()
    }
}

/// Live file-tail state held inside the stream (not on the reader struct).
struct FileTailState {
    path: PathBuf,
    unit_filter: Option<String>,
    offset: u64,
    inode: Option<u64>,
    /// Incomplete line across reads (partial write).
    partial: String,
}

pub struct FileLogReader {
    path: PathBuf,
    unit_filter: Option<String>,
    /// Initial connect snapshot; live tracking moves into stream state.
    start_offset: u64,
    start_inode: Option<u64>,
}

impl FileLogReader {
    pub fn new(path: impl Into<PathBuf>, unit_filter: Option<String>) -> Self {
        Self {
            path: path.into(),
            unit_filter,
            start_offset: 0,
            start_inode: None,
        }
    }

    fn matches_unit(unit_filter: &Option<String>, value: &Value, raw: &str) -> bool {
        let Some(unit) = unit_filter else {
            return true;
        };
        for key in [
            "unit",
            "syslog_identifier",
            "syslogIdentifier",
            "SYSLOG_IDENTIFIER",
        ] {
            if let Some(v) = value.get(key).and_then(|v| v.as_str()) {
                if v == unit {
                    return true;
                }
            }
        }
        raw.contains(unit)
    }

    async fn file_meta(path: &Path) -> Result<(u64, u64)> {
        let meta = tokio::fs::metadata(path).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok((meta.ino(), meta.len()))
        }
        #[cfg(not(unix))]
        {
            Ok((0, meta.len()))
        }
    }
}

#[async_trait]
impl NodeLogReader for FileLogReader {
    async fn connect(&mut self) -> Result<()> {
        let (inode, len) = Self::file_meta(&self.path).await?;
        self.start_inode = Some(inode);
        self.start_offset = len;
        debug!(path = %self.path.display(), offset = len, "FileLogReader connected at EOF");
        Ok(())
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }

    fn read_messages(&mut self) -> BoxStream<'_, Result<Value>> {
        let state = FileTailState {
            path: self.path.clone(),
            unit_filter: self.unit_filter.clone(),
            offset: self.start_offset,
            inode: self.start_inode,
            partial: String::new(),
        };
        stream::unfold(state, |mut state| async move {
            loop {
                sleep(Duration::from_millis(50)).await;
                let meta = match FileLogReader::file_meta(&state.path).await {
                    Ok(m) => m,
                    Err(e) => return Some((Err(e), state)),
                };
                if let Some(prev) = state.inode {
                    if meta.0 != prev || meta.1 < state.offset {
                        // Rotated or truncated: restart from beginning.
                        state.offset = 0;
                        state.partial.clear();
                    }
                }
                state.inode = Some(meta.0);
                if meta.1 <= state.offset && state.partial.is_empty() {
                    continue;
                }
                let mut file = match File::open(&state.path).await {
                    Ok(f) => f,
                    Err(e) => return Some((Err(e.into()), state)),
                };
                if let Err(e) = file.seek(SeekFrom::Start(state.offset)).await {
                    return Some((Err(e.into()), state));
                }
                let mut reader = BufReader::new(file);
                let mut chunk = String::new();
                match reader.read_line(&mut chunk).await {
                    Ok(0) => continue,
                    Ok(n) => {
                        state.offset += n as u64;
                        if !chunk.ends_with('\n') {
                            // Partial write: hold until newline arrives.
                            state.partial.push_str(&chunk);
                            continue;
                        }
                        let mut line = std::mem::take(&mut state.partial);
                        line.push_str(&chunk);
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(v) => {
                                if FileLogReader::matches_unit(&state.unit_filter, &v, trimmed) {
                                    return Some((Ok(v), state));
                                }
                            }
                            Err(_) => continue,
                        }
                    }
                    Err(e) => return Some((Err(e.into()), state)),
                }
            }
        })
        .boxed()
    }
}

pub fn make_log_reader(
    tracer_log_file: Option<&Path>,
    journal_unit: &str,
    logfile_host_filter: &str,
) -> Box<dyn NodeLogReader> {
    if let Some(path) = tracer_log_file {
        let filter = if logfile_host_filter.is_empty() {
            None
        } else {
            Some(logfile_host_filter.to_string())
        };
        Box::new(FileLogReader::new(path, filter))
    } else {
        Box::new(JournalCtlLogReader::new(journal_unit))
    }
}

/// Convenience from [`crate::config::AppSettings`].
pub fn make_log_reader_from_settings(
    settings: &crate::config::AppSettings,
) -> Box<dyn NodeLogReader> {
    make_log_reader(
        settings.tracer_log_file.as_deref(),
        &settings.node_unit_name,
        &settings.logfile_host_filter,
    )
}

/// Replay helper: scan a file for the startup marker (used in tests / offline).
pub async fn find_startup_offset(path: &Path) -> Result<Option<u64>> {
    let content = tokio::fs::read_to_string(path).await?;
    let mut last: Option<u64> = None;
    let mut offset = 0u64;
    for line in content.lines() {
        let line_len = line.len() as u64 + 1;
        if line.contains(STARTUP_MARKER) {
            last = Some(offset);
        }
        offset += line_len;
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    fn line(ns: &str) -> String {
        format!(
            r#"{{"at":"2026-01-01T00:00:00Z","ns":"{ns}","data":{{"kind":"test"}},"host":"t"}}"#
        )
    }

    #[tokio::test]
    async fn file_reader_tails_new_json_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.json");
        tokio::fs::write(&path, b"").await.unwrap();
        let mut reader = FileLogReader::new(&path, None);
        reader.connect().await.unwrap();

        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .await
            .unwrap();
        let l = line("Net.Server.Remote.Started");
        file.write_all(l.as_bytes()).await.unwrap();
        file.write_all(b"\n").await.unwrap();
        drop(file);

        let mut stream = reader.read_messages();
        let got = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("timeout")
            .expect("item")
            .unwrap();
        assert_eq!(got["ns"], "Net.Server.Remote.Started");
    }

    #[tokio::test]
    async fn file_reader_multi_line_rotation_truncation_partial() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.json");
        tokio::fs::write(&path, b"").await.unwrap();
        let mut reader = FileLogReader::new(&path, None);
        reader.connect().await.unwrap();
        let mut stream = reader.read_messages();

        async fn append(path: &Path, data: &[u8]) {
            let mut file = tokio::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .await
                .unwrap();
            file.write_all(data).await.unwrap();
            file.flush().await.unwrap();
        }

        async fn next_ns(stream: &mut (impl StreamExt<Item = Result<Value>> + Unpin)) -> String {
            let got = tokio::time::timeout(Duration::from_secs(5), stream.next())
                .await
                .expect("timeout")
                .expect("item")
                .unwrap();
            got["ns"].as_str().unwrap().to_string()
        }

        // Several distinct records in order.
        for name in ["A", "B", "C"] {
            append(&path, format!("{}\n", line(name)).as_bytes()).await;
            assert_eq!(next_ns(&mut stream).await, name);
        }

        // Partial write then complete.
        let partial = line("PARTIAL");
        let (head, tail) = partial.split_at(20);
        append(&path, head.as_bytes()).await;
        sleep(Duration::from_millis(120)).await;
        append(&path, format!("{tail}\n").as_bytes()).await;
        assert_eq!(next_ns(&mut stream).await, "PARTIAL");

        // Truncation: rewrite shorter file with a new line (inode may stay).
        tokio::fs::write(&path, format!("{}\n", line("AFTER_TRUNC")))
            .await
            .unwrap();
        assert_eq!(next_ns(&mut stream).await, "AFTER_TRUNC");

        // Grow the file so offset is large; rotation/replace with a short file
        // is detected via size < offset even when inode is unavailable (Windows).
        for i in 0..20 {
            append(&path, format!("{}\n", line(&format!("PAD{i}"))).as_bytes()).await;
            let _ = next_ns(&mut stream).await;
        }
        let rotated = dir.path().join("node.json.1");
        tokio::fs::rename(&path, &rotated).await.unwrap();
        tokio::fs::write(&path, format!("{}\n", line("AFTER_ROTATE")))
            .await
            .unwrap();
        assert_eq!(next_ns(&mut stream).await, "AFTER_ROTATE");
    }

    #[tokio::test]
    async fn startup_marker_offset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log.txt");
        let content = format!(
            "{}\n{marker}\nmore\n",
            r#"{"ns":"other"}"#,
            marker = STARTUP_MARKER
        );
        tokio::fs::write(&path, content).await.unwrap();
        let off = find_startup_offset(&path).await.unwrap();
        assert!(off.is_some());
    }

    #[test]
    fn make_log_reader_branches_on_tracer_log_file() {
        let _journal: Box<dyn NodeLogReader> = make_log_reader(None, "cardano-tracer.service", "");
        let _file: Box<dyn NodeLogReader> = make_log_reader(
            Some(Path::new("testdata/events/handshake_success.json")),
            "cardano-tracer",
            "",
        );
    }

    #[tokio::test]
    async fn make_log_reader_file_mode_connects_without_journalctl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.json");
        tokio::fs::write(&path, b"").await.unwrap();
        let mut reader = make_log_reader(Some(path.as_path()), "u", "");
        reader
            .connect()
            .await
            .expect("file mode must connect without journalctl");
        let _ = reader.close().await;
    }

    #[tokio::test]
    async fn make_log_reader_empty_unit_accepts_all_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("node.json");
        tokio::fs::write(&path, b"").await.unwrap();
        let mut reader = make_log_reader(Some(path.as_path()), "u", "");
        reader.connect().await.unwrap();
        let mut stream = reader.read_messages();
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .await
            .unwrap();
        file.write_all(line("AcceptMe").as_bytes()).await.unwrap();
        file.write_all(b"\n").await.unwrap();
        drop(file);
        let got = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("timeout")
            .expect("item")
            .unwrap();
        assert_eq!(got["ns"], "AcceptMe");
    }

    #[tokio::test]
    async fn make_log_reader_host_filter_skips_other_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.json");
        tokio::fs::write(&path, b"").await.unwrap();
        let mut reader = make_log_reader(Some(path.as_path()), "u", "keep-me");
        reader.connect().await.unwrap();
        let mut stream = reader.read_messages();
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .await
            .unwrap();
        file.write_all(
            br#"{"at":"2026-01-01T00:00:00Z","ns":"Skip","data":{},"host":"other"}
{"at":"2026-01-01T00:00:01Z","ns":"Keep","data":{},"host":"keep-me"}
"#,
        )
        .await
        .unwrap();
        drop(file);
        let got = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .expect("timeout")
            .expect("item")
            .unwrap();
        assert_eq!(got["ns"], "Keep");
    }
}
