//! Optional local read-only HTTP listener for `blockperf run` (Release 1).
//!
//! Hard rule: request handlers serve in-memory state only. They must never
//! call the edge or backend. Release 1 exposes cheap local metrics from the
//! submit path; edge read pollers come later.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::peer_tracker::LocalPeerView;

/// Bounded upload outcome label for Prometheus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadResult {
    Ok,
    Error,
    Timeout,
}

impl UploadResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Timeout => "timeout",
        }
    }
}

/// Classify a submit failure for metrics (timeout vs other error).
pub fn classify_submit_error(err: &anyhow::Error) -> UploadResult {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err.as_ref());
    while let Some(e) = cur {
        if let Some(re) = e.downcast_ref::<reqwest::Error>() {
            if re.is_timeout() {
                return UploadResult::Timeout;
            }
        }
        let msg = e.to_string().to_ascii_lowercase();
        if msg.contains("timed out") || msg.contains("timeout") {
            return UploadResult::Timeout;
        }
        cur = e.source();
    }
    UploadResult::Error
}

/// Shared snapshot for local `/metrics` and `/api/v1/*`.
#[derive(Debug, Default)]
pub struct LocalMetricsState {
    pub listener_up: bool,
    pub upload_ok: u64,
    pub upload_error: u64,
    pub upload_timeout: u64,
    pub last_upload_success_at: Option<DateTime<Utc>>,
    pub last_upload_error_at: Option<DateTime<Utc>>,
    /// Pending peerevent reports waiting to flush.
    pub queue_peerevent: u64,
    /// In-memory blocksample groups not yet submitted/dropped.
    pub queue_blocksample: u64,
    pub sessions_open: u64,
    pub sessions_useful: u64,
    pub node_generation: u64,
    /// Local useful (or all) open sessions; refreshed from the peer tracker.
    pub peers: Vec<LocalPeerView>,
}

pub type SharedMetrics = Arc<tokio::sync::RwLock<LocalMetricsState>>;

impl LocalMetricsState {
    pub fn record_upload(&mut self, result: UploadResult) {
        let now = Utc::now();
        match result {
            UploadResult::Ok => {
                self.upload_ok = self.upload_ok.saturating_add(1);
                self.last_upload_success_at = Some(now);
            }
            UploadResult::Error => {
                self.upload_error = self.upload_error.saturating_add(1);
                self.last_upload_error_at = Some(now);
            }
            UploadResult::Timeout => {
                self.upload_timeout = self.upload_timeout.saturating_add(1);
                self.last_upload_error_at = Some(now);
            }
        }
    }

    pub fn set_queues(&mut self, peerevent: usize, blocksample: usize) {
        self.queue_peerevent = peerevent as u64;
        self.queue_blocksample = blocksample as u64;
    }

    pub fn set_peer_snapshot(
        &mut self,
        peers: Vec<LocalPeerView>,
        open: usize,
        useful: usize,
        node_generation: u64,
    ) {
        self.peers = peers;
        self.sessions_open = open as u64;
        self.sessions_useful = useful as u64;
        self.node_generation = node_generation;
    }

    fn prometheus_text(&self) -> String {
        let up = if self.listener_up { 1 } else { 0 };
        let last_ok = self
            .last_upload_success_at
            .map(|t| t.timestamp())
            .unwrap_or(0);
        format!(
            "# HELP openblockperf_up 1 when the local metrics listener is serving.\n\
             # TYPE openblockperf_up gauge\n\
             openblockperf_up {up}\n\
             # HELP openblockperf_upload_total Cumulative upload attempts by result.\n\
             # TYPE openblockperf_upload_total counter\n\
             openblockperf_upload_total{{result=\"ok\"}} {}\n\
             openblockperf_upload_total{{result=\"error\"}} {}\n\
             openblockperf_upload_total{{result=\"timeout\"}} {}\n\
             # HELP openblockperf_queue_depth In-memory queues awaiting submit.\n\
             # TYPE openblockperf_queue_depth gauge\n\
             openblockperf_queue_depth{{kind=\"peerevent\"}} {}\n\
             openblockperf_queue_depth{{kind=\"blocksample\"}} {}\n\
             # HELP openblockperf_last_upload_success_timestamp_seconds Unix time of last successful upload; 0 if none.\n\
             # TYPE openblockperf_last_upload_success_timestamp_seconds gauge\n\
             openblockperf_last_upload_success_timestamp_seconds {last_ok}\n\
             # HELP openblockperf_sessions_open Currently open connection sessions.\n\
             # TYPE openblockperf_sessions_open gauge\n\
             openblockperf_sessions_open {}\n\
             # HELP openblockperf_sessions_useful Currently useful open sessions.\n\
             # TYPE openblockperf_sessions_useful gauge\n\
             openblockperf_sessions_useful {}\n\
             # HELP openblockperf_node_generation Local node generation counter.\n\
             # TYPE openblockperf_node_generation gauge\n\
             openblockperf_node_generation {}\n",
            self.upload_ok,
            self.upload_error,
            self.upload_timeout,
            self.queue_peerevent,
            self.queue_blocksample,
            self.sessions_open,
            self.sessions_useful,
            self.node_generation,
        )
    }

    fn status_json(&self) -> serde_json::Value {
        let queue_depth = self.queue_peerevent.saturating_add(self.queue_blocksample);
        json!({
            "status": if self.listener_up { "ok" } else { "starting" },
            "upload": {
                "ok": self.upload_ok,
                "error": self.upload_error,
                "timeout": self.upload_timeout,
                "last_success_at": self.last_upload_success_at,
                "last_error_at": self.last_upload_error_at,
            },
            "queue_depth": queue_depth,
            "queues": {
                "peerevent": self.queue_peerevent,
                "blocksample": self.queue_blocksample,
            },
            "sessions": {
                "open": self.sessions_open,
                "useful": self.sessions_useful,
                "node_generation": self.node_generation,
            },
            "edge_reads": {
                "state": "not_configured",
                "detail": "Release 1: remote tip/enrichment/publication polls are optional and not wired yet"
            }
        })
    }

    fn peers_json(&self, all: bool) -> serde_json::Value {
        let peers: Vec<&LocalPeerView> = if all {
            self.peers.iter().collect()
        } else {
            self.peers.iter().filter(|p| p.useful).collect()
        };
        json!({
            "state": "ok",
            "source": "local",
            "enrichment": "none",
            "count": peers.len(),
            "peers": peers,
        })
    }
}

/// Record an upload outcome when the local metrics listener is enabled.
pub async fn record_upload(metrics: &Option<SharedMetrics>, result: UploadResult) {
    if let Some(m) = metrics {
        m.write().await.record_upload(result);
    }
}

pub async fn set_queues(metrics: &Option<SharedMetrics>, peerevent: usize, blocksample: usize) {
    if let Some(m) = metrics {
        m.write().await.set_queues(peerevent, blocksample);
    }
}

pub async fn set_peer_snapshot(
    metrics: &Option<SharedMetrics>,
    peers: Vec<LocalPeerView>,
    open: usize,
    useful: usize,
    node_generation: u64,
) {
    if let Some(m) = metrics {
        m.write()
            .await
            .set_peer_snapshot(peers, open, useful, node_generation);
    }
}

/// Bind `host:port` and serve until `cancel` fires.
pub async fn serve(
    bind_host: String,
    port: u16,
    state: SharedMetrics,
    cancel: CancellationToken,
) -> Result<()> {
    let addr = format!("{bind_host}:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("bind local metrics listener on {addr}"))?;
    serve_listener(listener, state, cancel).await
}

/// Serve on an already-bound listener until `cancel` fires.
pub async fn serve_listener(
    listener: TcpListener,
    state: SharedMetrics,
    cancel: CancellationToken,
) -> Result<()> {
    let addr = listener
        .local_addr()
        .context("local metrics listener local_addr")?;
    {
        let mut g = state.write().await;
        g.listener_up = true;
    }
    info!(%addr, "local metrics listener started");

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                info!("local metrics listener stopping");
                break;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, peer)) => {
                        let state = state.clone();
                        tokio::spawn(async move {
                            if let Err(e) = handle_connection(stream, state).await {
                                debug!(error = %e, %peer, "local metrics connection error");
                            }
                        });
                    }
                    Err(e) => {
                        if cancel.is_cancelled() {
                            break;
                        }
                        warn!(error = %e, "local metrics accept failed");
                    }
                }
            }
        }
    }
    Ok(())
}

async fn handle_connection(mut stream: TcpStream, state: SharedMetrics) -> Result<()> {
    let mut buf = vec![0u8; 4096];
    let n = stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let (path_only, query) = match path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path, ""),
    };
    let all_peers = query.split('&').any(|p| p == "all=1" || p == "all=true");

    if method != "GET" && method != "HEAD" {
        write_response(
            &mut stream,
            405,
            "text/plain; charset=utf-8",
            "method not allowed\n",
        )
        .await?;
        return Ok(());
    }

    let snap = state.read().await;
    match path_only {
        "/health" => {
            let body = json!({ "status": "ok" }).to_string() + "\n";
            write_response(&mut stream, 200, "application/json", &body).await?;
        }
        "/metrics" => {
            let body = snap.prometheus_text();
            write_response(
                &mut stream,
                200,
                "text/plain; version=0.0.4; charset=utf-8",
                &body,
            )
            .await?;
        }
        "/api/v1/status" => {
            let body = snap.status_json().to_string() + "\n";
            write_response(&mut stream, 200, "application/json", &body).await?;
        }
        "/api/v1/peers" => {
            let body = snap.peers_json(all_peers).to_string() + "\n";
            write_response(&mut stream, 200, "application/json", &body).await?;
        }
        _ => {
            write_response(&mut stream, 404, "text/plain; charset=utf-8", "not found\n")
                .await?;
        }
    }
    Ok(())
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Cache-Control: no-store\r\n\
         \r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::peer_tracker::LocalPeerView;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{timeout, Duration};

    async fn http_get(addr: std::net::SocketAddr, path: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 8192];
        let n = s.read(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    #[test]
    fn classify_timeout_message() {
        let err = anyhow::anyhow!("operation timed out");
        assert_eq!(classify_submit_error(&err), UploadResult::Timeout);
        let err = anyhow::anyhow!("HTTP 500: boom");
        assert_eq!(classify_submit_error(&err), UploadResult::Error);
    }

    #[tokio::test]
    async fn health_metrics_status_and_peers_routes() {
        let state = Arc::new(tokio::sync::RwLock::new(LocalMetricsState::default()));
        {
            let mut g = state.write().await;
            g.record_upload(UploadResult::Ok);
            g.set_queues(2, 1);
            g.set_peer_snapshot(
                vec![LocalPeerView {
                    session_id: "s1".into(),
                    node_generation: 3,
                    remote_addr: "1.2.3.4".into(),
                    remote_port: 3001,
                    local_addr: "0.0.0.0".into(),
                    local_port: 3001,
                    we_dialed: Some(true),
                    ig_temperature: "Cold".into(),
                    outbound_temperature: "Hot".into(),
                    useful: true,
                    n2n_version: Some(14),
                    diffusion_mode: None,
                    peer_sharing: None,
                    peras_support: None,
                    opened_at: Utc::now(),
                    last_signal: Utc::now(),
                }],
                1,
                1,
                3,
            );
        }
        let cancel = CancellationToken::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel_task = cancel.clone();
        let state_task = state.clone();
        let serve_handle =
            tokio::spawn(async move { serve_listener(listener, state_task, cancel_task).await });

        timeout(Duration::from_secs(2), async {
            loop {
                if state.read().await.listener_up {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("listener marked up");

        let health = http_get(addr, "/health").await;
        assert!(health.contains("200"), "{health}");
        assert!(health.contains("\"status\":\"ok\""), "{health}");

        let metrics = http_get(addr, "/metrics").await;
        assert!(metrics.contains("openblockperf_up 1"), "{metrics}");
        assert!(
            metrics.contains("openblockperf_upload_total{result=\"ok\"} 1"),
            "{metrics}"
        );
        assert!(
            metrics.contains("openblockperf_queue_depth{kind=\"peerevent\"} 2"),
            "{metrics}"
        );
        assert!(
            metrics.contains("openblockperf_sessions_useful 1"),
            "{metrics}"
        );

        let status = http_get(addr, "/api/v1/status").await;
        assert!(status.contains("200"), "{status}");
        assert!(status.contains("\"ok\":1"), "{status}");
        assert!(status.contains("not_configured"), "{status}");

        let peers = http_get(addr, "/api/v1/peers").await;
        assert!(peers.contains("200"), "{peers}");
        assert!(peers.contains("1.2.3.4"), "{peers}");
        assert!(peers.contains("\"source\":\"local\""), "{peers}");

        cancel.cancel();
        serve_handle.await.unwrap().unwrap();
    }
}
