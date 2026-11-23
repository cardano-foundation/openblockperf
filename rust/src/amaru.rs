//! Amaru JSON log → ParsedEvent (blocksample + minimal peer lifecycle).
//!
//! Match key is `fields.message`. Blockperf steps are always DEBUG after Amaru #1683.

use crate::events::{
    ChainAdoptEvent, CompletedBlockFetchEvent, DownloadedHeaderEvent, Endpoints, EventError,
    HandshakeSuccessEvent, NetworkLifecycleEvent, ParsedEvent, SendFetchRequestEvent,
};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashSet;
use std::net::IpAddr;
use std::str::FromStr;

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
        IpAddr::from_str(addr)
            .map_err(|_| EventError::InvalidData(format!("bad addr {addr}")))?;
        Ok((addr.to_string(), port))
    } else {
        let (addr, port_s) = peer
            .rsplit_once(':')
            .ok_or_else(|| EventError::InvalidData(format!("bad peer {peer}")))?;
        let port: i32 = port_s
            .parse()
            .map_err(|_| EventError::InvalidData(format!("bad port in {peer}")))?;
        IpAddr::from_str(addr)
            .map_err(|_| EventError::InvalidData(format!("bad addr {addr}")))?;
        Ok((addr.to_string(), port))
    }
}

fn parse_timestamp(raw: &Value) -> Result<DateTime<Utc>, EventError> {
    let s = raw
        .get("timestamp")
        .and_then(|v| v.as_str())
        .ok_or_else(|| EventError::InvalidData("missing timestamp".into()))?;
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

/// Parse one Amaru log line into zero or more ParsedEvents.
///
/// Returns `Ok(None)` when the line is Amaru-shaped but not a signal we use.
/// Updates `fork_hashes` on `tip.adopt` with `adopt_kind=fork_switch`.
pub fn parse_amaru_events(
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
    let target = raw.get("target").and_then(|v| v.as_str()).unwrap_or("");
    let at = parse_timestamp(raw)?;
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
                    ns: format!("amaru::blockperf.{msg}"),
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
                    ns: format!("amaru::blockperf.{msg}"),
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
                    ns: format!("amaru::blockperf.{msg}"),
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
                ns: format!("amaru::blockperf.{msg}"),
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
        "manager.peer.handshake_completed" | "handshake_completed" => {
            let peer = fields
                .get("peer")
                .and_then(|v| v.as_str())
                .ok_or_else(|| EventError::InvalidData("handshake missing peer".into()))?;
            let (remote_addr, remote_port) = parse_peer_hostport(peer)?;
            let n2n_version = json_i64(fields, "n2n_version").map(|n| n as i32);
            let diffusion_mode = fields
                .get("initiator_only_diffusion_mode")
                .and_then(|v| v.as_bool())
                .map(|only| {
                    if only {
                        "initiator-only".to_string()
                    } else {
                        "initiator-and-responder".to_string()
                    }
                });
            let peer_sharing = fields
                .get("peer_sharing")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Ok(Some(vec![ParsedEvent::HandshakeSuccess(
                HandshakeSuccessEvent {
                    at,
                    ns: msg.to_string(),
                    host,
                    endpoints: endpoints(local_addr, local_port, &remote_addr, remote_port),
                    n2n_version,
                    diffusion_mode,
                    peer_sharing,
                    peras_support: None,
                },
            )]))
        }
        "peer_selection.connect_initial"
        | "connect_initial"
        | "manager.listen.started"
        | "listen.started" => Ok(Some(vec![ParsedEvent::NetworkLifecycle(
            NetworkLifecycleEvent {
                at,
                ns: msg.to_string(),
                host,
                start: true,
            },
        )])),
        "run" if target.contains("amaru::node") => Ok(Some(vec![ParsedEvent::NetworkLifecycle(
            NetworkLifecycleEvent {
                at,
                ns: msg.to_string(),
                host,
                start: true,
            },
        )])),
        "shutdown" => Ok(Some(vec![ParsedEvent::NetworkLifecycle(
            NetworkLifecycleEvent {
                at,
                ns: msg.to_string(),
                host,
                start: false,
            },
        )])),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksample::BlockSampleGroup;
    use crate::config::AppSettings;
    use crate::load_testdata_json;

    #[test]
    fn parse_blocksample_fixture_complete() {
        let lines = load_testdata_json("amaru/blocksample_86202e50.json").unwrap();
        let arr = lines.as_array().unwrap();
        let settings = AppSettings::default();
        let mut fork = HashSet::new();
        let mut group: Option<BlockSampleGroup> = None;
        for raw in arr {
            let events =
                parse_amaru_events(raw, "0.0.0.0", 3000, &mut fork).unwrap().unwrap();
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
        assert_eq!(sample.block_remote_addr, "212.83.43.88");
        assert_eq!(sample.header_remote_addr, "5.9.63.216");
        assert_eq!(sample.header2_remote_addr, "212.83.43.88");
        assert_eq!(sample.header3_remote_addr, "176.9.51.254");
    }

    #[test]
    fn parse_ipv4_peer() {
        assert_eq!(
            parse_peer_hostport("5.9.63.216:9630").unwrap(),
            ("5.9.63.216".into(), 9630)
        );
    }
}
