# Local metrics listener and peer view

Status: **Release 1** on `blockperf run` when `local_metrics_enabled` is
true. Local GETs are memory-only and never call the edge. Remote tip /
enrichment / publication polls are **optional and not wired yet** (see
`input/openblockperf-agent-briefing.md`, which supersedes a mandatory
300-slot client aggregate for Release 1).

Relevance scoring stays **local only** (not POSTed). Upstream relevance /
2nd–3rd analysis: extend blocksamples (`docs/backend-blocksample.md`).
Plan overview: `docs/peer-data-plan.md`.

## Goals

1. Report connection sessions to the backend (open / temperature / close /
   node_restart).
2. Give SPOs a local peer list of **useful open** sessions, not 2s HS flicker.
3. Enrich local rows with blocksample relevance over a fixed 30m window
   (local scoring; edge geo/ISP enrichment is a later release).
4. Expose Prometheus + JSON on a dedicated local port as an operator benefit
   while the client submits data.

## Release 1 local HTTP surface

| Setting | Default | Notes |
|---------|---------|--------|
| `local_metrics_enabled` | `false` | Opt-in on `blockperf run` |
| `local_metrics_bind` | `127.0.0.1` | Operator may set a LAN interface |
| `local_metrics_port` | `14041` | Avoid node `12798` and Prometheus `9090` |
| `client_edge_poll_interval_secs` | `300` | Clamped **≥ 60**; reserved for later edge **read** polls |

Listener is operator-trusted read-only. Never echo `api_key` or other secrets.

| Route | Release 1 behavior |
|-------|--------------------|
| `GET /health` | Liveness: `{"status":"ok"}` |
| `GET /metrics` | Prometheus `openblockperf_*` from local submit/queue/session state |
| `GET /api/v1/status` | Thin JSON mirroring upload counters, queues, sessions; `edge_reads` = `not_configured` |
| `GET /api/v1/peers` | Local useful open sessions (`?all=1` for all open). `source=local`, no enrichment |

```shell
curl -s http://127.0.0.1:14041/health | jq .
curl -s http://127.0.0.1:14041/metrics
curl -s http://127.0.0.1:14041/api/v1/status | jq .
curl -s http://127.0.0.1:14041/api/v1/peers | jq .
curl -s 'http://127.0.0.1:14041/api/v1/peers?all=1' | jq .
```

### Prometheus names (Release 1)

| Metric | Type | Labels |
|--------|------|--------|
| `openblockperf_up` | gauge | |
| `openblockperf_upload_total` | counter | `result=ok\|error\|timeout` |
| `openblockperf_queue_depth` | gauge | `kind=peerevent\|blocksample` |
| `openblockperf_last_upload_success_timestamp_seconds` | gauge | `0` if none yet |
| `openblockperf_sessions_open` | gauge | |
| `openblockperf_sessions_useful` | gauge | |
| `openblockperf_node_generation` | gauge | |

`queue_depth` kinds: peerevent = pending peer reports; blocksample = in-memory
sample groups not yet submitted or dropped.

### Export set (`GET /api/v1/peers`)

**Useful open sessions**: Hot on ig or outbound, or Warm held for
`peer_event_stable_seconds`. Rows include `session_id`, `node_generation`,
`we_dialed`, ig/outbound temperatures, HS options, `opened_at`, `last_signal`.

`?all=1` includes short HS that are not yet useful. **Do not** expose `duplex`.
Soft TTL (`peer_signal_ttl_seconds`, default 30m) closes stale open sessions.

Legacy path names `/peers` and `/peers/sessions` are retired.

## Cadence glossary (later releases)

Edge **read** pollers (tip, peers enrichment, published snapshots) are not part
of Release 1. When they land, use these names (do not say “backend refresh”
alone):

| Name | Who | What | Floor / target |
|------|-----|------|----------------|
| `client_edge_poll_interval` | Client | Client-scoped edge reads | ≥ 60s; default 300s |
| `edge_client_accept_interval` | Edge | Per key/route accept gap | 429 + Retry-After |
| `edge_backend_network_refresh` | Edge → backend | Shared tip | ~15s + jitter |
| `edge_backend_client_refresh` | Edge → backend | Client-scoped published reads | demand-driven, ~5m floor |
| publication cadence | Backend | Per-block / pool latest / rollups | measured; not a fixed 300-slot client aggregate |

Keep tip, latest-block publications, and long-range summaries independently
refreshable. Honor advertised refresh time, jitter, and Retry-After. Retain the
last valid snapshot on failed refresh. Empty stages expose zero samples and an
undefined percentile (shared agent briefing).

## Relevance window (local only)

* Sliding **30 minutes** (not configurable), for SPO / local JSON.
* **Do not** POST relevance snapshots (`docs/backend-peer-relevance.md` cancelled).
* Backend derives relevance from blocksamples joined to session intervals.

### Header / body scoring (local window)

| Signal | Rule | Points |
|--------|------|--------|
| Header announcer 1st | counted + scored | 10 |
| Header announcer 2nd | local score; also on blocksample submit | 5 |
| Header announcer 3rd | local score; also on blocksample submit | 3 |
| Body server (1st) | node usually logs only one successful fetch | 10 |

### Remote IPv4 vs IPv6

One session per connectionId. Do not merge IPv4 and IPv6 into one peer
on the client.

## Comparing to gLiveView

gLiveView support is an **explicit later integration** with its own field
mapping. Do not shape `/api/v1/status` or `/api/v1/peers` around gLiveView boxes.

## Edge / backend

Shared rollout brief: `input/openblockperf-agent-briefing.md`.  
Earlier edge sketch (partially superseded for aggregates):
`input/briefing-local-metrics-edge.md`.
