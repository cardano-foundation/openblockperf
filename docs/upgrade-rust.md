# Upgrade to the Rust OpenBlockPerf client

**Decisions (2026-11-28)**

1. Rust `blockperf` replaces the Python PyPI package for new installs and
   upgrades.
2. Installers download a verified GitHub Release binary (glibc, Ubuntu 22.04+ /
   Debian 12+ baseline) for `x86_64` and `aarch64`.
3. Existing PyPI releases stay historical. Do not `pip install openblockperf`
   for new deployments.
4. Crate/product series is **3.0**; release patches are UTC **YYMMDD**
   (`3.0.261202`). See [versioning.md](versioning.md). Maintainers cut a
   public `v3.0.YYMMDD` tag after Linux field evidence and review.

## Fresh install

The shell script only bootstraps the binary; `blockperf init` is the setup
wizard. Day-2 diagnostics and upgrades prefer the CLI; see
[blockperf-cli-setup.md](blockperf-cli-setup.md).

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
chmod +x blockperf-install.sh
sudo ./blockperf-install.sh
# Amaru: add --node-kind amaru (or use blockperf-install-amaru.sh)
```

Pin a release: `RELEASE_VERSION=3.0.YYMMDD sudo -E bash blockperf-install.sh --yes ...`
(Only after maintainers publish that tag. Until then use `LOCAL_BINARY`.)

Local binary (dev host):

```bash
./contrib/build-release.sh
sudo LOCAL_BINARY=./target/release/blockperf ./blockperf-install.sh --yes \
  --node-kind haskell --node-systemd-unit cardano-node.service
# or: sudo ./blockperf-install.sh --from-source
# or: sudo ./target/release/blockperf init --yes --local-build ...
```

After install, confirm the log source with:

```bash
sudo -u openblockperf blockperf doctor
```

## Python to Rust in-place upgrade

1. Note service state: `systemctl is-enabled openblockperf` and
   `systemctl is-active openblockperf`.
2. Keep `${INSTALL_DIR}/config.json` (API key, node settings).
3. Run the matching installer with `--reinstall`, or day-2
   `sudo blockperf update --yes` (shell `--update` delegates to the same path).
4. Confirm ExecStart points at `${INSTALL_DIR}/bin/blockperf`, not `venv/bin`.
5. Confirm only one collector: `systemctl status openblockperf` and
   `ps aux | grep blockperf`.
6. Confirm ingest with `blockperf doctor` and/or a known log input against
   staging or a local mock. A green `systemctl status` alone is not enough.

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

- Journal: leave `tracer_log_file` null; set `node_unit_name` to the **journal**
  unit (often `cardano-tracer.service`). Set `node_systemd_unit` to the node
  unit for discovery (`cardano-node.service`).
- File: set `tracer_log_file` to the tracer JSON path; set
  `logfile_host_filter` to the JSON `host` (or empty to accept all).
- Keep TraceOptions as documented in `blockperf-traceoptions.md`.
- Sync gate uses EKG (`ekg_url`, `sync_check_*`).

## Amaru configuration

- `node_kind`: `amaru`
- Default installer sets `sync_check_enabled: false` (no cardano-node EKG).
- Amaru emits openblockperf blocksample steps during catch-up and live. The
  collector submits once running unless you enable a supported sync gate later.
- Required logging (see `amaru-log-parsing.md`):

```bash
AMARU_LOG_JSON=true
AMARU_TRACE=error,amaru=info,amaru::openblockperf=debug
```

Keep peer/session targets visible as in the Amaru briefing so handshake /
`local_use` / die lines remain available. Scrape contract:
`header.announced`, `block.requested`, `block.received`, `block.adopted`.

## Troubleshooting: service running but no data

1. `blockperf doctor` (config error vs quiet window).
2. `journalctl -fu openblockperf` for parse/submit errors.
3. Confirm log source axes: `node_unit_name` (journal), `tracer_log_file` +
   `logfile_host_filter` (file), readable by the service user after rotation.
4. Confirm `api_key` and network in config (`chmod 640`, service user owned).
5. Haskell: sync gate still closed? Check EKG replay progress.
6. Amaru: is `AMARU_LOG_JSON=true` and `amaru::openblockperf=debug` in `AMARU_TRACE`?
7. Hit a mock/staging submit and compare payload shapes to fixtures under
   `testdata/`.

## Compatibility notes

No deliberate config key renames in this cutover. Config files from the Python
installer remain valid. Binary install uses `chmod 640` on config (was `664`).
