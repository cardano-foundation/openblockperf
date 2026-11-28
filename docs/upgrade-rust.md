# Upgrade to the Rust OpenBlockPerf client

**Decisions (2026-11-28)**

1. Rust `blockperf` replaces the Python PyPI package for new installs and
   upgrades.
2. Installers download a verified GitHub Release binary (glibc, Ubuntu 22.04+ /
   Debian 12+ baseline) for `x86_64` and `aarch64`.
3. Existing PyPI releases stay historical. Do not `pip install openblockperf`
   for new deployments.
4. Maintainers cut the first public `v0.1.0` tag after review.

## Fresh install

Haskell node:

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/v0.1.0/blockperf-install.sh | sudo bash
```

Amaru node:

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/v0.1.0/blockperf-install-amaru.sh | sudo bash
```

Pin a release: `RELEASE_VERSION=0.1.0 sudo -E bash blockperf-install.sh --yes ...`

Local binary (dev host):

```bash
cargo build --release --locked
sudo LOCAL_BINARY=./target/release/blockperf ./blockperf-install.sh --reinstall
```

## Python to Rust in-place upgrade

1. Note service state: `systemctl is-enabled openblockperf` and
   `systemctl is-active openblockperf`.
2. Keep `${INSTALL_DIR}/config.json` (API key, node settings).
3. Run the matching installer with `--reinstall` (or `--update` once a binary
   install already exists).
4. Confirm ExecStart points at `${INSTALL_DIR}/bin/blockperf`, not `venv/bin`.
5. Confirm only one collector: `systemctl status openblockperf` and
   `ps aux | grep blockperf`.
6. Confirm ingest with a known log input against staging or a local mock. A
   green `systemctl status` alone is not enough.

### Rollback

On failure the installer keeps `${INSTALL_DIR}/bin/blockperf.prev` and
`${SERVICE_FILE}.prev`.

```bash
sudo cp -a /opt/cardano/openblockperf/bin/blockperf.prev /opt/cardano/openblockperf/bin/blockperf
sudo cp -a /etc/systemd/system/openblockperf.service.prev /etc/systemd/system/openblockperf.service
sudo systemctl daemon-reload
sudo systemctl restart openblockperf
```

If you still have a Python venv from before cutover, that path is removed on
successful Rust install. Rebuild from an old PyPI pin only as a last resort.

## Haskell configuration

- Journal: leave `tracer_log_file` null; set `node_unit_name` to the node unit.
- File: set `tracer_log_file` to the tracer JSON path; `node_unit_name` is a
  line filter (often the JSON `host` field).
- Keep TraceOptions as documented in `blockperf-traceoptions.md`.
- Sync gate uses EKG (`ekg_url`, `sync_check_*`).

## Amaru configuration

- `node_kind`: `amaru`
- Default installer sets `sync_check_enabled: false` (no cardano-node EKG).
- Amaru emits `amaru::blockperf` during catch-up and live. The collector submits
  once running unless you enable a supported sync gate later.
- Required logging (see `amaru-log-parsing.md`):

```bash
# example
AMARU_LOG=info,amaru::blockperf=debug
```

Keep peer/session targets visible as in the Amaru briefing so handshake /
`local_use` / die lines remain available. Tested scrape contract: Amaru #1683
blockperf steps (`header.announced`, `block.requested`, `block.received`,
`block.adopted`).

## Troubleshooting: service running but no data

1. `journalctl -fu openblockperf` for parse/submit errors.
2. Confirm log source: journal unit name vs logfile path readable by the
   service user after rotation.
3. Confirm `api_key` and network in config (`chmod 640`, service user owned).
4. Haskell: sync gate still closed? Check EKG replay progress.
5. Amaru: is `amaru::blockperf=debug` enabled?
6. Hit a mock/staging submit and compare payload shapes to fixtures under
   `testdata/`.

## Compatibility notes

No deliberate config key renames in this cutover. Config files from the Python
installer remain valid. Binary install uses `chmod 640` on config (was `664`).
