# Amaru log parsing

Companion to [haskell-log-parsing.md](haskell-log-parsing.md).
Field-complete blocksample steps land on target `amaru::blockperf`
(the client matches `fields.message`; older docs/fixtures may still say
`amaru::openblockperf`).

## Verdict (2026-12-21)

1. **Blocksamples: yes.** Four DEBUG steps on `amaru::blockperf`
   (`header.announced` → `block.requested` → `block.received` →
   `block.adopted`) fill a complete `BlockSampleGroup`. Join
   `tip.adopt.adopt_kind` when present for fork vs roll-forward.
2. **Peer events: parse current 10.11 traces.** Open on
   `manager.peer.handshake_completed`, temperature analogue from
   `local_use` (`none`/`maintenance` → Warm, `diffusion` → Hot), close
   on `connection_died_handled` / `child_died` / `disconnecting` /
   `mux.failed`, restart on `shutdown`. Handshake tokens use the same
   Haskell-style vocabulary as live sessions
   (`InitiatorOnlyDiffusionMode`, `PeerSharingEnabled`). `local_use` is
   not Haskell cold/warm/hot. Wizard default is Yes; No still submits
   samples.
3. **Operator must enable JSON + blockperf DEBUG**:
   `AMARU_LOG_JSON=true` and
   `AMARU_TRACE=error,amaru=info,amaru::blockperf=debug`.
   Doctor watches the startup `trace.filter` line (`var=AMARU_TRACE`).
4. **Node version:** prefer startup `build.version` / `run` lines (also
   merged into hourly host_/node_ stats). Fallback: Prometheus OTEL
   scrape (`ekg_url`, needs `AMARU_LOG_OTLP=true`), then MainPID
   `/proc/<pid>/exe --version`, then ExecStart on-disk `--version`.

Older INFO-only scrape notes below remain useful as a historical map of
message names; they are not a live product requirement until Amaru
peer emits are finalized.

## Log shape

Amaru lines are JSON (tracing-subscriber style), not cardano-tracer `ns`:

```json
{
  "timestamp": "2026-09-22T11:55:29.533558Z",
  "level": "INFO",
  "target": "amaru::protocols",
  "fields": {
    "message": "manager.peer.handshake_completed",
    "conn_id": 0,
    "peer": "203.0.113.50:3001",
    "advertisable": false,
    "full_duplex": true,
    "full_duplex_capable": true,
    "message_type": "HandshakeComplete"
  }
}
```

Match key is `fields.message` (plus sometimes `target`).
Timestamp field is `timestamp`, not `at`.
Peer is a single `"addr:port"` string (IPv4 in this sample).

---

## Counts from the sample log (peer-ish)

| `fields.message` | Count | Notes |
|------------------|------:|-------|
| `manager.peer.handshake_completed` | 52 | best **session open** |
| `manager.peer.local_use_applied` | 53 | use / temperature |
| `manager.peer.connection_died_handled` | 45 | best **session close** |
| `connection.child_died` | 23 | often precedes died_handled; sometimes alone |
| `manager.peer.connect` | 3 | we tried outbound dial |
| `manager.peer.connected` | 2 | outbound TCP up (both later HS) |
| `manager.peer.set_local_use` | 4 | intent; applied may follow |
| `peer_selection.peer.demoted` | 1 | churn demote |
| `manager.listen.started` | 1 | listen up after start |
| `peer_selection.connect_initial` | 1 | diffusion start |
| `tip.adopt` | 1017 | adopt only; no peer on line |

Of 52 handshakes: **2** had prior `manager.peer.connected` on the same
`conn_id` (we-dialed). **50** opened at handshake without a connected
line (mostly inbound / they-dialed). `connection_died_handled.role`:
44× `responder`, 1× `initiator`.

`local_use` values seen: `none` (50), `diffusion`/`Diffusion` (3+3),
`Maintenance` (1).

---

## Proposed peer mapping (v0)

Align to session roles in [peers.md](peers.md): `open` / `temperature` /
`close` / `node_restart`.

### Session identity

| Concern | Amaru | Client mapping |
|---------|-------|----------------|
| Session key | `conn_id` (monotonic int) | Prefer `conn_id` as primary key while open. Also keep `peer` addr+port. |
| Remote | `fields.peer` | Split `host:port` (bracket IPv6 later). Ephemeral remote port → submit `0` like Haskell. |
| Local | only `listen_addr` on `manager.listen.started` (stock Amaru default `0.0.0.0:3000`; sample log used `:5001`) | Cache listen addr/port at start; use as `local_*` on every session. Missing → `0.0.0.0` / configured `local_port`. |
| Direction | `role` on died_handled; prior `manager.peer.connect` | `initiator` or saw `connect`/`connected` → outbound / `we_dialed=true`. Else inbound / unknown until evidence. |
| HS options | not on `handshake_completed` | `n2n_version` / `peer_sharing` / `peras_support` stay null in v0. Ignore `connection.handshake_query_reply` (no `conn_id` / peer; same as ignoring Haskell HandshakeQuery). |
| Duplex flags | `full_duplex`, `advertisable` | Log locally if useful. **Do not** submit duplex fields (same rule as Haskell). |

### Open

| Amaru `fields.message` | Role |
|------------------------|------|
| `manager.peer.handshake_completed` | **Session open** (Haskell HandshakeSuccess) |

Optional enrich (not required to open):

- `manager.peer.connect` / `manager.peer.connected` → mark `we_dialed` early
- `peer_selection.peer.added` / `resolved` → candidate bookkeeping only

### Temperature (Amaru `local_use` ≈ Hot/Warm)

Haskell Warm/Hot does not appear as words. Closest signal is
`manager.peer.set_local_use` / `manager.peer.local_use_applied`:

| `local_use` | Treat as | change_type (outbound track) |
|-------------|----------|------------------------------|
| `none` | connected, not diffusion-Hot (Warm-ish / idle) | after open: stay Warm or no temperature submit until Diffusion |
| `Diffusion` / `diffusion` | **Hot** (chainsync / diffusion active) | `warm_to_hot` |
| `Maintenance` | demoted from diffusion (Warm) | `hot_to_warm` |

Also:

| Amaru message | Role |
|---------------|------|
| `peer_selection.peer.demoted` (`reason=churn`) | temperature down; often followed by `Maintenance` then die |
| `chainsync.initialized` | confirms diffusion path on that `conn_id` (optional Hot confirm) |

v0 can drive temperature from **`local_use_applied` only** (applied is truth;
`set_local_use` is intent). Case-normalize `diffusion`/`Diffusion`.

### Close

| Amaru message | Role |
|---------------|------|
| `manager.peer.connection_died_handled` | **Preferred close** (`outcome=peer_removed` in sample). Map `role` to direction. `close_reason` ≈ mux / demoted depending on prior demote vs sudden mux. |
| `connection.child_died` | Close if no died_handled for that `conn_id` within a short window; else ignore duplicate. `child=Handshake` without prior HS → never opened (skip or count as failed attempt, no open submit). |
| `mux.failed` | ERROR; evidence for unexpected close. Prefer died_handled for submit. |

### Node restart / generation

| Amaru message | Role |
|---------------|------|
| `build.version` or `peer_selection.connect_initial` | start of node generation (marker for replay) |
| `manager.listen.started` | listen up; good debounce companion |
| (stop) | **gap in this INFO sample** – no clean Server.Stopped equivalent spotted yet. Process death / missing lines may leave sessions open until TTL. |

Replay marker candidate: `"message":"peer_selection.connect_initial"` or
`"message":"build.version"`.

---

## Example lifecycles (from keywords + counts)

### We-dialed diffusion peer (conn_id 0 / 1)

1. `peer_selection.peer.resolved` / `added`
2. `manager.peer.connect`
3. `manager.peer.connected` (`conn_id`)
4. `manager.peer.handshake_completed` → **open**
5. `local_use` Diffusion → **Hot**
6. `chainsync.initialized` / `intersect_found`
7. later: `peer_selection.peer.demoted` → Maintenance → `connection_died_handled` (`role=initiator`) → **close**

### They-dialed / idle after HS (most of the 50)

1. `manager.peer.handshake_completed` (often ephemeral remote port) → **open**
2. `local_use_applied` with `none` → not useful / not Hot
3. `connection_died_handled` (`role=responder`) → **close**

### HS never completed

`connection.child_died` with `child=Handshake` and no prior
`handshake_completed` for that `conn_id` → **no session** (do not invent open).

---

## Remaining gaps vs Haskell peer parser

1. Temperature vocabulary is still `local_use`, mapped onto Warm/Hot.
2. Session keying uses addr:port (not `conn_id` as primary FSM key).
3. `remote_use` / `disconnecting` are not required for v0 submit.
4. `tip.adopt` is fork hint only; blocksample deltas come from
   `amaru::openblockperf` DEBUG steps, not from tip.adopt alone.

---

## Implementation

Production path is the Rust client (`src/amaru.rs`, `AmaruPeerBridge`).
Archived Python reference: `archive/python/src/openblockperf/amaru.py`.

* Parse `fields.message` → blocksample events + peer bridge
* Route when `node_kind` is `amaru` or `auto` (auto: `fields.message`, no `ns`)
* `PeerTracker.set_outbound_temperature` / `close_connection` for Amaru
  temperature / close without inventing Haskell PeerEvents

Config:

```json
{
  "node_kind": "amaru",
  "tracer_log_file": null,
  "node_unit_name": "amaru.service",
  "local_port": 3000,
  "sync_check_enabled": false
}
```

Or run `blockperf-install-amaru.sh` (see [blockperf-install-amaru.md](blockperf-install-amaru.md)).
`node_kind` default is `auto`. Stock Amaru listen is `AMARU_LISTEN_ADDRESS`
default `0.0.0.0:3000`. For logfile mode set `node_unit_name` to `""`
(Amaru lines have no `host` field). EKG sync gate is Haskell-oriented;
disable until Amaru has an equivalent. JSON journal lines need
`AMARU_LOG_JSON=true`.

## Live / catch-up behaviour

Amaru emits openblockperf steps during catch-up and while live. With
`sync_check_enabled: false` (installer default) the collector processes lines
from connect time. There is no Amaru EKG gate in the client today. If the
client starts after tip, it only sees new lines (`journalctl --since now` or
file EOF tail).

Required visibility:

```shell
AMARU_LOG_JSON=true
AMARU_TRACE=error,amaru=info,amaru::blockperf=debug
```

Keep peer/session targets at least at INFO so handshake / `local_use` / die
lines remain. Fixtures: `testdata/amaru/` (sanitized peers).

## Blocksamples

Require `amaru::blockperf=debug` (JSON / journal; target `amaru::blockperf`).
Map into the same
`BlockSampleEvent` types as Haskell:

| Amaru `fields.message` | → client event |
|------------------------|----------------|
| `header.announced` | `DownloadedHeaderEvent` (`peer`, `rank`, `slot`, `block_height`) |
| `block.requested` | one `SendFetchRequestEvent` per entry in `peers` |
| `block.received` | `CompletedBlockFetchEvent` (`peer`, `size`, prefer first / rank=1) |
| `block.adopted` | `AddedToCurrentChainEvent` (or `SwitchedToAFork` if earlier `tip.adopt` said `fork_switch`) |

Golden fixture: `testdata/amaru/blocksample_86202e50.json`.

Code: `src/amaru.rs`. Desired single-line `obpf.blocksample` catalogue
remains optional: [obpf-amaru-signals.md](obpf-amaru-signals.md).

## Transports (Phase 3)

| Source | Config | CI evidence |
|--------|--------|-------------|
| journal | `tracer_log_file` unset, `node_unit_name=amaru.service` | staging/relay (shared parse path) |
| file | `tracer_log_file=/path/to.json`, `node_unit_name=""` | `matrix_amaru_file_blocksample_and_peer` |

Fixture revision: Amaru #1683 DEBUG shape under `testdata/amaru/` (RFC5737
peers). See [acceptance-evidence.md](acceptance-evidence.md).