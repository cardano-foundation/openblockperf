//! Integration tests: mock HTTP backend, Phase 2 soak, Phase 3 matrix (file).

#[cfg(test)]
mod tests {
    use crate::apiclient::ApiClient;
    use crate::app::{Blockperf, CLIENT_VERSION};
    use crate::blocksample::BlockSample;
    use crate::config::AppSettings;
    use crate::ekg::EkgClient;
    use crate::load_testdata_json;
    use crate::sysstats::{HostStatsSubmitBody, NodeStatsSubmitBody};
    use chrono::{TimeZone, Utc};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    use wiremock::matchers::{method, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn mock_edge() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/clientinfo$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/blocksample$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/peerevent$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/nodestats$"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "status": "queued"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/hoststats$"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "status": "queued"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/hostbench$"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "status": "queued"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/registration/ip/proof$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "token": "proof-token",
                "ip": "203.0.113.10"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/registration/ip$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": "registered",
                "apikey": "issued-key",
                "ipaddress": "203.0.113.10"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/registration/calidus/challenge$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "challenge": "aabbccddeeff00112233445566778899"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/registration/calidus/submit$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "apikey": "calidus-key"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/registration/web-access-token$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "token": "web-token-once",
                "expires_at": "2099-01-01T00:00:00Z"
            })))
            .mount(&server)
            .await;
        server
    }

    fn settings_for(base: &str) -> AppSettings {
        AppSettings {
            api_url: Some(base.trim_end_matches('/').to_string()),
            api_key: Some("test-key".into()),
            sync_check_enabled: false,
            node_name: "phase2-test".into(),
            min_age: 0,
            block_sample_check_interval: 1,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn mock_clientinfo_and_blocksample_post() {
        let server = mock_edge().await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let mut settings = settings_for(&base);
        settings.obfuscate_internal_ips = vec!["203.0.113.99".into()];

        let mut api = ApiClient::new(settings.clone(), true).await.unwrap();
        api.submit_clientinfo("10.1.2", CLIENT_VERSION)
            .await
            .unwrap();

        let sample = BlockSample {
            block_hash: "abc".into(),
            block_number: 1,
            block_size: 10,
            block_g: 0.1,
            slot: 1,
            slot_time: "2026-01-01T00:00:00Z".into(),
            header_remote_addr: "10.0.0.1".into(),
            header_remote_port: 3001,
            header2_remote_addr: "203.0.113.99".into(),
            header2_remote_port: 3001,
            header3_remote_addr: "8.8.8.8".into(),
            header3_remote_port: 3001,
            header_delta: 1,
            block_remote_addr: "192.168.1.2".into(),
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
        // submit_blocksample obfuscates internally
        api.submit_blocksample(&sample).await.unwrap();
        // public remaining field unchanged before submit clone
        assert_eq!(sample.header3_remote_addr, "8.8.8.8");

        let received = server.received_requests().await.unwrap();
        assert!(
            received
                .iter()
                .any(|r| r.url.path().ends_with("/submit/clientinfo")),
            "expected clientinfo POST"
        );
        let block_req = received
            .iter()
            .find(|r| r.url.path().ends_with("/submit/blocksample"))
            .expect("blocksample POST");
        let body: serde_json::Value = serde_json::from_slice(&block_req.body).unwrap();
        assert_eq!(body["header_remote_addr"], "0.0.0.0");
        assert_eq!(body["header2_remote_addr"], "0.0.0.0");
        assert_eq!(body["block_remote_addr"], "0.0.0.0");
        assert_eq!(body["local_addr"], "0.0.0.0");
        assert_eq!(body["header3_remote_addr"], "8.8.8.8");
    }

    #[tokio::test]
    async fn mock_nodestats_and_hoststats_post() {
        let server = mock_edge().await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let mut settings = settings_for(&base);
        settings.node_name = "cn011".into();

        let mut api = ApiClient::new(settings, true).await.unwrap();
        let at = Utc.with_ymd_and_hms(2026, 12, 2, 15, 44, 0).unwrap();
        let node = NodeStatsSubmitBody {
            at: at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            node_name: "cn011".into(),
            network: "mainnet".into(),
            node_kind: "haskell".into(),
            node_version: "11.1.3 (938cba990357ae7c4b7f95c8f75dd9d31174bbeb)".into(),
            pid: Some(1477),
            rss_bytes: Some(5_372_567_552),
            vsz_bytes: None,
            threads: Some(27),
            uptime_seconds: Some(314_756),
            listen_endpoints: vec![crate::listen::ListenEndpoint {
                addr: "0.0.0.0".into(),
                port: 3001,
            }],
            listen_source: "cmdline".into(),
        };
        let host = HostStatsSubmitBody {
            at: at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            node_name: "cn011".into(),
            network: "mainnet".into(),
            arch: "x86_64".into(),
            os: "linux".into(),
            cpu_cores: 8,
            mem_total_bytes: Some(8_453_619_712),
            mem_available_bytes: Some(2_414_870_528),
            mem_free_bytes: None,
            swap_total_bytes: None,
            swap_free_bytes: None,
            disk_path: "/".into(),
            disk_total_bytes: Some(64_424_509_440),
            disk_available_bytes: Some(23_622_320_128),
        };

        api.submit_nodestats(&node).await.unwrap();
        api.submit_hoststats(&host).await.unwrap();

        let received = server.received_requests().await.unwrap();
        let node_req = received
            .iter()
            .find(|r| r.url.path().ends_with("/submit/nodestats"))
            .expect("nodestats POST");
        assert_eq!(
            node_req
                .headers
                .get("x-api-key")
                .map(|v| v.to_str().unwrap()),
            Some("test-key")
        );
        assert_eq!(
            node_req
                .headers
                .get("x-hostname")
                .map(|v| v.to_str().unwrap()),
            Some("cn011")
        );
        let node_body: serde_json::Value = serde_json::from_slice(&node_req.body).unwrap();
        assert_eq!(node_body["network"], "mainnet");
        assert_eq!(node_body["rss_bytes"], 5_372_567_552_u64);
        assert!(node_body.get("listen_addrs").is_none());

        let host_req = received
            .iter()
            .find(|r| r.url.path().ends_with("/submit/hoststats"))
            .expect("hoststats POST");
        let host_body: serde_json::Value = serde_json::from_slice(&host_req.body).unwrap();
        assert_eq!(host_body["cpu_cores"], 8);
        assert_eq!(host_body["disk_path"], "/");
        assert!(host_body.get("startup_host").is_none());
    }

    fn sample_bench() -> crate::host_bench::HostBenchResult {
        let mut r = crate::host_bench::HostBenchResult {
            bench_version: 1,
            client_version: CLIENT_VERSION.to_string(),
            at: "2026-12-22T08:00:00.000Z".into(),
            duration_ms: 1200,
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
            disk_file_bytes: crate::host_bench::DISK_FILE_BYTES,
            score_sha256: String::new(),
            submitted: false,
        };
        r.score_sha256 = r.compute_hash();
        r
    }

    #[tokio::test]
    async fn mock_hostbench_post() {
        let server = mock_edge().await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let mut settings = settings_for(&base);
        settings.node_name = "cn011".into();
        settings.features.host_bench = true;

        let mut api = ApiClient::new(settings.clone(), true).await.unwrap();
        let bench = sample_bench();
        api.submit_hostbench(&bench).await.unwrap();

        let received = server.received_requests().await.unwrap();
        let req = received
            .iter()
            .find(|r| r.url.path().ends_with("/submit/hostbench"))
            .expect("hostbench POST");
        assert_eq!(
            req.headers.get("x-api-key").map(|v| v.to_str().unwrap()),
            Some("test-key")
        );
        assert_eq!(
            req.headers.get("x-hostname").map(|v| v.to_str().unwrap()),
            Some("cn011")
        );
        let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap();
        assert_eq!(body["bench_version"], 1);
        assert_eq!(body["disk_file_bytes"], 30720);
        assert!(body.get("submitted").is_none());
        assert!(body.get("score_sha256").is_none());
    }

    #[tokio::test]
    async fn hostbench_404_keeps_sidecar_unsubmitted() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_regex(r".*/submit/hostbench$"))
            .respond_with(ResponseTemplate::new(404).set_body_string("missing"))
            .mount(&server)
            .await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let mut settings = settings_for(&base);
        settings.features.host_bench = true;
        settings.api_request_retries = 0;

        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join("host-bench.json");
        crate::host_bench::write_sidecar(&sidecar, &sample_bench()).unwrap();
        let ok = crate::host_bench::submit_pending_bench(&settings, &sidecar)
            .await
            .unwrap();
        assert!(!ok);
        let loaded = crate::host_bench::load_sidecar(&sidecar).unwrap().unwrap();
        assert!(!loaded.submitted);
    }

    #[tokio::test]
    async fn mock_register_ip_and_calidus() {
        let server = mock_edge().await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let settings = settings_for(&base);
        let mut api = ApiClient::new(settings, false).await.unwrap();

        let (reg, proofs, _legacy) = api.register_ip(false, false).await.unwrap();
        assert_eq!(reg.apikey.as_deref(), Some("issued-key"));
        assert!(!proofs.is_empty() || reg.apikey.is_some());

        let challenge = api
            .request_calidus_challenge("pool1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq")
            .await
            .unwrap();
        assert_eq!(challenge, "aabbccddeeff00112233445566778899");
        let key = api
            .submit_calidus(
                "pool1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq",
                "00",
            )
            .await
            .unwrap();
        assert_eq!(key, "calidus-key");
    }

    #[tokio::test]
    async fn mock_web_access_token() {
        let server = mock_edge().await;
        let base = format!("{}/mainnet/api/v0/", server.uri());
        let mut api = ApiClient::new(settings_for(&base), false).await.unwrap();
        let resp = api.request_web_access_token().await.unwrap();
        assert_eq!(resp.token, "web-token-once");
        assert_eq!(resp.expires_at.as_deref(), Some("2099-01-01T00:00:00Z"));
    }

    #[tokio::test]
    async fn ekg_sync_and_version_from_mock() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"
cardano_node_metrics_blockReplayProgress_real 100.0
cardano_node_metrics_cardano_version_major_int 10
cardano_node_metrics_cardano_version_minor_int 1
cardano_node_metrics_cardano_version_patch_int 2
"#,
            ))
            .mount(&server)
            .await;
        let ekg = EkgClient::new(format!("{}/metrics", server.uri())).unwrap();
        assert!(ekg.is_synced(99.9).await.unwrap());
        assert_eq!(ekg.get_node_version().await.unwrap(), "10.1.2");
    }

    #[tokio::test]
    async fn sustained_collection_after_clientinfo() {
        let server = mock_edge().await;
        Mock::given(method("GET"))
            .and(path_regex(r".*/metrics$"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"
cardano_node_metrics_blockReplayProgress_real 100.0
cardano_node_metrics_cardano_version_major_int 10
cardano_node_metrics_cardano_version_minor_int 0
cardano_node_metrics_cardano_version_patch_int 0
"#,
            ))
            .mount(&server)
            .await;

        let base = format!("{}/mainnet/api/v0/", server.uri());
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("node.json");
        tokio::fs::write(&log_path, b"").await.unwrap();

        let mut settings = settings_for(&base);
        settings.tracer_log_file = Some(log_path.clone());
        settings.logfile_host_filter = String::new();
        settings.sync_check_enabled = false;
        settings.ekg_url = format!("{}/metrics", server.uri());
        settings.min_age = 0;
        settings.block_sample_check_interval = 1;

        let cancel = CancellationToken::new();
        let cancel_run = cancel.clone();
        let handle =
            tokio::spawn(
                async move { Blockperf::new(settings).start_with_cancel(cancel_run).await },
            );

        // Wait for clientinfo to land, then append a line and confirm collectors
        // stay up (clientinfo success must not abort the JoinSet).
        let mut saw_clientinfo = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let received = server.received_requests().await.unwrap();
            if received
                .iter()
                .any(|r| r.url.path().ends_with("/submit/clientinfo"))
            {
                saw_clientinfo = true;
                break;
            }
        }
        assert!(saw_clientinfo, "clientinfo should have been posted");

        let line = r#"{"at":"2026-01-01T00:00:00Z","ns":"Net.Server.Remote.Started","data":{"kind":"test"},"host":"t"}"#;
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&log_path)
            .await
            .unwrap();
        f.write_all(line.as_bytes()).await.unwrap();
        f.write_all(b"\n").await.unwrap();
        drop(f);

        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(
            !handle.is_finished(),
            "collector must stay up after clientinfo"
        );

        cancel.cancel();
        let result = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("shutdown timeout")
            .expect("join");
        assert!(result.is_ok(), "clean shutdown: {result:?}");
    }

    async fn wait_for_path(server: &MockServer, suffix: &str, attempts: u32) -> bool {
        for _ in 0..attempts {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let received = server.received_requests().await.unwrap();
            if received.iter().any(|r| r.url.path().ends_with(suffix)) {
                return true;
            }
        }
        false
    }

    async fn append_lines(path: &std::path::Path, lines: &str) {
        use tokio::io::AsyncWriteExt;
        let mut f = tokio::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .await
            .unwrap();
        f.write_all(lines.as_bytes()).await.unwrap();
        if !lines.ends_with('\n') {
            f.write_all(b"\n").await.unwrap();
        }
        f.flush().await.unwrap();
    }

    #[tokio::test]
    async fn matrix_haskell_file_blocksample_and_peer() {
        let server = mock_edge().await;
        Mock::given(method("GET"))
            .and(path_regex(r".*/metrics$"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "cardano_node_metrics_blockReplayProgress_real 100.0\n\
                 cardano_node_metrics_cardano_version_major_int 10\n\
                 cardano_node_metrics_cardano_version_minor_int 0\n\
                 cardano_node_metrics_cardano_version_patch_int 0\n",
            ))
            .mount(&server)
            .await;

        let base = format!("{}/mainnet/api/v0/", server.uri());
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("haskell.json");
        tokio::fs::write(&log_path, b"").await.unwrap();

        let mut settings = settings_for(&base);
        settings.node_kind = "haskell".into();
        settings.tracer_log_file = Some(log_path.clone());
        settings.logfile_host_filter = String::new();
        settings.ekg_url = format!("{}/metrics", server.uri());
        settings.local_addr = "198.51.100.10".into();
        settings.local_port = 3001;

        let cancel = CancellationToken::new();
        let cancel_run = cancel.clone();
        let handle =
            tokio::spawn(
                async move { Blockperf::new(settings).start_with_cancel(cancel_run).await },
            );

        assert!(wait_for_path(&server, "/submit/clientinfo", 40).await);

        let ndjson = std::fs::read_to_string(
            crate::testdata_dir().join("events/phase3_haskell_aligned.ndjson"),
        )
        .unwrap();
        append_lines(&log_path, &ndjson).await;

        assert!(
            wait_for_path(&server, "/submit/blocksample", 40).await,
            "Haskell+file should submit blocksample"
        );
        assert!(
            wait_for_path(&server, "/submit/peerevent", 40).await,
            "Haskell+file should submit peerevent from handshake"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("shutdown")
            .expect("join");
    }

    #[tokio::test]
    async fn matrix_amaru_file_blocksample_and_peer() {
        let server = mock_edge().await;
        Mock::given(method("GET"))
            .and(path_regex(r".*/metrics$"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("cardano_node_metrics_blockReplayProgress_real 100.0\n"),
            )
            .mount(&server)
            .await;

        let base = format!("{}/mainnet/api/v0/", server.uri());
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("amaru.json");
        tokio::fs::write(&log_path, b"").await.unwrap();

        let mut settings = settings_for(&base);
        settings.node_kind = "amaru".into();
        settings.tracer_log_file = Some(log_path.clone());
        settings.logfile_host_filter = String::new();
        settings.ekg_url = format!("{}/metrics", server.uri());
        settings.local_addr = "0.0.0.0".into();
        settings.local_port = 3000;

        let cancel = CancellationToken::new();
        let cancel_run = cancel.clone();
        let handle =
            tokio::spawn(
                async move { Blockperf::new(settings).start_with_cancel(cancel_run).await },
            );

        assert!(wait_for_path(&server, "/submit/clientinfo", 40).await);

        let blocks = load_testdata_json("amaru/blocksample_86202e50.json").unwrap();
        let peers = load_testdata_json("amaru/peer_session.json").unwrap();
        let mut out = String::new();
        for line in blocks.as_array().unwrap() {
            out.push_str(&serde_json::to_string(line).unwrap());
            out.push('\n');
        }
        for line in peers.as_array().unwrap() {
            out.push_str(&serde_json::to_string(line).unwrap());
            out.push('\n');
        }
        append_lines(&log_path, &out).await;

        assert!(
            wait_for_path(&server, "/submit/blocksample", 50).await,
            "Amaru+file should submit blocksample"
        );
        assert!(
            wait_for_path(&server, "/submit/peerevent", 50).await,
            "Amaru+file should submit peerevent from peer bridge"
        );

        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("shutdown")
            .expect("join");
    }

    #[tokio::test]
    async fn amaru_fixture_produces_complete_sample_shape() {
        // Known input → expected sample fields (privacy applied at HTTP layer separately).
        let lines = load_testdata_json("amaru/blocksample_86202e50.json").unwrap();
        let arr = lines.as_array().unwrap();
        let mut forks = std::collections::HashSet::new();
        let mut group: Option<crate::blocksample::BlockSampleGroup> = None;
        let settings = AppSettings::default();
        for line in arr {
            if let Ok(Some(events)) =
                crate::amaru::parse_amaru_events(line, "0.0.0.0", 3000, &mut forks)
            {
                for ev in events {
                    match &ev {
                        crate::events::ParsedEvent::DownloadedHeader(e) => {
                            let g = group.get_or_insert_with(|| {
                                crate::blocksample::BlockSampleGroup::new(
                                    e.block_hash.clone(),
                                    settings.clone(),
                                )
                            });
                            let _ = g.add_parsed(ev.clone());
                        }
                        crate::events::ParsedEvent::SendFetchRequest(_)
                        | crate::events::ParsedEvent::CompletedBlockFetch(_)
                        | crate::events::ParsedEvent::ChainAdopt(_) => {
                            if let Some(g) = group.as_mut() {
                                let _ = g.add_parsed(ev.clone());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let g = group.expect("group");
        assert!(g.is_complete());
        let sample = g.get_sample().expect("sample");
        assert_eq!(sample.header_remote_addr, "203.0.113.10");
        assert_eq!(sample.block_remote_addr, "203.0.113.20");
        let _ = Arc::new(sample);
    }
}
