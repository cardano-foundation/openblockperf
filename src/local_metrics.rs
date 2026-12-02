//! Optional local read-only HTTP listener for `blockperf run`.
//!
//! Hard rule: request handlers serve in-memory state only. They must never
//! call the edge or backend. Background pollers (later) fill snapshots.

use anyhow::{Context, Result};
use serde_json::json;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// Shared snapshot for local `/metrics` and `/api/v1/*` (filled by pollers later).
#[derive(Debug, Default)]
pub struct LocalMetricsState {
    /// Set when the listener is up; used for `openblockperf_up`.
    pub listener_up: bool,
}

impl LocalMetricsState {
    fn prometheus_text(&self) -> String {
        let up = if self.listener_up { 1 } else { 0 };
        format!(
            "# HELP openblockperf_up 1 when the local metrics listener is serving.\n\
             # TYPE openblockperf_up gauge\n\
             openblockperf_up {up}\n"
        )
    }

    fn status_json(&self) -> serde_json::Value {
        json!({
            "status": if self.listener_up { "ok" } else { "starting" },
            "edge": {
                "network": { "state": "unavailable", "detail": "no successful fetch yet" },
                "client_scoped": { "state": "unavailable", "detail": "no successful fetch yet" }
            },
            "upload": { "state": "unavailable", "detail": "not wired yet" },
            "queue_depth": null,
            "propagation": {
                "state": "unavailable",
                "window_end_slot": null,
                "sample_count": null
            }
        })
    }

    fn peers_json(&self) -> serde_json::Value {
        json!({
            "state": "unavailable",
            "detail": "peer snapshot and edge enrichment not wired yet",
            "peers": []
        })
    }
}

/// Bind `host:port` and serve until `cancel` fires.
pub async fn serve(
    bind_host: String,
    port: u16,
    state: Arc<tokio::sync::RwLock<LocalMetricsState>>,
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
    state: Arc<tokio::sync::RwLock<LocalMetricsState>>,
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

async fn handle_connection(
    mut stream: TcpStream,
    state: Arc<tokio::sync::RwLock<LocalMetricsState>>,
) -> Result<()> {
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
    let path_only = path.split('?').next().unwrap_or(path);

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
            let body = snap.peers_json().to_string() + "\n";
            write_response(&mut stream, 503, "application/json", &body).await?;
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{timeout, Duration};

    async fn http_get(addr: std::net::SocketAddr, path: &str) -> String {
        let mut s = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = s.read(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    #[tokio::test]
    async fn health_metrics_status_and_peers_routes() {
        let state = Arc::new(tokio::sync::RwLock::new(LocalMetricsState::default()));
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

        let status = http_get(addr, "/api/v1/status").await;
        assert!(status.contains("200"), "{status}");
        assert!(status.contains("unavailable"), "{status}");

        let peers = http_get(addr, "/api/v1/peers").await;
        assert!(peers.contains("503"), "{peers}");

        cancel.cancel();
        serve_handle.await.unwrap().unwrap();
    }
}
