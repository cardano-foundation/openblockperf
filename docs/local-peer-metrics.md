# Local metrics listener and peer view (design)

Status: **design locked**. Optional local HTTP listener on `blockperf run`
(`local_metrics_*`) serves `/health`, `/metrics` (`openblockperf_up`),
thin `/api/v1/status`, and `/api/v1/peers` (503 until snapshots are wired).
`client_edge_poll_interval_secs` is clamped (≥ 60, default 300). Edge poll +
enrichment follow `input/briefing-local-metrics-edge.md`.

Relevance scoring stays **local only** (not POSTed). Upstream relevance /
2nd–3rd analysis: extend blocksamples (`docs/backend-blocksample.md`).
Plan overview: `docs/peer-data-plan.md`.

## Goals

1. Report connection sessions to the backend (open / temperature / close /
   node_restart).
2. Give SPOs a local peer list of **useful open** sessions, not 2s HS flicker.
3. Enrich local rows with blocksample relevance over a fixed 30m window.
4. Optionally expose Prometheus + JSON on a dedicated local port.
5. Serve edge-enriched peer rows (geo / ISO country / ISP) from **in-memory
   snapshots** only. Local HTTP GETs never call the edge or backend.

## Cadence glossary (canonical names)

Do **not** say “backend refresh” alone. Use these names in config, logs,
client, edge, and backend briefings:

| Name | Who | What | Floor | Default / target |
|------|-----|------|-------|------------------|
| `client_edge_poll_interval` | Client | How often the client asks the edge for **client-scoped** cached data (peers enrichment, propagation window, status bits that need edge) | hardcoded **≥ 60s** | **300s (5m)** configurable as `client_edge_poll_interval_secs` |
| `edge_client_accept_interval` | Edge | Per API key, per endpoint: minimum gap before another accepted poll; else **HTTP 429** + **Retry-After** | recommend **60s** | advertise `next_poll_after` |
| `edge_backend_network_refresh` | Edge → backend | Network-wide values (e.g. shared tip) | n/a | **~15s** (+ jitter); one shared cache for all clients |
| `edge_backend_client_refresh` | Edge → backend | Client-scoped enrichment / published aggregates | **≤ once per ~5m** per client identity + network | **on-demand only** while that client keeps polling; further hits served from edge cache |
| `backend_publish_window` | Backend | Materialize/publish client-scoped aggregates | n/a | **every 300 slots (~5m)**; window bounds + late-report grace (propose **60s** after window end) |

### Independence rules

- Local Prometheus scrapes (`GET /metrics`) are independent of edge polling.
- Edge cache miss for a **published** client aggregate may load the last
  published result; **must never trigger aggregation**.
- Keep serving the previous published window until the next is published.
- Network tip path must not piggyback on client-scoped peer enrichment polls.
- Client hardcoded floor is defense in depth only; the edge is the trust
  boundary for cadence abuse.

## Locked decisions

### Export set (`GET /api/v1/peers`)

Operator-facing export is **useful open sessions**:
Hot on ig or outbound, or Warm held for `peer_event_stable_seconds`.
Each row includes `session_id`, `node_generation`, `we_dialed`, ig/outbound
temperatures, HS options, `opened_at`, `last_signal`, plus optional
enrichment from the last valid edge snapshot: geo, ISO country code, ISP
name.

`GET /api/v1/peers?all=1` includes all currently open sessions (short HS
too). Header/body **client** IPs that were only in `relevance_orphans`
become useful outbound sessions (`we_dialed`, `outbound_temperature=Hot`).

**Do not** expose a `duplex` field. Soft TTL (`peer_signal_ttl_seconds`,
default 30m) closes stale open sessions when leave lines are missing.

Legacy path names `/peers` and `/peers/sessions` are retired in favour of
`/api/v1/peers`.

### Local HTTP endpoint

| Setting | Default | Notes |
|---------|---------|--------|
| `local_metrics_enabled` | `false` | Opt-in on `blockperf run` |
| `local_metrics_bind` | `127.0.0.1` | Operator may set a LAN interface |
| `local_metrics_port` | `14041` | Avoid node `12798` and Prometheus `9090` |
| `client_edge_poll_interval_secs` | `300` | Clamped to **≥ 60**; background edge poll only |

Listener is operator-trusted read-only. Never echo `api_key` or other secrets.
LAN bind is allowed; treat the host network as trusted.

| Route | Intent |
|-------|--------|
| `GET /health` | Pure liveness of the local listener / process; no edge I/O |
| `GET /metrics` | Prometheus exposition; stable `openblockperf_*` names; bounded labels |
| `GET /api/v1/status` | Thin health/status JSON from memory (upload outcomes, queue depth, last successful edge poll timestamps by data class, tip snapshot age, last aggregate `window_end` + `sample_count`, refresh failure flags). Fields that need edge data report unavailable before the first successful fetch |
| `GET /api/v1/peers` | Structured operator view: useful open sessions + last valid enrichment snapshot |

```bash
# health
curl -s http://127.0.0.1:14041/health
curl -s http://127.0.0.1:14041/health | jq .

# metrics
curl -s http://127.0.0.1:14041/metrics

# thin status (memory only)
curl -s http://127.0.0.1:14041/api/v1/status | jq .

# peers (useful open + enrichment when snapshot present)
curl -s http://127.0.0.1:14041/api/v1/peers | jq .
curl -s 'http://127.0.0.1:14041/api/v1/peers?all=1' | jq .
```

### Relevance window (local only)

* Sliding **30 minutes** (not configurable), for SPO / local JSON.
* **Do not** POST relevance snapshots. That endpoint plan is cancelled
  (`docs/backend-peer-relevance.md`).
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

## Prometheus (v1)

Local counters/gauges only (no high-cardinality peer labels on scrape):

* Upload outcomes with bounded labels (e.g. `result=ok|error|timeout`)
* Queue depth
* Age / timestamp of last successful edge poll, split by data class
  (`network` vs `client_scoped`) when both exist
* Last published aggregate `window_end` and `sample_count`

Session gauges (when peers land): `openblockperf_sessions_open`,
`openblockperf_sessions_useful`, `openblockperf_node_generation`,
`openblockperf_session_temperature{track,state}`,
`openblockperf_sessions_closed{reason}`.

Not `in_hot_live` named like the node.

## Comparing to gLiveView

gLiveView support is an **explicit later integration** with its own field
mapping. We do **not** aim to match gLiveView Warm/Hot or Bi-Dir boxes in
`/api/v1/status` or `/api/v1/peers`.

Use `/api/v1/peers` plus `last_signal` and local relevance for “who is
useful”. Use backend sessions for replay and signs of life.

## Edge / backend

Full edge accept intervals, cache keys, tip vs client-scoped refresh,
published aggregates, and peer enrichment fields:
[`../input/briefing-local-metrics-edge.md`](../input/briefing-local-metrics-edge.md).
