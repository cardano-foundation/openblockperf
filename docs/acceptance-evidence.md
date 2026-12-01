# Acceptance evidence (Rust cutover)

**Client version under test:** `3.0.0` (`blockperf version`).

Evidence classes: **fixture** (in-repo `cargo test`), **disposable-host**
(installer smoke / local binary), **staging/relay** (operator with real access).

| Check | Result | Class | Notes |
|-------|--------|-------|-------|
| Haskell + journal | unverified (path shared) | staging/relay | Run `blockperf doctor` with journal `node_unit_name`; record window. |
| Haskell + file | pass | fixture | Matrix E2E + `doctor::doctor_haskell_aligned_file_complete_sample`. |
| Amaru + journal | unverified (path shared) | staging/relay | Doctor with `AMARU_LOG_JSON=true` and `AMARU_TRACE` including `amaru::openblockperf=debug`. Blocksample path only; peer_signals wait on Amaru (`TODO(amaru-peers)`). |
| Amaru + file | pass | fixture | Matrix E2E + `doctor::doctor_amaru_file_block_and_peer`. |
| Doctor quiet readable | pass | fixture | Insufficient evidence, not config error. |
| Doctor unreadable source | pass | fixture | Config error + next action. |
| Doctor shared tracer filter | pass | fixture | `logfile_host_filter` keeps matching host only. |
| Doctor logs without propagation | pass | fixture | Format ok; propagation_signals insufficient evidence. |
| Log transport selection | pass | fixture | `make_log_reader_*`; empty filter accepts all. |
| Config axes + legacy migrate | pass | fixture | `logfile_host_filter` / `node_systemd_unit` load + migrate. |
| Sustained collection after clientinfo | pass | fixture | wiremock + file tail. |
| Outbound privacy | pass | fixture | Unit + mock post obfuscation. |
| register-ip / register-calidus | pass (partial) | fixture | wiremock; staging dual-stack / on-chain: operator. |
| `blockperf update` local artifact + `.prev` | pass | fixture | `update_cmd::update_from_local_artifact_with_rollback_file`. |
| Update provenance gate | pass | fixture | Local/external needs `--allow-replace-local`. |
| Legacy upgrade + rollback | pass (partial) | disposable | Installer smoke; Bash `--update` delegates to CLI. |
| Optional update timer | documented | disposable | `contrib/systemd/openblockperf-update.*` disabled by default. |
| Install from x86_64 / aarch64 release artifacts | unverified | release dry-run | Phase 5 validates GitHub download against `release.yml` artifacts. |

## Real-relay doctor checklist (phases 1–3 gate)

Before switching the default installation path to CLI-driven init, record
operator observations locally (not in this file). Keep hostnames, IPs,
SSH, unit paths, and intermediate logs out of the shipped tree.

| Relay | Source | doctor source_access | format / node | complete_sample | Notes |
|-------|--------|----------------------|---------------|-----------------|-------|
| _(operator)_ | journal | | | | |
| _(operator)_ | file | | | | |

Do not claim the default path switched until at least one Haskell and one Amaru
row is filled with real observations. Amaru product peerevents stay out of
scope until Amaru's network stack emits them (`TODO(amaru-peers)`).

## Known input → expected request

Fixture path: `testdata/events/phase3_haskell_aligned.ndjson`,
`testdata/amaru/blocksample_86202e50.json` + `peer_session.json`, doctor cases
above. Installer config goldens:
`testdata/config/installer_{haskell,amaru}.json` (include split axes).

## Remaining operator checks

1. Fill the real-relay doctor table (journal + file, Haskell + Amaru) in local notes.
2. Disposable host: interrupted `blockperf update`, confirm `.prev` restore.
3. Phase 5: `blockperf update` against published GitHub assets.
4. `register-ip` / `register-calidus` on staging edge.
5. Enable update timer only after reviewing `--check` output.

Do not claim production-ready beyond the table above.
