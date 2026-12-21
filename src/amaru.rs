//! Amaru JSON log → ParsedEvent (blocksample) + AmaruPeerBridge peer sessions.
//!
//! Match key is `fields.message`. Blocksample steps require
//! `amaru::blockperf=debug` in `AMARU_TRACE` (plus `AMARU_LOG_JSON=true`).
//! Amaru currently emits these on target `amaru::blockperf`.
//!
//! Peer sessions parse current 10.11 traces: handshake open, `local_use`
//! temperature analogue, close, and restart. `local_use` is not Haskell
//! cold/warm/hot; see `docs/amaru-log-parsing.md`.

use crate::events::{
    ChainAdoptEvent, CompletedBlockFetchEvent, DownloadedHeaderEvent, Endpoints, EventError,
    ParsedEvent, SendFetchRequestEvent,
};
use crate::peer::{CloseReason, PeerState};
use crate::peer_tracker::{PeerReport, PeerTracker};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashSet;
use std::net::IpAddr;
use std::str::FromStr;

fn is_set_local_use_msg(ns: &str) -> bool {
    matches!(ns, "manager.peer.set_local_use" | "set_local_use")
}

fn is_child_died_msg(ns: &str) -> bool {
    matches!(ns, "connection.child_died" | "child_died")
}

fn map_diffusion_mode(initiator_only: Option<&Value>) -> Option<String> {
    let v = initiator_only?;
    if let Some(b) = v.as_bool() {
        return Some(crate::peer::normalize_diffusion_mode(if b {
            "true"
        } else {
            "false"
        }));
    }
    let s = v.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(crate::peer::normalize_diffusion_mode(s))
    }
}

fn map_peer_sharing(value: Option<&Value>) -> Option<String> {
    let v = value?;
    if let Some(b) = v.as_bool() {
        return Some(crate::peer::normalize_peer_sharing(if b {
            "true"
        } else {
            "false"
        }));
    }
    let s = v.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(crate::peer::normalize_peer_sharing(s))
    }
}

fn normalize_local_use(value: Option<&str>) -> Option<String> {
    value.map(|s| s.trim().to_ascii_lowercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmaruActionKind {
    Ignore,
    NodeStart,
    NodeStop,
    Listen,
    DialHint,
    Open,
    Temperature,
    Close,
}

#[derive(Debug, Clone)]
pub struct AmaruPeerAction {
    pub kind: AmaruActionKind,
    pub at: DateTime<Utc>,
    pub ns: String,
    pub remote_addr: Option<String>,
    pub remote_port: Option<i32>,
    pub conn_id: Option<i64>,
    pub local_use: Option<String>,
    pub role: Option<String>,
    pub child: Option<String>,
    pub listen_addr: Option<String>,
    pub listen_port: Option<i32>,
    pub we_dialed_hint: bool,
    pub demoted: bool,
    pub n2n_version: Option<i32>,
    pub diffusion_mode: Option<String>,
    pub peer_sharing: Option<String>,
    pub close_outcome: Option<String>,
}

pub struct AmaruPeerBridge {
    pub default_local_addr: String,
    pub default_local_port: i32,
    pub listen_addr: Option<String>,
    pub listen_port: Option<i32>,
    pub fork_hashes: HashSet<String>,
    dialed: HashSet<String>,
    demoted: HashSet<String>,
    closed_keys: HashSet<String>,
}

impl AmaruPeerBridge {
    pub fn new(default_local_addr: String, default_local_port: i32) -> Self {
        Self {
            default_local_addr,
            default_local_port,
            listen_addr: None,
            listen_port: None,
            fork_hashes: HashSet::new(),
            dialed: HashSet::new(),
            demoted: HashSet::new(),
            closed_keys: HashSet::new(),
        }
    }

    fn local_endpoints(&self) -> (String, i32) {
        let addr = self
            .listen_addr
            .as_deref()
            .unwrap_or(self.default_local_addr.as_str());
        let port = self.listen_port.unwrap_or(self.default_local_port);
        (addr.to_string(), port)
    }

    fn peer_key(remote_addr: &str, remote_port: i32) -> String {
        format!("{remote_addr}:{remote_port}")
    }

    pub fn parse_block_events(
        &mut self,
        raw: &Value,
    ) -> Result<Option<Vec<ParsedEvent>>, EventError> {
        let (local_addr, local_port) = self.local_endpoints();
        parse_amaru_block_events(raw, &local_addr, local_port, &mut self.fork_hashes)
    }

    pub fn apply_message(&mut self, tracker: &mut PeerTracker, raw: &Value) -> Vec<PeerReport> {
        match parse_amaru_peer_action(raw) {
            Ok(Some(action)) if action.kind != AmaruActionKind::Ignore => {
                self.apply_action(tracker, action)
            }
            Ok(_) => vec![],
            Err(_) => vec![],
        }
    }

    pub fn apply_action(
        &mut self,
        tracker: &mut PeerTracker,
        action: AmaruPeerAction,
    ) -> Vec<PeerReport> {
        match action.kind {
            AmaruActionKind::NodeStop => tracker.on_network_stop(action.at, &action.ns),
            AmaruActionKind::Listen => {
                if let (Some(addr), Some(port)) = (action.listen_addr.clone(), action.listen_port) {
                    self.listen_addr = Some(addr);
                    self.listen_port = Some(port);
                }
                tracker.on_network_start(action.at, &action.ns)
            }
            AmaruActionKind::NodeStart => {
                if let (Some(addr), Some(port)) = (action.listen_addr.clone(), action.listen_port) {
                    self.listen_addr = Some(addr);
                    self.listen_port = Some(port);
                }
                tracker.on_network_start(action.at, &action.ns)
            }
            AmaruActionKind::DialHint => self.dial_hint(action),
            AmaruActionKind::Open => self.open_peer(tracker, action),
            AmaruActionKind::Temperature => self.temperature(tracker, action),
            AmaruActionKind::Close => self.close_peer(tracker, action),
            AmaruActionKind::Ignore => vec![],
        }
    }

    fn dial_hint(&mut self, action: AmaruPeerAction) -> Vec<PeerReport> {
        let (Some(remote_addr), Some(remote_port)) = (action.remote_addr, action.remote_port)
        else {
            return vec![];
        };
        self.dialed
            .insert(Self::peer_key(&remote_addr, remote_port));
        vec![]
    }

    fn open_peer(&mut self, tracker: &mut PeerTracker, action: AmaruPeerAction) -> Vec<PeerReport> {
        let (Some(remote_addr), Some(remote_port)) = (action.remote_addr, action.remote_port)
        else {
            return vec![];
        };
        let (local_addr, local_port) = self.local_endpoints();
        let key = Self::peer_key(&remote_addr, remote_port);
        let we_dialed = self.dialed.contains(&key) || action.we_dialed_hint;
        self.closed_keys.remove(&key);

        let mut reports = tracker.open_handshake(
            &local_addr,
            local_port,
            &remote_addr,
            remote_port,
            action.n2n_version,
            action.diffusion_mode,
            action.peer_sharing,
            None,
            action.at,
            &action.ns,
        );
        tracker.set_we_dialed_value_if_open(
            &local_addr,
            local_port,
            &remote_addr,
            remote_port,
            we_dialed,
        );
        for report in &mut reports {
            report.we_dialed = Some(we_dialed);
        }
        reports
    }

    fn temperature(
        &mut self,
        tracker: &mut PeerTracker,
        action: AmaruPeerAction,
    ) -> Vec<PeerReport> {
        if is_set_local_use_msg(&action.ns) {
            return vec![];
        }
        let (Some(remote_addr), Some(remote_port)) = (action.remote_addr, action.remote_port)
        else {
            return vec![];
        };
        let (local_addr, local_port) = self.local_endpoints();
        let key = Self::peer_key(&remote_addr, remote_port);
        let we_dialed = if self.dialed.contains(&key) {
            Some(true)
        } else {
            None
        };

        if action.demoted || action.local_use.as_deref() == Some("maintenance") {
            self.demoted.insert(key);
            return tracker.set_outbound_temperature(
                &local_addr,
                local_port,
                &remote_addr,
                remote_port,
                PeerState::Warm,
                action.at,
                &action.ns,
                we_dialed,
            );
        }

        if action.local_use.as_deref() == Some("diffusion") {
            return tracker.set_outbound_temperature(
                &local_addr,
                local_port,
                &remote_addr,
                remote_port,
                PeerState::Hot,
                action.at,
                &action.ns,
                we_dialed,
            );
        }

        if action.local_use.as_deref() == Some("none") {
            if let Some(session) =
                tracker.find_open(&local_addr, local_port, &remote_addr, remote_port)
            {
                if session.outbound_temperature == PeerState::Hot {
                    return tracker.set_outbound_temperature(
                        &local_addr,
                        local_port,
                        &remote_addr,
                        remote_port,
                        PeerState::Warm,
                        action.at,
                        &action.ns,
                        we_dialed,
                    );
                }
                let _ = tracker.touch_signal_addr(&remote_addr, action.at);
            }
        }
        vec![]
    }

    fn close_peer(
        &mut self,
        tracker: &mut PeerTracker,
        action: AmaruPeerAction,
    ) -> Vec<PeerReport> {
        let (Some(remote_addr), Some(remote_port)) = (action.remote_addr, action.remote_port)
        else {
            return vec![];
        };
        let (local_addr, local_port) = self.local_endpoints();
        let key = Self::peer_key(&remote_addr, remote_port);

        if is_child_died_msg(&action.ns)
            && action.child.as_deref() == Some("Handshake")
            && tracker
                .find_open(&local_addr, local_port, &remote_addr, remote_port)
                .is_none()
        {
            return vec![];
        }

        if action
            .close_outcome
            .as_deref()
            .is_some_and(|o| o.starts_with("kept_for_"))
        {
            return vec![];
        }

        if self.closed_keys.contains(&key) {
            return vec![];
        }

        if tracker
            .find_open(&local_addr, local_port, &remote_addr, remote_port)
            .is_none()
        {
            return vec![];
        }

        let mut we_dialed = None;
        if action.we_dialed_hint || self.dialed.contains(&key) {
            we_dialed = Some(true);
        } else if action
            .role
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("responder"))
        {
            we_dialed = Some(false);
        }

        let reason = if self.demoted.contains(&key) {
            CloseReason::DemotedCold
        } else {
            CloseReason::IgMuxError
        };

        let reports = tracker.close_connection(
            &local_addr,
            local_port,
            &remote_addr,
            remote_port,
            action.at,
            &action.ns,
            reason,
            we_dialed,
        );
        if !reports.is_empty() {
            self.closed_keys.insert(key.clone());
            self.demoted.remove(&key);
            self.dialed.remove(&key);
        }
        reports
    }
}

pub fn is_amaru_message(raw: &Value) -> bool {
    if raw.get("ns").is_some() {
        return false;
    }
    raw.get("fields")
        .and_then(|f| f.get("message"))
        .and_then(|m| m.as_str())
        .is_some()
}

pub fn parse_peer_hostport(peer: &str) -> Result<(String, i32), EventError> {
    let peer = peer.trim();
    if peer.starts_with('[') {
        let end = peer
            .rfind(']')
            .ok_or_else(|| EventError::InvalidData(format!("bad ipv6 peer {peer}")))?;
        if end + 1 >= peer.len() || peer.as_bytes().get(end + 1) != Some(&b':') {
            return Err(EventError::InvalidData(format!("bad ipv6 peer {peer}")));
        }
        let addr = &peer[1..end];
        let port: i32 = peer[end + 2..]
            .parse()
            .map_err(|_| EventError::InvalidData(format!("bad port in {peer}")))?;
        IpAddr::from_str(addr).map_err(|_| EventError::InvalidData(format!("bad addr {addr}")))?;
        Ok((addr.to_string(), port))
    } else {
        let (addr, port_s) = peer
            .rsplit_once(':')
            .ok_or_else(|| EventError::InvalidData(format!("bad peer {peer}")))?;
        let port: i32 = port_s
            .parse()
            .map_err(|_| EventError::InvalidData(format!("bad port in {peer}")))?;
        IpAddr::from_str(addr).map_err(|_| EventError::InvalidData(format!("bad addr {addr}")))?;
        Ok((addr.to_string(), port))
    }
}

fn parse_timestamp(raw: &Value, msg: &str) -> Result<DateTime<Utc>, EventError> {
    let s = raw
        .get("timestamp")
        .and_then(|v| v.as_str())
        .ok_or_else(|| EventError::InvalidData(format!("Amaru line missing timestamp: {msg}")))?;
    let normalized = normalize_iso8601(s);
    DateTime::parse_from_rfc3339(&normalized)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| EventError::InvalidData(format!("bad timestamp: {e}")))
}

fn normalize_iso8601(s: &str) -> String {
    if let Some(dot) = s.find('.') {
        let (head, rest) = s.split_at(dot + 1);
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let tz = &rest[digits.len()..];
        let micros = if digits.len() >= 6 {
            digits[..6].to_string()
        } else {
            format!("{digits:0<6}")
        };
        format!("{head}{micros}{tz}")
    } else {
        s.to_string()
    }
}

fn json_i64(fields: &Value, key: &str) -> Option<i64> {
    fields.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_u64().map(|n| n as i64))
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

fn endpoints(local_addr: &str, local_port: i32, remote_addr: &str, remote_port: i32) -> Endpoints {
    Endpoints {
        local_addr: local_addr.to_string(),
        local_port,
        remote_addr: remote_addr.to_string(),
        remote_port,
    }
}

fn optional_peer_fields(fields: &Value) -> (Option<String>, Option<i32>) {
    let Some(peer) = fields
        .get("peer")
        .and_then(|v| v.as_str())
        .filter(|p| !p.is_empty())
    else {
        return (None, None);
    };
    match parse_peer_hostport(peer) {
        Ok((addr, port)) => (Some(addr), Some(port)),
        Err(_) => (None, None),
    }
}

/// Parse one Amaru blockperf / tip.adopt line.
pub fn parse_amaru_block_events(
    raw: &Value,
    local_addr: &str,
    local_port: i32,
    fork_hashes: &mut HashSet<String>,
) -> Result<Option<Vec<ParsedEvent>>, EventError> {
    if !is_amaru_message(raw) {
        return Err(EventError::UnknownNamespace("not-amaru".into()));
    }
    let fields = raw
        .get("fields")
        .ok_or_else(|| EventError::InvalidData("missing fields".into()))?;
    let msg = fields
        .get("message")
        .and_then(|v| v.as_str())
        .ok_or_else(|| EventError::InvalidData("missing message".into()))?;

    const BLOCK: &[&str] = &[
        "header.announced",
        "block.requested",
        "block.received",
        "block.adopted",
        "tip.adopt",
    ];
    if !BLOCK.contains(&msg) {
        return Ok(None);
    }

    let at = parse_timestamp(raw, msg)?;
    let host = raw
        .get("host")
        .and_then(|v| v.as_str())
        .unwrap_or("amaru")
        .to_string();

    match msg {
        "header.announced" => {
            let peer = fields
                .get("peer")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("header.announced missing peer".into()))?;
            let (remote_addr, remote_port) = parse_peer_hostport(peer)?;
            let header_hash = fields
                .get("header_hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("missing header_hash".into()))?
                .to_string();
            let slot = json_i64(fields, "slot")
                .ok_or_else(|| EventError::InvalidData("missing slot".into()))?;
            let block_number = json_i64(fields, "block_height")
                .ok_or_else(|| EventError::InvalidData("missing block_height".into()))?;
            Ok(Some(vec![ParsedEvent::DownloadedHeader(
                DownloadedHeaderEvent {
                    at,
                    ns: format!("amaru::openblockperf.{msg}"),
                    host,
                    block_hash: header_hash,
                    block_number,
                    slot,
                    endpoints: endpoints(local_addr, local_port, &remote_addr, remote_port),
                },
            )]))
        }
        "block.requested" => {
            let header_hash = fields
                .get("header_hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("missing header_hash".into()))?
                .to_string();
            let peers_raw = fields
                .get("peers")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if peers_raw.is_empty() {
                return Ok(Some(vec![]));
            }
            let mut out = Vec::new();
            for part in peers_raw.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                let (remote_addr, remote_port) = parse_peer_hostport(part)?;
                out.push(ParsedEvent::SendFetchRequest(SendFetchRequestEvent {
                    at,
                    ns: format!("amaru::openblockperf.{msg}"),
                    host: host.clone(),
                    block_hash: header_hash.clone(),
                    endpoints: endpoints(local_addr, local_port, &remote_addr, remote_port),
                }));
            }
            Ok(Some(out))
        }
        "block.received" => {
            let peer = fields
                .get("peer")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("block.received missing peer".into()))?;
            let (remote_addr, remote_port) = parse_peer_hostport(peer)?;
            let header_hash = fields
                .get("header_hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("missing header_hash".into()))?
                .to_string();
            let size = json_i64(fields, "size")
                .ok_or_else(|| EventError::InvalidData("missing size".into()))?;
            let delay_ms = json_i64(fields, "fetch_latency_ms").unwrap_or(0);
            Ok(Some(vec![ParsedEvent::CompletedBlockFetch(
                CompletedBlockFetchEvent {
                    at,
                    ns: format!("amaru::openblockperf.{msg}"),
                    host,
                    block_hash: header_hash,
                    block_size: size,
                    delay: delay_ms as f64 / 1000.0,
                    endpoints: endpoints(local_addr, local_port, &remote_addr, remote_port),
                },
            )]))
        }
        "block.adopted" => {
            let header_hash = fields
                .get("header_hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("missing header_hash".into()))?
                .to_string();
            let switched = fork_hashes.contains(&header_hash);
            Ok(Some(vec![ParsedEvent::ChainAdopt(ChainAdoptEvent {
                at,
                ns: format!("amaru::openblockperf.{msg}"),
                host,
                block_hash: header_hash,
                switched_fork: switched,
            })]))
        }
        "tip.adopt" => {
            if let Some(hash) = fields.get("header_hash").and_then(|v| v.as_str()) {
                let kind = fields
                    .get("adopt_kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if kind == "fork_switch" {
                    fork_hashes.insert(hash.to_string());
                }
            }
            Ok(Some(vec![]))
        }
        _ => Ok(Some(vec![])),
    }
}

/// Parse one Amaru log dict into a peer action, or `None` if not peer-relevant.
///
/// TODO(amaru-peers): wait for Amaru network-stack peer lifecycle emits before
/// treating this path as production-complete (see module docs).
pub fn parse_amaru_peer_action(raw: &Value) -> Result<Option<AmaruPeerAction>, EventError> {
    if !is_amaru_message(raw) {
        return Ok(None);
    }
    let fields = raw
        .get("fields")
        .ok_or_else(|| EventError::InvalidData("missing fields".into()))?;
    let msg = match fields.get("message").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => return Ok(None),
    };

    const PEER: &[&str] = &[
        "manager.peer.handshake_completed",
        "handshake_completed",
        "manager.peer.local_use_applied",
        "local_use_applied",
        "manager.peer.set_local_use",
        "set_local_use",
        "manager.peer.connect",
        "connect",
        "manager.peer.connected",
        "connected",
        "manager.peer.connection_died_handled",
        "connection_died_handled",
        "connection.child_died",
        "child_died",
        "peer_selection.peer.demoted",
        "peer.demoted",
        "peer_selection.peer.connected",
        "manager.peer.remote_use",
        "remote_use",
        "manager.listen.started",
        "listen.started",
        "peer_selection.connect_initial",
        "connect_initial",
        "shutdown",
        "lifecycle.shutdown",
        "run",
        "manager.peer.disconnecting",
        "disconnecting",
        "mux.failed",
    ];
    if !PEER.contains(&msg) {
        return Ok(None);
    }

    let target = raw.get("target").and_then(|v| v.as_str()).unwrap_or("");
    if msg == "run" && !target.contains("amaru::node") {
        return Ok(None);
    }

    let at = parse_timestamp(raw, msg)?;
    let (remote_addr, remote_port) = optional_peer_fields(fields);
    let conn_id = json_i64(fields, "conn_id");

    if matches!(
        msg,
        "peer_selection.connect_initial" | "connect_initial" | "run"
    ) {
        let mut listen_addr = None;
        let mut listen_port = None;
        if let Some(arr) = fields.get("listen_addrs").and_then(|v| v.as_array()) {
            if let Some(first) = arr.iter().find_map(|v| v.as_str()) {
                if let Ok((a, p)) = parse_peer_hostport(first) {
                    listen_addr = Some(a);
                    listen_port = Some(p);
                }
            }
        }
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::NodeStart,
            at,
            ns: msg.to_string(),
            remote_addr: None,
            remote_port: None,
            conn_id,
            local_use: None,
            role: None,
            child: None,
            listen_addr,
            listen_port,
            we_dialed_hint: false,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(msg, "shutdown" | "lifecycle.shutdown") {
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::NodeStop,
            at,
            ns: msg.to_string(),
            remote_addr: None,
            remote_port: None,
            conn_id: None,
            local_use: None,
            role: None,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint: false,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(msg, "manager.listen.started" | "listen.started") {
        let mut listen_addr = None;
        let mut listen_port = None;
        if let Some(raw_addr) = fields.get("listen_addr").and_then(|v| v.as_str()) {
            if !raw_addr.is_empty() {
                if let Ok((a, p)) = parse_peer_hostport(raw_addr) {
                    listen_addr = Some(a);
                    listen_port = Some(p);
                }
            }
        }
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Listen,
            at,
            ns: msg.to_string(),
            remote_addr: None,
            remote_port: None,
            conn_id: None,
            local_use: None,
            role: None,
            child: None,
            listen_addr,
            listen_port,
            we_dialed_hint: false,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(
        msg,
        "manager.peer.connect"
            | "connect"
            | "manager.peer.connected"
            | "connected"
            | "peer_selection.peer.connected"
    ) {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        // peer_selection.peer.connected also fires for accepted inbound legs.
        let inbound = fields
            .get("direction")
            .and_then(|v| v.as_str())
            .is_some_and(|d| {
                matches!(
                    d.trim().to_ascii_lowercase().as_str(),
                    "inbound" | "incoming" | "responder"
                )
            });
        if inbound {
            return Ok(None);
        }
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::DialHint,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: normalize_local_use(fields.get("local_use").and_then(|v| v.as_str())),
            role: None,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint: true,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(
        msg,
        "manager.peer.handshake_completed" | "handshake_completed"
    ) {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        let role = fields
            .get("role")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let we_dialed_hint = role
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("initiator"));
        let n2n_version = json_i64(fields, "n2n_version").map(|n| n as i32);
        let diffusion_mode = map_diffusion_mode(fields.get("initiator_only_diffusion_mode"));
        let peer_sharing = map_peer_sharing(fields.get("peer_sharing"));
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Open,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: None,
            role,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint,
            demoted: false,
            n2n_version,
            diffusion_mode,
            peer_sharing,
            close_outcome: None,
        }));
    }

    if matches!(
        msg,
        "manager.peer.local_use_applied"
            | "local_use_applied"
            | "manager.peer.set_local_use"
            | "set_local_use"
            | "manager.peer.remote_use"
            | "remote_use"
    ) {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Temperature,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: normalize_local_use(
                fields
                    .get("local_use")
                    .or_else(|| fields.get("remote_use"))
                    .and_then(|v| v.as_str()),
            ),
            role: None,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint: false,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(msg, "peer_selection.peer.demoted" | "peer.demoted") {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Temperature,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: Some("maintenance".into()),
            role: None,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint: false,
            demoted: true,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    if matches!(
        msg,
        "manager.peer.connection_died_handled" | "connection_died_handled"
    ) {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        let role = fields
            .get("role")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let we_dialed_hint = role
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("initiator"));
        let close_outcome = fields
            .get("outcome")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Close,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: None,
            role,
            child: None,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome,
        }));
    }

    if matches!(
        msg,
        "connection.child_died"
            | "child_died"
            | "manager.peer.disconnecting"
            | "disconnecting"
            | "mux.failed"
    ) {
        let (Some(remote_addr), Some(remote_port)) = (remote_addr, remote_port) else {
            return Ok(None);
        };
        let child = fields
            .get("child")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        return Ok(Some(AmaruPeerAction {
            kind: AmaruActionKind::Close,
            at,
            ns: msg.to_string(),
            remote_addr: Some(remote_addr),
            remote_port: Some(remote_port),
            conn_id,
            local_use: None,
            role: None,
            child,
            listen_addr: None,
            listen_port: None,
            we_dialed_hint: false,
            demoted: false,
            n2n_version: None,
            diffusion_mode: None,
            peer_sharing: None,
            close_outcome: None,
        }));
    }

    Ok(Some(AmaruPeerAction {
        kind: AmaruActionKind::Ignore,
        at,
        ns: msg.to_string(),
        remote_addr,
        remote_port,
        conn_id,
        local_use: None,
        role: None,
        child: None,
        listen_addr: None,
        listen_port: None,
        we_dialed_hint: false,
        demoted: false,
        n2n_version: None,
        diffusion_mode: None,
        peer_sharing: None,
        close_outcome: None,
    }))
}

/// Parse blockperf lines only (peer session steps use [`AmaruPeerBridge`]).
pub fn parse_amaru_events(
    raw: &Value,
    local_addr: &str,
    local_port: i32,
    fork_hashes: &mut HashSet<String>,
) -> Result<Option<Vec<ParsedEvent>>, EventError> {
    parse_amaru_block_events(raw, local_addr, local_port, fork_hashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksample::BlockSampleGroup;
    use crate::config::AppSettings;
    use crate::load_testdata_json;
    use crate::peer::EventRole;
    use crate::peer_tracker::PeerTracker;
    use std::collections::HashMap;

    fn amaru_line(message: &str, extra: &[(&str, Value)]) -> Value {
        let mut fields = serde_json::Map::new();
        fields.insert("message".into(), Value::String(message.into()));
        for (k, v) in extra {
            fields.insert((*k).into(), v.clone());
        }
        serde_json::json!({
            "timestamp": "2026-09-22T11:55:29.533558Z",
            "level": "INFO",
            "target": "amaru::protocols",
            "fields": fields,
        })
    }

    #[test]
    fn bridge_outbound_diffusion_lifecycle() {
        let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
        let mut bridge = AmaruPeerBridge::new("0.0.0.0".into(), 5001);
        let peer = "1.2.3.4:3001";

        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.listen.started",
                &[("listen_addr", Value::String("0.0.0.0:5001".into()))],
            ),
        );
        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.connect",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.handshake_completed",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        assert_eq!(
            tracker
                .find_open("0.0.0.0", 5001, "1.2.3.4", 3001)
                .expect("open")
                .we_dialed,
            Some(true)
        );

        let hot = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.local_use_applied",
                &[
                    ("peer", Value::String(peer.into())),
                    ("local_use", Value::String("diffusion".into())),
                ],
            ),
        );
        assert!(hot.iter().any(|r| r.event_role == EventRole::Temperature));
        assert_eq!(
            tracker
                .find_open("0.0.0.0", 5001, "1.2.3.4", 3001)
                .unwrap()
                .outbound_temperature,
            PeerState::Hot
        );

        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "peer_selection.peer.demoted",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        assert_eq!(
            tracker
                .find_open("0.0.0.0", 5001, "1.2.3.4", 3001)
                .unwrap()
                .outbound_temperature,
            PeerState::Warm
        );

        let closed = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.connection_died_handled",
                &[
                    ("peer", Value::String(peer.into())),
                    ("outcome", Value::String("peer_removed".into())),
                    ("role", Value::String("initiator".into())),
                ],
            ),
        );
        assert!(closed.iter().any(|r| r.event_role == EventRole::Close));
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn bridge_inbound_idle_then_child_died() {
        let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
        let mut bridge = AmaruPeerBridge::new("0.0.0.0".into(), 5001);
        let peer = "1.2.3.5:4555";

        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.listen.started",
                &[("listen_addr", Value::String("0.0.0.0:5001".into()))],
            ),
        );
        let open = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.handshake_completed",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].we_dialed, Some(false));

        let none = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.local_use_applied",
                &[
                    ("peer", Value::String(peer.into())),
                    ("local_use", Value::String("none".into())),
                ],
            ),
        );
        assert!(none.is_empty());

        let child = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "connection.child_died",
                &[
                    ("peer", Value::String(peer.into())),
                    ("child", Value::String("Mux".into())),
                ],
            ),
        );
        assert_eq!(child.len(), 1);
        assert_eq!(child[0].event_role, EventRole::Close);

        let dup = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.connection_died_handled",
                &[
                    ("peer", Value::String(peer.into())),
                    ("outcome", Value::String("peer_removed".into())),
                    ("role", Value::String("responder".into())),
                ],
            ),
        );
        assert!(dup.is_empty());
    }

    #[test]
    fn handshake_maps_bool_peer_sharing_and_diffusion_tokens() {
        let raw = amaru_line(
            "manager.peer.handshake_completed",
            &[
                ("peer", Value::String("203.0.113.70:3001".into())),
                ("role", Value::String("initiator".into())),
                ("n2n_version", Value::from(14)),
                ("initiator_only_diffusion_mode", Value::Bool(false)),
                ("peer_sharing", Value::Bool(true)),
            ],
        );
        let action = parse_amaru_peer_action(&raw).unwrap().unwrap();
        assert_eq!(
            action.diffusion_mode.as_deref(),
            Some("InitiatorAndResponderDiffusionMode")
        );
        assert_eq!(action.peer_sharing.as_deref(), Some("PeerSharingEnabled"));
        assert!(action.we_dialed_hint);
    }

    #[test]
    fn bridge_handshake_child_died_without_open_skipped() {
        let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
        let mut bridge = AmaruPeerBridge::new("0.0.0.0".into(), 5001);
        let reports = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "connection.child_died",
                &[
                    ("peer", Value::String("1.2.3.6:46488".into())),
                    ("child", Value::String("Handshake".into())),
                ],
            ),
        );
        assert!(reports.is_empty());
        assert_eq!(tracker.open_count(), 0);
    }

    #[test]
    fn bridge_ignores_set_local_use_intent() {
        let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
        let mut bridge = AmaruPeerBridge::new("0.0.0.0".into(), 5001);
        let peer = "1.2.3.7:3001";
        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.handshake_completed",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        let reports = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.set_local_use",
                &[
                    ("peer", Value::String(peer.into())),
                    ("local_use", Value::String("diffusion".into())),
                ],
            ),
        );
        assert!(reports.is_empty());
    }

    #[test]
    fn bridge_close_skipped_for_kept_for_outcome() {
        let mut tracker = PeerTracker::new(HashMap::new(), 0, 0);
        let mut bridge = AmaruPeerBridge::new("0.0.0.0".into(), 5001);
        let peer = "1.2.3.8:3001";
        bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.handshake_completed",
                &[("peer", Value::String(peer.into()))],
            ),
        );
        let reports = bridge.apply_message(
            &mut tracker,
            &amaru_line(
                "manager.peer.connection_died_handled",
                &[
                    ("peer", Value::String(peer.into())),
                    ("outcome", Value::String("kept_for_duplex".into())),
                ],
            ),
        );
        assert!(reports.is_empty());
        assert_eq!(tracker.open_count(), 1);
    }

    #[test]
    fn parse_blocksample_fixture_complete() {
        let lines = load_testdata_json("amaru/blocksample_86202e50.json").unwrap();
        let arr = lines.as_array().unwrap();
        let settings = AppSettings::default();
        let mut fork = HashSet::new();
        let mut group: Option<BlockSampleGroup> = None;
        for raw in arr {
            let events = parse_amaru_events(raw, "0.0.0.0", 3000, &mut fork)
                .unwrap()
                .unwrap();
            for ev in events {
                let hash = match &ev {
                    ParsedEvent::DownloadedHeader(e) => e.block_hash.clone(),
                    ParsedEvent::SendFetchRequest(e) => e.block_hash.clone(),
                    ParsedEvent::CompletedBlockFetch(e) => e.block_hash.clone(),
                    ParsedEvent::ChainAdopt(e) => e.block_hash.clone(),
                    _ => continue,
                };
                let g = group.get_or_insert_with(|| BlockSampleGroup::new(hash, settings.clone()));
                g.add_parsed(ev).unwrap();
            }
        }
        let g = group.expect("group");
        assert!(g.is_complete());
        assert!(g.is_ok());
        let sample = g.get_sample().unwrap();
        assert!(sample.block_hash.starts_with("86202e50"));
        assert_eq!(sample.block_number, 14_238_750);
        assert_eq!(sample.block_size, 1484);
        assert_eq!(sample.block_remote_addr, "203.0.113.20");
        assert_eq!(sample.header_remote_addr, "203.0.113.10");
        assert_eq!(sample.header2_remote_addr, "203.0.113.20");
        assert_eq!(sample.header3_remote_addr, "198.51.100.30");
    }

    #[test]
    fn parse_ipv4_peer() {
        assert_eq!(
            parse_peer_hostport("203.0.113.10:9630").unwrap(),
            ("203.0.113.10".into(), 9630)
        );
    }

    #[test]
    fn tip_adopt_fork_marks_switched() {
        let mut forks = HashSet::new();
        let tip = serde_json::json!({
            "timestamp": "2026-01-01T00:00:00.000000Z",
            "level": "INFO",
            "fields": {
                "message": "tip.adopt",
                "header_hash": "deadbeefcafe",
                "adopt_kind": "fork_switch",
                "slot": 1
            },
            "target": "amaru::consensus"
        });
        let _ = parse_amaru_events(&tip, "0.0.0.0", 3000, &mut forks)
            .unwrap()
            .unwrap();
        assert!(forks.contains("deadbeefcafe"));

        let adopt = serde_json::json!({
            "timestamp": "2026-01-01T00:00:01.000000Z",
            "level": "DEBUG",
            "fields": {
                "message": "block.adopted",
                "header_hash": "deadbeefcafe",
                "slot": 1
            },
            "target": "amaru::openblockperf"
        });
        let events = parse_amaru_events(&adopt, "0.0.0.0", 3000, &mut forks)
            .unwrap()
            .unwrap();
        match &events[0] {
            ParsedEvent::ChainAdopt(e) => assert!(e.switched_fork),
            other => panic!("expected ChainAdopt, got {other:?}"),
        }
    }
}
