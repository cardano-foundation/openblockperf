# Acceptance evidence (Rust cutover)

Evidence classes: **fixture** (in-repo `cargo test`), **disposable-host**
(installer smoke / local binary), **staging/relay** (operator with real access).

| Check | Result | Class | Notes |
|-------|--------|-------|-------|
| Haskell + journal | unverified | staging/relay | Operator: install with journal unit, confirm `/submit/blocksample` and `/submit/peerevent` against staging for a known slot window. |
| Haskell + file | pass (partial) | fixture | FileLogReader multi-line / rotation / truncation / partial-write tests pass. Real tracer file on a relay still operator. |
| Amaru + journal | unverified | staging/relay | Needs Amaru with `AMARU_LOG=...,amaru::blockperf=debug`. |
| Amaru + file | pass (partial) | fixture | `testdata/amaru/blocksample_86202e50.json` (sanitized IPs) completes a sample; peer bridge unit tests pass. |
| Sustained collection after clientinfo | pass | fixture | `integration::sustained_collection_after_clientinfo` (wiremock + file tail; collectors stay up after clientinfo). |
| Outbound privacy (private v4, ULA, allowlist) | pass | fixture | Unit + `mock_clientinfo_and_blocksample_post` asserts obfuscated HTTP body fields. |
| register-ip | pass (partial) | fixture | `mock_register_ip_and_calidus` against wiremock; staging dual-stack proof: operator. |
| register-calidus | pass (partial) | fixture | Disposable key verify + wiremock challenge/submit; staging with on-chain key: operator. |
| Legacy upgrade + rollback | pass (partial) | disposable | `contrib/installer-smoke.sh` covers local binary, checksum mismatch detection, config retention, purge. Full systemd reinstall on a relay: operator. |
| Install from x86_64 / aarch64 release artifacts | unverified | release dry-run | Workflow `release.yml` `workflow_dispatch` dry_run builds both targets without publishing. First public tag: maintainers. |

## Known input → expected request

Fixture path: load `testdata/events/*` or `testdata/amaru/blocksample_86202e50.json`,
parse through the client, assert BlockSample / PeerEventRequest shapes (see
`cargo test`). HTTP boundary: `integration::mock_clientinfo_and_blocksample_post`
posts to wiremock and checks obfuscated JSON. Installer config goldens:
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
