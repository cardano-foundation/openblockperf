//! HTTP API client for OpenBlockperf backend.

use crate::blocksample::BlockSample;
use crate::config::AppSettings;
use crate::discovery::EndpointPool;
use crate::events::PeerEventChangeType;
use crate::ip_obfuscate::obfuscate_addr;
use crate::peer::{CloseReason, EventRole, PeerDirection};
use crate::peer_tracker::PeerReport;
use crate::sysstats::{HostStatsSubmitBody, NodeStatsSubmitBody};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerEventRequest {
    pub at: DateTime<Utc>,
    pub direction: String,
    pub local_addr: String,
    pub local_port: i32,
    pub remote_addr: String,
    pub remote_port: i32,
    pub change_type: String,
    pub last_seen: DateTime<Utc>,
    pub last_state: String,
    pub duplex: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n2n_version: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diffusion_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_sharing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peras_support: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub we_dialed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_role: Option<String>,
}

impl PeerEventRequest {
    pub fn from_report(report: &PeerReport, obfuscate_internal_ips: &[String]) -> Self {
        let duplex = matches!(
            (report.peer.state_inbound, report.peer.state_outbound),
            (
                crate::peer::PeerState::Warm | crate::peer::PeerState::Hot,
                crate::peer::PeerState::Warm | crate::peer::PeerState::Hot
            )
        ) || report.peer.duplex;
        Self {
            at: report.at,
            direction: report.direction.as_str().to_string(),
            local_addr: obfuscate_addr(&report.peer.local_addr, obfuscate_internal_ips),
            local_port: report.peer.local_port,
            remote_addr: obfuscate_addr(&report.peer.remote_addr, obfuscate_internal_ips),
            remote_port: report.remote_port,
            change_type: report.change_type.as_str().to_string(),
            last_seen: report.peer.last_signal.unwrap_or(report.at),
            last_state: report.state.clone(),
            duplex,
            n2n_version: report.peer.n2n_version,
            diffusion_mode: report.peer.diffusion_mode.clone(),
            peer_sharing: report.peer.peer_sharing.clone(),
            peras_support: report.peer.peras_support.clone(),
            node_generation: Some(report.node_generation),
            session_id: report.session_id.clone(),
            close_reason: report.close_reason.map(|r| r.as_str().to_string()),
            we_dialed: report.we_dialed,
            event_role: Some(report.event_role.as_str().to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientInfoRequest {
    pub node_version: String,
    pub client_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpProofResponse {
    pub token: String,
    pub ip: Option<String>,
    pub hostname: Option<String>,
    pub expires_at: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpRegistrationResponse {
    pub status: String,
    pub msg: Option<String>,
    pub apikey: Option<String>,
    pub ipaddress: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrationChallengeResponse {
    pub challenge: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitSignedChallengeResponse {
    /// Issued ApiKey. Missing/null must be treated as failure (see GH #34).
    pub apikey: Option<String>,
}

/// One-time web UI access token (plaintext returned once; backend stores hash).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebAccessTokenResponse {
    pub token: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

pub struct ApiClient {
    settings: AppSettings,
    pool: EndpointPool,
    http: reqwest::Client,
}

impl ApiClient {
    pub async fn new(settings: AppSettings, service_mode: bool) -> Result<Self> {
        let pool = EndpointPool::new(settings.clone(), service_mode).await?;
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(
                settings.api_request_timeout_ms,
            ))
            .build()?;
        Ok(Self {
            settings,
            pool,
            http,
        })
    }

    fn headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(key) = self
            .settings
            .api_key
            .as_ref()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
        {
            headers.insert("X-Api-Key", key.parse().unwrap());
        }
        headers.insert(
            "X-Hostname",
            self.settings
                .node_name
                .parse()
                .unwrap_or_else(|_| reqwest::header::HeaderValue::from_static("unknown")),
        );
        headers
    }

    async fn post_json<T: Serialize, R: for<'de> Deserialize<'de>>(
        &mut self,
        path: &str,
        body: &T,
    ) -> Result<R> {
        let retries = 1 + self.settings.api_request_retries;
        let mut last_err = anyhow!("no attempt");
        for _ in 0..retries {
            let base = self.pool.ensure_ready().await?.base_url.clone();
            let url = format!("{base}{}", path.trim_start_matches('/'));
            match self
                .http
                .post(&url)
                .headers(self.headers())
                .json(body)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(resp.json().await?);
                    }
                    if status.is_server_error() {
                        warn!(%url, %status, "API 5xx, failing over");
                        let _ = self.pool.failover_from(&base).await;
                        last_err = anyhow!("HTTP {status}");
                        continue;
                    }
                    let text = resp.text().await.unwrap_or_default();
                    if already_accepted_body(&text) {
                        if let Ok(v) = serde_json::from_str(&text) {
                            return Ok(v);
                        }
                    }
                    return Err(anyhow!("{}", format_http_error(status, &text)));
                }
                Err(e) => {
                    debug!(%url, error = %e, "transport error");
                    let _ = self.pool.failover_from(&base).await;
                    last_err = e.into();
                }
            }
        }
        Err(last_err)
    }

    pub async fn submit_blocksample(&mut self, sample: &BlockSample) -> Result<()> {
        let mut payload = sample.clone();
        let ips = &self.settings.obfuscate_internal_ips;
        payload.header_remote_addr = obfuscate_addr(&payload.header_remote_addr, ips);
        payload.header2_remote_addr = obfuscate_addr(&payload.header2_remote_addr, ips);
        payload.header3_remote_addr = obfuscate_addr(&payload.header3_remote_addr, ips);
        payload.block_remote_addr = obfuscate_addr(&payload.block_remote_addr, ips);
        payload.local_addr = obfuscate_addr(&payload.local_addr, ips);
        if payload.client_version.is_none() {
            payload.client_version = Some(env!("CARGO_PKG_VERSION").to_string());
        }
        if payload.node_vendor.is_none() {
            let kind = self.settings.node_kind.trim();
            if !kind.is_empty() && kind != "auto" {
                payload.node_vendor = Some(kind.to_string());
            }
        }
        let _: serde_json::Value = self.post_json("submit/blocksample", &payload).await?;
        Ok(())
    }

    pub async fn submit_nodestats(&mut self, body: &NodeStatsSubmitBody) -> Result<()> {
        let _: serde_json::Value = self.post_json("submit/nodestats", body).await?;
        Ok(())
    }

    pub async fn submit_hoststats(&mut self, body: &HostStatsSubmitBody) -> Result<()> {
        let _: serde_json::Value = self.post_json("submit/hoststats", body).await?;
        Ok(())
    }

    pub async fn submit_hostbench(
        &mut self,
        result: &crate::host_bench::HostBenchResult,
    ) -> Result<()> {
        let body = result.submit_body();
        let _: serde_json::Value = self.post_json("submit/hostbench", &body).await?;
        Ok(())
    }

    /// Returns `true` when an HTTP submit was performed.
    pub async fn submit_peer_report(&mut self, report: &PeerReport) -> Result<bool> {
        if !report.change_type.reportable() && report.event_role == EventRole::Temperature {
            return Ok(false);
        }
        let mut body = PeerEventRequest::from_report(report, &self.settings.obfuscate_internal_ips);
        body.diffusion_mode = body
            .diffusion_mode
            .as_deref()
            .map(crate::peer::normalize_diffusion_mode);
        body.peer_sharing = body
            .peer_sharing
            .as_deref()
            .map(crate::peer::normalize_peer_sharing);
        let _: serde_json::Value = self.post_json("submit/peerevent", &body).await?;
        Ok(true)
    }

    pub async fn submit_clientinfo(
        &mut self,
        node_version: &str,
        client_version: &str,
    ) -> Result<()> {
        let body = ClientInfoRequest {
            node_version: node_version.to_string(),
            client_version: client_version.to_string(),
        };
        let _: serde_json::Value = self.post_json("submit/clientinfo", &body).await?;
        Ok(())
    }

    pub async fn request_calidus_challenge(&mut self, pool_id_bech32: &str) -> Result<String> {
        #[derive(Serialize)]
        struct Req<'a> {
            pool_id_bech32: &'a str,
        }
        let resp: RegistrationChallengeResponse = self
            .post_json("registration/calidus/challenge", &Req { pool_id_bech32 })
            .await?;
        Ok(resp.challenge)
    }

    pub async fn submit_calidus(
        &mut self,
        pool_id_bech32: &str,
        signature_hex: &str,
    ) -> Result<String> {
        #[derive(Serialize)]
        struct Req<'a> {
            pool_id_bech32: &'a str,
            signature_hex: &'a str,
        }
        // Backend no longer serves /registration/submit (404); use calidus/submit.
        let value: serde_json::Value = self
            .post_json(
                "registration/calidus/submit",
                &Req {
                    pool_id_bech32,
                    signature_hex,
                },
            )
            .await?;
        if value.is_null() {
            return Err(anyhow!("Calidus registration returned null response body"));
        }
        let resp: SubmitSignedChallengeResponse = serde_json::from_value(value)
            .map_err(|e| anyhow!("Calidus registration response parse failed: {e}"))?;
        match resp.apikey.filter(|k| !k.is_empty()) {
            Some(apikey) => Ok(apikey),
            None => Err(anyhow!(
                "Calidus registration returned no apikey; \
                 backend may have failed or returned an unexpected body"
            )),
        }
    }

    pub async fn refresh_endpoints(&mut self) -> Result<()> {
        self.pool.refresh().await
    }

    /// Request a new web access token for the manage UI. Requires a configured api_key.
    /// Issuing a new token invalidates any previous token for this API key (server-side).
    pub async fn request_web_access_token(&mut self) -> Result<WebAccessTokenResponse> {
        if self
            .settings
            .api_key
            .as_ref()
            .filter(|k| !k.is_empty())
            .is_none()
        {
            return Err(anyhow!(
                "web-access-token requires an api_key; run `blockperf register-ip` or \
                 `blockperf register-calidus` first"
            ));
        }
        crate::config::validate_node_name(&self.settings.node_name).map_err(|e| {
            anyhow!("{e}; fix node_name in config (sent as X-Hostname) before web-access-token")
        })?;

        let endpoint = self.pool.ensure_ready().await?;
        let base = endpoint.base_url.clone();
        let url = format!("{base}registration/web-access-token");
        let resp = self
            .http
            .post(&url)
            .headers(self.headers())
            .json(&serde_json::json!({}))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "web-access-token {}: sent X-Hostname={:?}, url={url}",
                format_http_error(status, &text),
                self.settings.node_name
            ));
        }
        let body: WebAccessTokenResponse = resp.json().await?;
        if body.token.trim().is_empty() {
            return Err(anyhow!("web-access-token response missing token"));
        }
        Ok(body)
    }

    pub async fn request_ip_proof(&mut self, family: &str) -> Result<IpProofResponse> {
        if family != "v4" && family != "v6" {
            return Err(anyhow!("family must be 'v4' or 'v6'"));
        }
        let endpoint = self.pool.ensure_ready().await?;
        let base = endpoint.base_url.clone();
        let url = format!("{base}registration/ip/proof");
        let local_address = if family == "v4" { "0.0.0.0" } else { "::" };
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(
                self.settings.api_request_timeout_ms,
            ))
            .local_address(local_address.parse().ok())
            .build()?;
        let mut headers = self.headers();
        headers.insert("X-Api-Key", "".parse().unwrap());
        let resp = http.post(&url).headers(headers).send().await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "IP proof {}: sent X-Hostname={:?}, family={family}, url={url}",
                format_http_error(status, &text),
                self.settings.node_name
            ));
        }
        Ok(resp.json().await?)
    }

    pub async fn collect_ip_proofs(&mut self) -> HashMap<String, IpProofResponse> {
        let mut proofs = HashMap::new();
        for family in ["v4", "v6"] {
            match self.request_ip_proof(family).await {
                Ok(proof) => {
                    info!(family, ip = ?proof.ip, "IP proof accepted");
                    proofs.insert(family.to_string(), proof);
                }
                Err(e) => {
                    warn!(family, error = %e, "IP proof unavailable");
                }
            }
        }
        proofs
    }

    pub async fn clientip_registration(
        &mut self,
        force: bool,
        update_ip: bool,
        proof_tokens: Option<Vec<String>>,
    ) -> Result<IpRegistrationResponse> {
        #[derive(Serialize)]
        struct Body {
            proof_tokens: Vec<String>,
        }
        let endpoint = self.pool.ensure_ready().await?;
        let base = endpoint.base_url.clone();
        let url = format!("{base}registration/ip");
        let mut headers = self.headers();
        headers.insert("X-Force-Renewal", force.to_string().parse().unwrap());
        headers.insert("X-Update-Ip", update_ip.to_string().parse().unwrap());

        let req = self.http.post(&url).headers(headers);
        let resp = if let Some(tokens) = proof_tokens.filter(|t| !t.is_empty()) {
            req.json(&Body {
                proof_tokens: tokens,
            })
            .send()
            .await?
        } else {
            // Legacy: empty body binds the single observed source IP.
            req.send().await?
        };
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "IP registration {}: sent X-Hostname={:?}, force={force}, update_ip={update_ip}, url={url}",
                format_http_error(status, &text),
                self.settings.node_name
            ));
        }
        Ok(resp.json().await?)
    }

    /// Dual-stack register: collect proofs, then submit. Falls back to legacy.
    pub async fn register_ip(
        &mut self,
        force: bool,
        update_ip: bool,
    ) -> Result<(
        IpRegistrationResponse,
        HashMap<String, IpProofResponse>,
        bool,
    )> {
        crate::config::validate_node_name(&self.settings.node_name).map_err(|e| {
            anyhow!("{e}; fix node_name in config (sent as X-Hostname) before register-ip")
        })?;
        let proofs = self.collect_ip_proofs().await;
        let tokens: Vec<String> = ["v4", "v6"]
            .iter()
            .filter_map(|f| proofs.get(*f).map(|p| p.token.clone()))
            .collect();
        if tokens.is_empty() {
            warn!("No IP proofs collected; falling back to legacy single-stack registration");
            let response = self.clientip_registration(force, update_ip, None).await?;
            return Ok((response, proofs, true));
        }
        if update_ip && tokens.len() < 2 {
            info!("update-ip with a single proof; other family may still 401 until both succeed");
        }
        let response = self
            .clientip_registration(force, update_ip, Some(tokens))
            .await?;
        Ok((response, proofs, false))
    }

    pub fn selected_base_url(&self) -> Option<String> {
        self.pool.current().map(|e| e.base_url.clone())
    }
}

fn already_accepted_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("already_accepted") || lower.contains("already accepted")
}

/// Format an HTTP error for logs without dumping HTML/nginx pages.
fn format_http_error(status: reqwest::StatusCode, body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return format!("HTTP {status}");
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with('<') || lower.contains("<html") || lower.contains("<!doctype") {
        return format!("HTTP {status}");
    }
    const MAX: usize = 200;
    if trimmed.len() > MAX {
        let mut end = MAX;
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("HTTP {status}: {}…", &trimmed[..end])
    } else {
        format!("HTTP {status}: {trimmed}")
    }
}

// Keep enums referenced for serde stability / future payload builders.
#[allow(dead_code)]
fn _touch_enums() {
    let _ = PeerDirection::Inbound;
    let _ = CloseReason::Ttl;
    let _ = PeerEventChangeType::ColdWarm;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksample::BlockSample;
    use crate::load_testdata_json;
    use crate::peer::{EventRole, PeerDirection, PeerState};
    use crate::peer_tracker::{Peer, PeerReport};
    use chrono::Utc;

    #[test]
    fn format_http_error_strips_html() {
        let html = "<html>\n<head><title>401 Authorization Required</title></head>\n<body>\n<center><h1>401 Authorization Required</h1></center>\n</body>\n</html>";
        assert_eq!(
            format_http_error(reqwest::StatusCode::UNAUTHORIZED, html),
            "HTTP 401 Unauthorized"
        );
        assert_eq!(
            format_http_error(
                reqwest::StatusCode::BAD_REQUEST,
                r#"{"error":"bad hostname"}"#
            ),
            "HTTP 400 Bad Request: {\"error\":\"bad hostname\"}"
        );
        assert_eq!(
            format_http_error(reqwest::StatusCode::FORBIDDEN, ""),
            "HTTP 403 Forbidden"
        );
    }

    #[test]
    fn api_fixture_shapes() {
        let proof = load_testdata_json("api/ip_proof_response.json").unwrap();
        let parsed: IpProofResponse = serde_json::from_value(proof).unwrap();
        assert_eq!(parsed.token, "proof-token-example");

        let reg = load_testdata_json("api/ip_registration_response.json").unwrap();
        let parsed: IpRegistrationResponse = serde_json::from_value(reg).unwrap();
        assert_eq!(parsed.status, "registered");
        assert_eq!(parsed.apikey.as_deref(), Some("test-api-key"));
    }

    #[test]
    fn calidus_submit_response_requires_apikey() {
        let ok: SubmitSignedChallengeResponse =
            serde_json::from_value(serde_json::json!({"apikey": "pk_ok"})).unwrap();
        assert_eq!(ok.apikey.as_deref(), Some("pk_ok"));

        let missing: SubmitSignedChallengeResponse =
            serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(missing.apikey.is_none());

        let null_field: SubmitSignedChallengeResponse =
            serde_json::from_value(serde_json::json!({"apikey": null})).unwrap();
        assert!(null_field.apikey.is_none());
    }

    #[test]
    fn outbound_privacy_at_payload_boundary() {
        let allow = vec!["203.0.113.10".to_string()];
        let sample = BlockSample {
            block_hash: "abc".into(),
            block_number: 1,
            block_size: 10,
            block_g: 0.1,
            slot: 1,
            slot_time: "2026-01-01T00:00:00Z".into(),
            header_remote_addr: "10.1.2.3".into(),
            header_remote_port: 3001,
            header2_remote_addr: "fd12:3456:789a::1".into(),
            header2_remote_port: 3001,
            header3_remote_addr: "203.0.113.10".into(),
            header3_remote_port: 3001,
            header_delta: 1,
            block_remote_addr: "192.168.0.5".into(),
            block_remote_port: 3001,
            block_request_delta: 1,
            block_response_delta: 1,
            block_adopt_delta: 1,
            local_addr: "127.0.0.1".into(),
            local_port: 3001,
            magic: 1,
            client_version: None,
            node_vendor: None,
            node_version: None,
        };
        let mut payload = sample.clone();
        payload.header_remote_addr = obfuscate_addr(&payload.header_remote_addr, &allow);
        payload.header2_remote_addr = obfuscate_addr(&payload.header2_remote_addr, &allow);
        payload.header3_remote_addr = obfuscate_addr(&payload.header3_remote_addr, &allow);
        payload.block_remote_addr = obfuscate_addr(&payload.block_remote_addr, &allow);
        payload.local_addr = obfuscate_addr(&payload.local_addr, &allow);
        assert_eq!(payload.header_remote_addr, "0.0.0.0");
        assert_eq!(payload.header2_remote_addr, "0.0.0.0");
        assert_eq!(payload.header3_remote_addr, "0.0.0.0");
        assert_eq!(payload.block_remote_addr, "0.0.0.0");
        assert_eq!(payload.local_addr, "0.0.0.0");

        let report = PeerReport {
            peer: Peer {
                ns: None,
                local_addr: "10.0.0.2".into(),
                local_port: 3001,
                remote_addr: "fd00::beef".into(),
                remote_port: 3001,
                state_inbound: PeerState::Hot,
                state_outbound: PeerState::Hot,
                duplex: true,
                n2n_version: None,
                diffusion_mode: None,
                peer_sharing: None,
                peras_support: None,
                first_seen: None,
                last_signal: None,
                last_updated: Utc::now(),
            },
            direction: PeerDirection::Outbound,
            change_type: PeerEventChangeType::ColdWarm,
            state: "Hot".into(),
            at: Utc::now(),
            remote_port: 3001,
            event_role: EventRole::Temperature,
            node_generation: 1,
            session_id: None,
            close_reason: None,
            we_dialed: Some(true),
        };
        let body = PeerEventRequest::from_report(&report, &allow);
        assert_eq!(body.local_addr, "0.0.0.0");
        assert_eq!(body.remote_addr, "0.0.0.0");
        assert!(body.duplex);
        assert_eq!(body.we_dialed, Some(true));
        assert_eq!(body.direction, "outbound");
    }
}
