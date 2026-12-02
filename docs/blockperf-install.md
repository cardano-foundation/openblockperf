# OpenBlockPerf Install Guide

Install the Rust `blockperf` client with a thin shell bootstrap, then finish
setup with the interactive `blockperf init` wizard (or `--yes` for unattended).

Day-2 diagnostics and upgrades: [blockperf-cli-setup.md](blockperf-cli-setup.md)
(`doctor` / `init` / `update`). Python→Rust cutover notes:
[upgrade-rust.md](upgrade-rust.md).

Amaru hosts use the same bootstrap with `--node-kind amaru` (or the thin
shim [blockperf-install-amaru.md](blockperf-install-amaru.md)).

## Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
chmod +x blockperf-install.sh
sudo ./blockperf-install.sh
```

What happens:

1. **Bootstrap (shell)** installs OS deps (`curl`, `jq`, …), downloads and
   verifies the latest GitHub Release binary (or uses `LOCAL_BINARY` /
   `--from-source`), installs under `/opt/cardano/openblockperf`, writes the
   `/usr/local/bin/blockperf` wrapper, and ensures the service user exists.
2. **`blockperf init` (Rust wizard)** discovers the node systemd unit, chooses
   journal vs logfile, writes `config.json`, writes `openblockperf.service`
   with `After=` / `PartOf=` on the node unit, enables and restarts the
   service.
3. **Registration stays separate**: `blockperf register-ip` or
   `blockperf register-calidus` when you still need an API key.

Piped installs (`curl … | sudo bash`) have no TTY for the wizard. Pass
`--yes` plus the node flags you would otherwise answer interactively.

## Modes

| Flag | Behaviour |
|------|-----------|
| (default) / `--install` | Bootstrap binary, then `blockperf init` |
| `--update` | `blockperf update` (bootstraps binary first if missing) |
| `--remove` | Stop unit; remove binary, wrapper, unit (keeps config) |
| `--purge-config` | With `--remove`, also delete `config.json` |
| `--skip-init` | Binary only; operator runs `blockperf init` later |
| `--from-source` | Build with `cargo` (checks for `rustc`/`cargo`, clones if needed) |
| `--binary PATH` | Same as `LOCAL_BINARY=` |
| `--yes` | Non-interactive bootstrap + `init --yes` |
| `--dry-run` | Binary prep, then `init --dry-run` (no config/unit writes) |

## Common options (forwarded to init)

- `--node-kind haskell|amaru`
- `--node-systemd-unit <unit>` — Cardano/Amaru node unit (`After=` / `PartOf=`)
- `--node-unit-name <unit>` — journald source unit when not using a logfile
- `--tracer-log-file <path>` — JSON logfile instead of journald
- `--logfile-host-filter <host>` — file-mode line filter (empty = accept all)
- `--network mainnet|preprod|preview`
- `--node-name <label>` — operator label (default: hostname)
- `--user-context <username>` — service user (default: `openblockperf`)
- `--api-key <value>` or `OPENBLOCKPERF_API_KEY` — optional; else register later
- `RELEASE_VERSION=3.0.YYMMDD` — pin a release tag asset
- `LOCAL_BINARY=./target/release/blockperf` — install a local build

Unattended example:

```bash
sudo ./blockperf-install.sh --yes \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service \
  --network mainnet
```

Local build:

```bash
./contrib/build-release.sh
sudo LOCAL_BINARY=./target/release/blockperf ./blockperf-install.sh --yes \
  --node-kind haskell --node-systemd-unit cardano-node.service
# or: sudo ./blockperf-install.sh --from-source
```

## After install

```bash
sudo -u openblockperf blockperf doctor
systemctl status openblockperf
journalctl -fu openblockperf
```

If there is no API key yet:

```bash
blockperf --config /opt/cardano/openblockperf/config.json register-ip
# or
blockperf --config /opt/cardano/openblockperf/config.json register-calidus --help
```

Calidus background:
https://forum.cardano.org/t/new-calidus-pool-key-for-spos-and-services-interacting-with-pools/143812/27

## Config axes

Default path: `/opt/cardano/openblockperf/config.json` (mode `640`, owned by
the service user). The wrapper exports `OPENBLOCKPERF_CONFIG`.

| Field | Role |
|-------|------|
| `node_systemd_unit` | Node unit for discovery and systemd `After=` / `PartOf=` |
| `node_unit_name` | Journal source unit when `tracer_log_file` is unset |
| `logfile_host_filter` | File-mode content filter (empty = accept all) |
| `tracer_log_file` | `null` = journald; path = follow that JSON logfile |
| `node_kind` | `haskell` or `amaru` |
| `network` | `mainnet` / `preprod` / `preview` |
| `api_key` | Set by register commands or installer `--api-key` |

Legacy file-mode configs that stored the host in `node_unit_name` migrate on
load into `logfile_host_filter`.

Haskell TraceOptions: [blockperf-traceoptions.md](blockperf-traceoptions.md).
Amaru logging: [amaru-log-parsing.md](amaru-log-parsing.md).

### Switching an existing install to logfile mode

Edit `config.json`:

1. Set `tracer_log_file` to the absolute JSON logfile path.
2. Set `logfile_host_filter` to the tracer JSON `host`, or `""` for all lines.
3. `sudo systemctl restart openblockperf.service`

Confirm startup shows the logfile path and that samples appear after new
tracer activity. A quiet journal alone does not prove file parsing works.

## Systemd unit

`openblockperf.service` is written by `blockperf init`:

- `After=` / `Wants=` `network-online.target`
- `After=` / `PartOf=` the configured `node_systemd_unit` so a node restart
  also restarts the collector
- `ExecStart=` managed binary with `--config … run`
- Runs as the service user (default `openblockperf`)

## Manual / advanced

See [blockperf-install-manual.md](blockperf-install-manual.md) for layout
details without the bootstrap script. Prefer `blockperf init` once a binary
is on disk.
