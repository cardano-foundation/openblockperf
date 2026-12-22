//! Long-running service orchestration (TaskGroup equivalent).

use crate::amaru::{is_amaru_message, AmaruPeerBridge};
use crate::apiclient::ApiClient;
use crate::blocksample::BlockSampleGroup;
use crate::config::{AppSettings, CheckUpdates};
use crate::doctor::{collect_source_lines, DoctorOptions, EvidenceKind, Finding};
use crate::ekg::EkgClient;
use crate::events::{parse_event, EventError, ParsedEvent};
use crate::install_paths::DEFAULT_INSTALL_DIR;
use crate::listen::{derive_listen, ListenSet};
use crate::local_metrics::{self, SharedMetrics, UploadResult};
use crate::logreader::{make_log_reader, NodeLogReader};
use crate::node_logging::{assess_lines, StartupContext};
use crate::node_version::resolve_node_version;
use crate::peer_tracker::PeerTracker;
use crate::release_check::{
    check_default_repo, log_service_update_banner, DEFAULT_CHECK_INTERVAL_SECS,
};
use crate::sysstats;
use crate::update_cmd::{run_update, UpdateOptions};
use anyhow::Result;
use futures::StreamExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, Notify, RwLock};
use tokio::time::{interval, Duration};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Blockperf {
    settings: AppSettings,
}

impl Blockperf {
    pub fn new(settings: AppSettings) -> Self {
        Self { settings }
    }

    /// Run the service until SIGINT/SIGTERM, cancellation, or a fatal task error.
    ///
    /// One-shot work such as clientinfo must not tear down the collector.
    pub async fn start(self) -> Result<()> {
        let cancel = CancellationToken::new();
        // Graceful shutdown on Ctrl-C / SIGTERM (Unix).
        {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                #[cfg(unix)]
                {
                    use tokio::signal::unix::{signal, SignalKind};
                    let mut sigterm = signal(SignalKind::terminate()).ok();
                    let mut sigint = signal(SignalKind::interrupt()).ok();
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = async {
                            if let Some(s) = sigterm.as_mut() {
                                s.recv().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {}
                        _ = async {
                            if let Some(s) = sigint.as_mut() {
                                s.recv().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {}
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = tokio::signal::ctrl_c().await;
                }
                info!("shutdown signal received");
                cancel.cancel();
            });
        }
        self.start_with_cancel(cancel).await
    }

    /// Same as [`Self::start`] but with an injectable cancellation token (tests).
    pub async fn start_with_cancel(self, cancel: CancellationToken) -> Result<()> {
        let settings = Arc::new(self.settings);
        let api = Arc::new(Mutex::new(ApiClient::new((*settings).clone(), true).await?));
        let tracker = Arc::new(Mutex::new(PeerTracker::new(
            HashMap::new(),
            settings.peer_event_stable_seconds,
            settings.peer_signal_ttl_seconds,
        )));
        let groups: Arc<Mutex<HashMap<String, BlockSampleGroup>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let synced = Arc::new(RwLock::new(!settings.sync_check_enabled));
        let synced_notify = Arc::new(Notify::new());
        if !settings.sync_check_enabled {
            synced_notify.notify_waiters();
        }
        let pending_reports: Arc<Mutex<Vec<crate::peer_tracker::PeerReport>>> =
            Arc::new(Mutex::new(Vec::new()));
        let metrics: Option<SharedMetrics> = if settings.local_metrics_enabled {
            Some(Arc::new(tokio::sync::RwLock::new(
                local_metrics::LocalMetricsState::default(),
            )))
        } else {
            None
        };

        let features = settings.features.clone();
        info!(
            blocksample = features.block_sample,
            peerevents = features.peer_events,
            nodestats = features.node_stats,
            hoststats = features.host_stats,
            peer_traceroute = features.peer_traceroute,
            "collector features"
        );
        if !features.peer_events {
            info!("peerevents not enabled");
        }
        if features.peer_traceroute {
            warn!("features.peer_traceroute enabled but not implemented yet");
        }

        let startup_ctx = Arc::new(RwLock::new(
            check_node_logging_at_startup(settings.as_ref()).await,
        ));
        let listen = {
            let ctx = startup_ctx.read().await;
            let set = derive_listen(settings.as_ref(), ctx.as_ref());
            info!(
                listen_endpoints = ?set.endpoints,
                listen_source = set.source,
                "derived node listen endpoints"
            );
            if set.primary().is_none() {
                warn!(
                    fallback_port = settings.local_port,
                    "could not derive node listen port; samples fall back to config local_port"
                );
            }
            Arc::new(RwLock::new(set))
        };
        let node_version = Arc::new(RwLock::new(
            startup_ctx
                .read()
                .await
                .as_ref()
                .and_then(|c| c.version.clone())
                .unwrap_or_else(|| "unknown".into()),
        ));

        let mut set = tokio::task::JoinSet::new();

        {
            let api = api.clone();
            let settings = settings.clone();
            let synced = synced.clone();
            let synced_notify = synced_notify.clone();
            let metrics = metrics.clone();
            let cancel = cancel.clone();
            let node_version = node_version.clone();
            set.spawn(async move {
                send_clientinfo_task(
                    api,
                    settings,
                    synced,
                    synced_notify,
                    metrics,
                    node_version,
                    cancel,
                )
                .await
            });
        }

        if settings.sync_check_enabled {
            let settings = settings.clone();
            let synced = synced.clone();
            let synced_notify = synced_notify.clone();
            let cancel = cancel.clone();
            set.spawn(
                async move { monitor_sync_state(settings, synced, synced_notify, cancel).await },
            );
        }

        if features.block_sample || features.peer_events {
            let settings = settings.clone();
            let tracker = tracker.clone();
            let groups = groups.clone();
            let synced = synced.clone();
            let pending_reports = pending_reports.clone();
            let cancel = cancel.clone();
            let listen = listen.clone();
            set.spawn(async move {
                process_events(
                    settings,
                    tracker,
                    groups,
                    synced,
                    pending_reports,
                    listen,
                    cancel,
                )
                .await
            });
        }

        if features.block_sample {
            let settings = settings.clone();
            let groups = groups.clone();
            let api = api.clone();
            let metrics = metrics.clone();
            let pending_reports = pending_reports.clone();
            let cancel = cancel.clone();
            let stamp = SampleNodeStamp {
                listen: listen.clone(),
                node_version: node_version.clone(),
            };
            set.spawn(async move {
                send_block_samples(
                    settings,
                    groups,
                    api,
                    pending_reports,
                    metrics,
                    stamp,
                    cancel,
                )
                .await
            });
        }

        if features.peer_events {
            let tracker = tracker.clone();
            let api = api.clone();
            let pending_reports = pending_reports.clone();
            let metrics = metrics.clone();
            let groups = groups.clone();
            let cancel = cancel.clone();
            set.spawn(async move {
                flush_peer_reports(tracker, api, pending_reports, groups, metrics, cancel).await
            });
        }

        {
            let api = api.clone();
            let cancel = cancel.clone();
            set.spawn(async move { refresh_api_endpoints(api, cancel).await });
        }

        if features.node_stats || features.host_stats {
            let settings = settings.clone();
            let startup_ctx = startup_ctx.clone();
            let api = api.clone();
            let metrics = metrics.clone();
            let cancel = cancel.clone();
            let listen = listen.clone();
            set.spawn(async move {
                stats_loop(settings, startup_ctx, api, metrics, listen, cancel).await
            });
        }

        if settings.check_updates != CheckUpdates::Off {
            let settings = settings.clone();
            let cancel = cancel.clone();
            set.spawn(async move { update_check_loop(settings, cancel).await });
        }

        if let Some(state) = metrics.clone() {
            let host = settings.local_metrics_host.clone();
            let port = settings.local_metrics_port;
            let cancel = cancel.clone();
            info!(
                bind = %format!("{host}:{port}"),
                client_edge_poll_interval_secs = settings.client_edge_poll_interval_secs,
                "local_metrics enabled (Release 1: local upload/queue/peers; no edge reads yet)"
            );
            set.spawn(async move { local_metrics::serve(host, port, state, cancel).await });
        }

        // No periodic peer-tracker chatter when peerevents are off.

        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(Ok(())) => {
                    // A background task finished (usually after cancel). Keep
                    // draining until all stop; do not treat clientinfo success
                    // as fatal.
                    if cancel.is_cancelled() {
                        set.abort_all();
                        break;
                    }
                }
                Ok(Err(e)) => {
                    cancel.cancel();
                    set.abort_all();
                    return Err(e);
                }
                Err(e) if e.is_cancelled() => {}
                Err(e) => {
                    cancel.cancel();
                    set.abort_all();
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }
}

async fn send_clientinfo_task(
    api: Arc<Mutex<ApiClient>>,
    settings: Arc<AppSettings>,
    synced: Arc<RwLock<bool>>,
    synced_notify: Arc<Notify>,
    metrics: Option<SharedMetrics>,
    node_version_cache: Arc<RwLock<String>>,
    cancel: CancellationToken,
) -> Result<()> {
    if settings.sync_check_enabled {
        loop {
            if *synced.read().await {
                break;
            }
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = synced_notify.notified() => {}
            }
        }
    }

    if !crate::config::has_api_key(&settings) {
        warn!(
            "api_key is missing or empty; clientinfo will get HTTP 401 until you run \
             `blockperf register-ip` or `blockperf register-calidus` and restart"
        );
    }

    let mut delay = Duration::from_secs(10);
    let max_delay = Duration::from_secs(60);
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let node_version = {
            let v = resolve_node_version(&settings).await;
            if v == "unknown" && settings.sync_check_enabled {
                warn!("EKG node version failed; retrying");
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(delay) => {}
                }
                delay = (delay + Duration::from_secs(10)).min(max_delay);
                continue;
            }
            v
        };
        *node_version_cache.write().await = node_version.clone();

        let result = {
            let mut guard = api.lock().await;
            guard.submit_clientinfo(&node_version, CLIENT_VERSION).await
        };
        match result {
            Ok(()) => {
                local_metrics::record_upload(&metrics, UploadResult::Ok).await;
                info!(%node_version, "clientinfo submitted");
                // Stay alive until shutdown so JoinSet does not see a clean exit
                // as a reason to tear down collectors.
                cancel.cancelled().await;
                return Ok(());
            }
            Err(e) => {
                local_metrics::record_upload(&metrics, local_metrics::classify_submit_error(&e))
                    .await;
                warn!(error = %e, "clientinfo submit failed; retrying");
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(delay) => {}
                }
                delay = (delay + Duration::from_secs(10)).min(max_delay);
            }
        }
    }
}

async fn monitor_sync_state(
    settings: Arc<AppSettings>,
    synced: Arc<RwLock<bool>>,
    synced_notify: Arc<Notify>,
    cancel: CancellationToken,
) -> Result<()> {
    let ekg = EkgClient::new(&settings.ekg_url)?;
    let mut tick = interval(Duration::from_secs(settings.sync_check_interval.max(1)));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        match ekg.is_synced(settings.sync_check_threshold).await {
            Ok(true) => {
                let mut g = synced.write().await;
                if !*g {
                    info!("node sync gate open");
                    *g = true;
                    synced_notify.notify_waiters();
                }
            }
            Ok(false) => {
                let mut g = synced.write().await;
                if *g {
                    warn!("node sync gate closed");
                    *g = false;
                }
            }
            Err(e) => warn!(error = %e, "sync check failed"),
        }
    }
}

async fn process_events(
    settings: Arc<AppSettings>,
    tracker: Arc<Mutex<PeerTracker>>,
    groups: Arc<Mutex<HashMap<String, BlockSampleGroup>>>,
    synced: Arc<RwLock<bool>>,
    pending_reports: Arc<Mutex<Vec<crate::peer_tracker::PeerReport>>>,
    listen: Arc<RwLock<ListenSet>>,
    cancel: CancellationToken,
) -> Result<()> {
    let (bridge_addr, bridge_port) = {
        let set = listen.read().await;
        match set.primary() {
            Some(ep) => (ep.addr.clone(), ep.port as i32),
            None => (settings.local_addr.clone(), settings.local_port as i32),
        }
    };
    let mut amaru_bridge = AmaruPeerBridge::new(bridge_addr, bridge_port);
    // Reconnect when journal/file stream ends (e.g. journalctl exit), until cancel.
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let mut reader: Box<dyn NodeLogReader> = make_log_reader(
            settings.tracer_log_file.as_deref(),
            &settings.node_unit_name,
            &settings.logfile_host_filter,
        );
        match reader.connect().await {
            Ok(()) => info!("log reader connected"),
            Err(e) => {
                warn!(error = %e, "log reader connect failed; retrying");
                tokio::select! {
                    _ = cancel.cancelled() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                continue;
            }
        }
        let mut stream = reader.read_messages();
        let stream_ended;
        loop {
            let item = tokio::select! {
                _ = cancel.cancelled() => {
                    drop(stream);
                    let _ = reader.close().await;
                    return Ok(());
                }
                item = stream.next() => item,
            };
            let Some(item) = item else {
                stream_ended = true;
                break;
            };
            let raw = match item {
                Ok(v) => v,
                Err(e) => {
                    warn!(error = %e, "log read error; reconnecting");
                    stream_ended = true;
                    break;
                }
            };
            if !*synced.read().await {
                continue;
            }

            let kind = settings.node_kind.as_str();
            let amaru = is_amaru_message(&raw);
            if kind == "haskell" && amaru {
                continue;
            }
            if kind == "amaru" && !amaru {
                continue;
            }

            if kind == "amaru" || (kind == "auto" && amaru) {
                let mut batch = Vec::new();
                if settings.features.block_sample {
                    match amaru_bridge.parse_block_events(&raw) {
                        Ok(Some(events)) => batch = events,
                        Ok(None) => {}
                        Err(e) => {
                            warn!(error = %e, "invalid amaru block event");
                        }
                    }
                }
                if settings.features.peer_events {
                    let peer_reports = {
                        let mut t = tracker.lock().await;
                        amaru_bridge.apply_message(&mut t, &raw)
                    };
                    pending_reports.lock().await.extend(peer_reports);
                }
                for parsed in batch {
                    match parsed {
                        ParsedEvent::DownloadedHeader(ref e) => {
                            if !settings.features.block_sample {
                                continue;
                            }
                            let hash = e.block_hash.clone();
                            let mut groups = groups.lock().await;
                            let group = groups.entry(hash.clone()).or_insert_with(|| {
                                BlockSampleGroup::new(hash, (*settings).clone())
                            });
                            let _ = group.add_parsed(ParsedEvent::DownloadedHeader(e.clone()));
                            if settings.features.peer_events {
                                let mut t = tracker.lock().await;
                                let _ = t.touch_signal_addr(&e.endpoints.remote_addr, e.at);
                            }
                        }
                        ParsedEvent::SendFetchRequest(ref e) => {
                            if !settings.features.block_sample {
                                continue;
                            }
                            let hash = e.block_hash.clone();
                            let mut groups = groups.lock().await;
                            let group = groups.entry(hash.clone()).or_insert_with(|| {
                                BlockSampleGroup::new(hash, (*settings).clone())
                            });
                            let _ = group.add_parsed(ParsedEvent::SendFetchRequest(e.clone()));
                        }
                        ParsedEvent::CompletedBlockFetch(ref e) => {
                            if !settings.features.block_sample {
                                continue;
                            }
                            let hash = e.block_hash.clone();
                            let mut groups = groups.lock().await;
                            if let Some(group) = groups.get_mut(&hash) {
                                let _ =
                                    group.add_parsed(ParsedEvent::CompletedBlockFetch(e.clone()));
                            }
                            if settings.features.peer_events {
                                let mut t = tracker.lock().await;
                                let _ = t.touch_signal_addr(&e.endpoints.remote_addr, e.at);
                            }
                        }
                        ParsedEvent::ChainAdopt(ref e) => {
                            if !settings.features.block_sample {
                                continue;
                            }
                            let hash = e.block_hash.clone();
                            let mut groups = groups.lock().await;
                            if let Some(group) = groups.get_mut(&hash) {
                                let _ = group.add_parsed(ParsedEvent::ChainAdopt(e.clone()));
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }

            let batch: Vec<ParsedEvent> = match parse_event(&raw) {
                Ok(p) => vec![p],
                Err(EventError::UnknownNamespace(_)) => continue,
                Err(e) => {
                    warn!(error = %e, "invalid event");
                    continue;
                }
            };

            for parsed in batch {
                match parsed {
                    ParsedEvent::DownloadedHeader(ref e) => {
                        if !settings.features.block_sample {
                            continue;
                        }
                        let hash = e.block_hash.clone();
                        let mut groups = groups.lock().await;
                        let group = groups
                            .entry(hash.clone())
                            .or_insert_with(|| BlockSampleGroup::new(hash, (*settings).clone()));
                        let _ = group.add_parsed(ParsedEvent::DownloadedHeader(e.clone()));
                        if settings.features.peer_events {
                            let mut t = tracker.lock().await;
                            let _ = t.touch_signal_addr(&e.endpoints.remote_addr, e.at);
                        }
                    }
                    ParsedEvent::SendFetchRequest(ref e) => {
                        if !settings.features.block_sample {
                            continue;
                        }
                        let hash = e.block_hash.clone();
                        let mut groups = groups.lock().await;
                        let group = groups
                            .entry(hash.clone())
                            .or_insert_with(|| BlockSampleGroup::new(hash, (*settings).clone()));
                        let _ = group.add_parsed(ParsedEvent::SendFetchRequest(e.clone()));
                    }
                    ParsedEvent::CompletedBlockFetch(ref e) => {
                        if !settings.features.block_sample {
                            continue;
                        }
                        let hash = e.block_hash.clone();
                        let mut groups = groups.lock().await;
                        if let Some(group) = groups.get_mut(&hash) {
                            let _ = group.add_parsed(ParsedEvent::CompletedBlockFetch(e.clone()));
                        }
                        if settings.features.peer_events {
                            let mut t = tracker.lock().await;
                            let _ = t.touch_signal_addr(&e.endpoints.remote_addr, e.at);
                        }
                    }
                    ParsedEvent::ChainAdopt(ref e) => {
                        if !settings.features.block_sample {
                            continue;
                        }
                        let hash = e.block_hash.clone();
                        let mut groups = groups.lock().await;
                        if let Some(group) = groups.get_mut(&hash) {
                            let _ = group.add_parsed(ParsedEvent::ChainAdopt(e.clone()));
                        }
                    }
                    ParsedEvent::HandshakeSuccess(ref h) => {
                        if !settings.features.peer_events {
                            continue;
                        }
                        let reports = {
                            let mut t = tracker.lock().await;
                            t.open_handshake(
                                &h.endpoints.local_addr,
                                h.endpoints.local_port,
                                &h.endpoints.remote_addr,
                                h.endpoints.remote_port,
                                h.n2n_version,
                                h.diffusion_mode.clone(),
                                h.peer_sharing.clone(),
                                h.peras_support.clone(),
                                h.at,
                                &h.ns,
                            )
                        };
                        pending_reports.lock().await.extend(reports);
                    }
                    ParsedEvent::Peer(ref p) => {
                        if !settings.features.peer_events {
                            continue;
                        }
                        let reports = {
                            let mut t = tracker.lock().await;
                            t.apply_event(p)
                        };
                        pending_reports.lock().await.extend(reports);
                    }
                    ParsedEvent::NetworkLifecycle(ref n) => {
                        if !settings.features.peer_events {
                            continue;
                        }
                        let reports = {
                            let mut t = tracker.lock().await;
                            if n.start {
                                t.on_network_start(n.at, &n.ns)
                            } else {
                                t.on_network_stop(n.at, &n.ns)
                            }
                        };
                        pending_reports.lock().await.extend(reports);
                    }
                    ParsedEvent::Ignored => {}
                }
            }
        } // end inner read loop

        drop(stream);
        let _ = reader.close().await;
        if !stream_ended || cancel.is_cancelled() {
            return Ok(());
        }
        warn!("log stream ended; reconnecting in 2s");
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
    } // end reconnect loop
}

/// Live node identity stamped onto outbound block samples.
struct SampleNodeStamp {
    listen: Arc<RwLock<ListenSet>>,
    node_version: Arc<RwLock<String>>,
}

async fn send_block_samples(
    settings: Arc<AppSettings>,
    groups: Arc<Mutex<HashMap<String, BlockSampleGroup>>>,
    api: Arc<Mutex<ApiClient>>,
    pending_reports: Arc<Mutex<Vec<crate::peer_tracker::PeerReport>>>,
    metrics: Option<SharedMetrics>,
    stamp: SampleNodeStamp,
    cancel: CancellationToken,
) -> Result<()> {
    let mut tick = interval(Duration::from_secs(
        settings.block_sample_check_interval.max(1),
    ));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        let mut ready = Vec::new();
        {
            let mut groups = groups.lock().await;
            let keys: Vec<_> = groups.keys().cloned().collect();
            for key in keys {
                let Some(group) = groups.get(&key) else {
                    continue;
                };
                if group.age_seconds() < settings.min_age {
                    continue;
                }
                if group.is_complete() && group.is_ok() {
                    if let Some(sample) = group.get_sample() {
                        ready.push((key, sample));
                    }
                } else if group.age_seconds() > 600 {
                    groups.remove(&key);
                }
            }
            for (key, _) in &ready {
                groups.remove(key);
            }
        }
        {
            let peerevent_q = pending_reports.lock().await.len();
            let blocksample_q = groups.lock().await.len();
            local_metrics::set_queues(&metrics, peerevent_q, blocksample_q).await;
        }
        for (_, mut sample) in ready {
            {
                let set = stamp.listen.read().await;
                if let Some(ep) = set.primary() {
                    sample.local_addr = ep.addr.clone();
                    sample.local_port = ep.port as i32;
                }
            }
            sample.client_version = Some(CLIENT_VERSION.to_string());
            let kind = settings.node_kind.trim();
            if !kind.is_empty() && kind != "auto" {
                sample.node_vendor = Some(kind.to_string());
            }
            let ver = stamp.node_version.read().await.clone();
            if !ver.is_empty() && ver != "unknown" {
                sample.node_version = Some(ver);
            }
            let mut api = api.lock().await;
            match api.submit_blocksample(&sample).await {
                Ok(()) => {
                    local_metrics::record_upload(&metrics, UploadResult::Ok).await;
                    let hash5: String = sample.block_hash.chars().take(5).collect();
                    let d1 = sample.header_delta;
                    let d2 = sample.block_request_delta;
                    let d3 = sample.block_response_delta;
                    let d4 = sample.block_adopt_delta;
                    let total = d1 + d2 + d3 + d4;
                    info!(
                        "blocksample submitted {hash5} #{n} slot {slot}: 0 > {d1} > {d2} > {d3} > {d4} ms ({total} total)",
                        n = sample.block_number,
                        slot = sample.slot,
                    );
                }
                Err(e) => {
                    local_metrics::record_upload(
                        &metrics,
                        local_metrics::classify_submit_error(&e),
                    )
                    .await;
                    warn!(error = %e, "submit blocksample failed");
                }
            }
        }
    }
}

async fn flush_peer_reports(
    tracker: Arc<Mutex<PeerTracker>>,
    api: Arc<Mutex<ApiClient>>,
    pending_reports: Arc<Mutex<Vec<crate::peer_tracker::PeerReport>>>,
    groups: Arc<Mutex<HashMap<String, BlockSampleGroup>>>,
    metrics: Option<SharedMetrics>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut tick = interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        let mut batch = {
            let mut pending = pending_reports.lock().await;
            std::mem::take(&mut *pending)
        };
        {
            let mut t = tracker.lock().await;
            let now = chrono::Utc::now();
            batch.extend(t.expire_stale(now));
            let peers = t.local_peer_views(true);
            let open = t.open_count();
            let useful = t.useful_count();
            let gen = t.node_generation;
            local_metrics::set_peer_snapshot(&metrics, peers, open, useful, gen).await;
        }
        {
            let peerevent_q = pending_reports.lock().await.len() + batch.len();
            let blocksample_q = groups.lock().await.len();
            local_metrics::set_queues(&metrics, peerevent_q, blocksample_q).await;
        }
        let mut api = api.lock().await;
        for report in batch {
            match api.submit_peer_report(&report).await {
                Ok(true) => {
                    local_metrics::record_upload(&metrics, UploadResult::Ok).await;
                }
                Ok(false) => {}
                Err(e) => {
                    local_metrics::record_upload(
                        &metrics,
                        local_metrics::classify_submit_error(&e),
                    )
                    .await;
                    warn!(error = %e, "submit peerevent failed");
                }
            }
        }
    }
}

async fn refresh_api_endpoints(
    api: Arc<Mutex<ApiClient>>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut tick = interval(Duration::from_secs(3600));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        let mut api = api.lock().await;
        if let Err(e) = api.refresh_endpoints().await {
            warn!(error = %e, "endpoint refresh failed");
        }
    }
}

/// Periodic GitHub Releases check; logs a loud banner when a newer stable exists.
/// When `check_updates=auto`, attempts `blockperf update --yes` and falls back to notify.
async fn update_check_loop(settings: Arc<AppSettings>, cancel: CancellationToken) -> Result<()> {
    let mut tick = interval(Duration::from_secs(DEFAULT_CHECK_INTERVAL_SECS));
    // First tick fires immediately; that is intentional so operators see a
    // notice soon after service start.
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        match check_default_repo().await {
            Ok(notice) => {
                log_service_update_banner(&notice);
                if settings.check_updates == CheckUpdates::Auto
                    && notice.newer_stable_than_current().is_some()
                {
                    let install_dir = std::env::var("OPENBLOCKPERF_INSTALL_DIR")
                        .map(PathBuf::from)
                        .unwrap_or_else(|_| PathBuf::from(DEFAULT_INSTALL_DIR));
                    warn!(
                        install_dir = %install_dir.display(),
                        "check_updates=auto: attempting blockperf update --yes"
                    );
                    match run_update(UpdateOptions {
                        install_dir,
                        check_only: false,
                        yes: true,
                        version: None,
                        local_artifact_dir: None,
                        allow_replace_local: false,
                        allow_beta: false,
                        github_repo: "cardano-foundation/openblockperf".into(),
                        skip_version_smoke: false,
                    })
                    .await
                    {
                        Ok(()) => {
                            info!("check_updates=auto: update finished; restart service to run new binary");
                        }
                        Err(e) => {
                            warn!(error = %e, "check_updates=auto: update failed; staying on notify banner");
                        }
                    }
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "update check skipped");
            }
        }
    }
}

/// Periodic nodestats / hoststats: collect, INFO log, then POST to edge.
async fn stats_loop(
    settings: Arc<AppSettings>,
    startup_ctx: Arc<RwLock<Option<StartupContext>>>,
    api: Arc<Mutex<ApiClient>>,
    metrics: Option<SharedMetrics>,
    listen: Arc<RwLock<ListenSet>>,
    cancel: CancellationToken,
) -> Result<()> {
    let secs = settings.stats_interval_secs.max(1);
    let mut tick = interval(Duration::from_secs(secs));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = tick.tick() => {}
        }
        let ctx = startup_ctx.read().await.clone();
        let refreshed = derive_listen(settings.as_ref(), ctx.as_ref());
        if !refreshed.endpoints.is_empty() {
            *listen.write().await = refreshed;
        }
        let (node, host) = sysstats::collect_and_log(&settings, ctx.as_ref()).await;
        if let Some(snap) = node {
            let body = sysstats::NodeStatsSubmitBody::from(&snap);
            let result = {
                let mut guard = api.lock().await;
                guard.submit_nodestats(&body).await
            };
            match result {
                Ok(()) => {
                    local_metrics::record_upload(&metrics, UploadResult::Ok).await;
                    info!("nodestats submitted");
                }
                Err(e) => {
                    local_metrics::record_upload(
                        &metrics,
                        local_metrics::classify_submit_error(&e),
                    )
                    .await;
                    warn!(error = %e, "nodestats submit failed");
                }
            }
        }
        if let Some(snap) = host {
            let body = sysstats::HostStatsSubmitBody::from(&snap);
            let result = {
                let mut guard = api.lock().await;
                guard.submit_hoststats(&body).await
            };
            match result {
                Ok(()) => {
                    local_metrics::record_upload(&metrics, UploadResult::Ok).await;
                    info!("hoststats submitted");
                }
                Err(e) => {
                    local_metrics::record_upload(
                        &metrics,
                        local_metrics::classify_submit_error(&e),
                    )
                    .await;
                    warn!(error = %e, "hoststats submit failed");
                }
            }
        }
    }
}

/// Re-run shared logging readiness at collector start; warn when required
/// node logging is missing; return startup identity when parseable.
async fn check_node_logging_at_startup(settings: &AppSettings) -> Option<StartupContext> {
    let mut findings: Vec<Finding> = Vec::new();
    let opts = DoctorOptions {
        window_secs: 900,
        max_lines: 2_000,
        follow_secs: None,
        force_file: None,
        interactive: false,
    };
    match collect_source_lines(settings, &opts, opts.max_lines, &mut findings).await {
        Ok((_label, access, detail, lines)) => {
            if access == EvidenceKind::ConfigError {
                warn!(
                    detail = %detail,
                    "node logging source inaccessible at startup; openblockperf may miss block/peer data"
                );
                for f in findings {
                    warn!(topic = %f.topic, detail = %f.detail, next = ?f.next_action, "node logging");
                }
                return None;
            }
            if lines.is_empty() {
                warn!(
                    "no JSON node logs in startup window; confirm AMARU_LOG_JSON / TraceOptions and source config"
                );
                return None;
            }
            let readiness = assess_lines(settings, &lines);
            for line in readiness.warn_lines() {
                warn!(%line, "node logging readiness");
            }
            if readiness.has_config_error {
                for s in readiness.suggestions(settings) {
                    warn!(suggestion = %s, "node logging fix");
                }
            } else if let Some(v) = &readiness.startup.version {
                info!(
                    version = %v,
                    network = ?readiness.startup.network,
                    listen = ?readiness.startup.listen_addrs,
                    "node startup context captured"
                );
            }
            Some(readiness.startup)
        }
        Err(e) => {
            warn!(error = %e, "failed to collect node logs for startup logging check");
            None
        }
    }
}
