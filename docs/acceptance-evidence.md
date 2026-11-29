# Acceptance evidence (Rust cutover)

Evidence classes: **fixture** (in-repo `cargo test`), **disposable-host**
(installer smoke / local binary), **staging/relay** (operator with real access).

| Check | Result | Class | Notes |
|-------|--------|-------|-------|
| Haskell + journal | unverified (path shared) | staging/relay | Same `process_events` as file; transport is `JournalCtlLogReader` via `make_log_reader(None, …)`. Operator: journal unit, confirm `/submit/blocksample` and `/submit/peerevent` on staging for a known slot window. |
| Haskell + file | pass | fixture | `integration::matrix_haskell_file_blocksample_and_peer` (aligned NDJSON → wiremock blocksample + peerevent). FileLogReader rotation / truncation tests also pass. |
| Amaru + journal | unverified (path shared) | staging/relay | Needs Amaru with `AMARU_LOG=…,amaru::blockperf=debug` and JSON traces. Same collectors as file once lines arrive. |
| Amaru + file | pass | fixture | `integration::matrix_amaru_file_blocksample_and_peer` (`testdata/amaru/blocksample_86202e50.json` + `peer_session.json`, sanitized IPs). |
| Log transport selection | pass | fixture | `logreader::make_log_reader_*` (file connects without journalctl; empty unit accepts all lines). |
| Sustained collection after clientinfo | pass | fixture | `integration::sustained_collection_after_clientinfo` (wiremock + file tail). |
| Outbound privacy (private v4, ULA, allowlist) | pass | fixture | Unit + `mock_clientinfo_and_blocksample_post` asserts obfuscated HTTP body fields. |
| register-ip | pass (partial) | fixture | `mock_register_ip_and_calidus` against wiremock; staging dual-stack proof: operator. |
| register-calidus | pass (partial) | fixture | Disposable key verify + wiremock challenge/submit; staging with on-chain key: operator. |
| Legacy upgrade + rollback | pass (partial) | disposable | `contrib/installer-smoke.sh` covers local binary, checksum mismatch detection, config retention, purge. Full systemd reinstall on a relay: operator. |
| Install from x86_64 / aarch64 release artifacts | unverified | release dry-run | Workflow `release.yml` `workflow_dispatch` dry_run builds both targets without publishing. First public tag: maintainers. |

## Known input → expected request

Fixture path: load `testdata/events/phase3_haskell_aligned.ndjson` or
`testdata/amaru/blocksample_86202e50.json` (+ `peer_session.json`), run through
the client, assert BlockSample / PeerEvent POSTs via wiremock. HTTP privacy:
`integration::mock_clientinfo_and_blocksample_post`. Installer config goldens:
`testdata/config/installer_{haskell,amaru}.json`.

## Remaining operator checks (when staging/relay available)

1. Haskell journal: one complete blocksample POST for a tip block; peer open
   after handshake.
2. Amaru journal: same with `amaru::blockperf=debug`; peer temperature/close.
3. `blockperf register-ip` and `register-calidus` on preprod/mainnet edge.
4. `--reinstall` from Python venv install → single Rust ExecStart; rollback via
   `.prev` files.
5. Download each published `.tar.gz`, verify `SHA256SUMS`, run `blockperf version`.

Do not claim production-ready beyond the table above.
