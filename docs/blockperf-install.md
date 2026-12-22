# OpenBlockPerf Install Guide

Install the Rust `blockperf` client with a thin shell bootstrap, then finish
setup with the interactive `blockperf init` wizard.

Day-2: [`blockperf-cli-setup.md`](blockperf-cli-setup.md) (`doctor` / `init` /
`update`). Versioning: [`versioning.md`](versioning.md).  
Python→Rust cutover: [`upgrade-rust.md`](upgrade-rust.md).

Official binaries: https://github.com/cardano-foundation/openblockperf/releases  
(musl Linux `x86_64` / `aarch64`, series `3.11.YYMMDD`).

## Quick start

```shell
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
# optional: less blockperf-install.sh
bash blockperf-install.sh
```

The script prints a short plan, asks **Y/n per step**, and escalates with
`sudo` only when needed. It does **not** run `apt`/`dnf`. Host must already
provide `curl` (or `wget`), `tar`, `sha256sum`, and `systemctl`.

Flow:

1. **Bootstrap** — download+verify latest **stable** musl release (or
   `LOCAL_BINARY` / `--from-source`), install under
   `/opt/cardano/openblockperf`, write `/usr/local/bin/blockperf`, ensure
   service user.
2. **`blockperf init`** — wizard for node unit, journal vs logfile, network;
   writes `config.json` and `openblockperf.service` with `After=` / `BindsTo=` / `PartOf=`
   on the node unit. Optional Calidus registration via `--pool-id` /
   `--calidus-skey` (or interactive prompt) stores `api_key` in that config.
3. **Registration** — if skipped during init: `blockperf register-ip` or
   `register-calidus` (both write `api_key` into `config.json`).

Unattended:

```shell
sudo bash blockperf-install.sh --yes \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service \
  --network mainnet
```

Pin: `RELEASE_VERSION=3.11.261202 sudo -E bash blockperf-install.sh --yes …`  
Beta assets: `--allow-beta` (never selected as latest stable by default).

Amaru: `--node-kind amaru` or [`blockperf-install-amaru.md`](blockperf-install-amaru.md).

## Modes

| Flag | Behaviour |
|------|-----------|
| (default) | Bootstrap binary, then `blockperf init` |
| `--update` | `blockperf update` (binary-owned) |
| `--remove` | Remove binary/wrapper/unit (keeps config) |
| `--purge-config` | Also delete config on `--remove` |
| `--skip-init` | Binary only |
| `--from-source` | `cargo build --release` |
| `--binary PATH` | Install local binary |
| `--yes` | Non-interactive bootstrap + `init --yes` |
| `--dry-run` | `init --dry-run` |
| `--allow-beta` | Allow `-beta` / prerelease assets |

## After install

Bootstrap already runs `blockperf init` / doctor and enables `openblockperf.service`,
bound to your node unit (`After=` / `BindsTo=` / `PartOf=`). Useful day-2 commands:

```shell
systemctl status openblockperf
journalctl -fu openblockperf
blockperf doctor
blockperf register-ip
blockperf web-access-token
sudo blockperf update --check
```

Haskell TraceOptions: [`blockperf-traceoptions.md`](blockperf-traceoptions.md).  
Amaru logging: [`amaru-log-parsing.md`](amaru-log-parsing.md).  
CLI reference: [`blockperf-cli-setup.md`](blockperf-cli-setup.md).

## Config axes

Default: `/opt/cardano/openblockperf/config.json` (`chmod 640`).

| Field | Role |
|-------|------|
| `node_systemd_unit` | Node unit for `After=` / `BindsTo=` / `PartOf=` |
| `node_unit_name` | Journal unit when not using a logfile |
| `logfile_host_filter` | File-mode host filter (empty = all) |
| `tracer_log_file` | `null` = journald; path = logfile mode |
| `node_kind` | `haskell` or `amaru` |
| `network` | `mainnet` / `preprod` / `preview` |
| `api_key` | From `init` Calidus registration, `register-*`, or `--api-key` |
| `local_addr` / `local_port` | Fallback only when the client cannot derive the node listen set |
| `obfuscate_internal_ips` | Extra IPs rewritten before submit |
| `check_updates` | `off` / `notify` / `auto` |
| `features.block_sample` etc. | Collector toggles (underscore names) |
| `features.host_bench` | Consent for the one-shot CPU/memory/disk bench. Scores are **not** stored in `config.json`. |

## Host performance bench

Interactive `blockperf init` asks once after host stats (default Yes). The test
runs for about one minute and records a comparable CPU, memory, and disk index
for anonymous mainnet comparison. No extra identity fields are collected.

- Consent lives in `features.host_bench`.
- Scores live in `/opt/cardano/openblockperf/host-bench.json` (`chmod 640`), not
  in operator-edited `config.json`. Hand-edited score keys in config are ignored.
- `init --yes` skips the bench unless `--bench` is passed.
- If `features.host_stats` is already true, a missing `features.host_bench` defaults
  to Yes. The bench prompt defaults to No only when host stats were declined.
- After a successful update, the bench re-runs when `features.host_bench` is true.

## Older config files

`blockperf doctor` lists keys the current client uses that the file never stored,
and suggests defaults. Interactive `blockperf update` asks for those values.
`blockperf update --yes` writes the suggested defaults and prints the new keys.
The first start of a newer binary also fills missing keys unattended, so an
upgrade from an older updater still picks up defaults.
- Submit uses the existing ApiKey and `X-Hostname`. If registration has not
  happened yet, the sidecar is kept and submitted on the first `blockperf run`
  that has a key. A missing backend endpoint (404) is logged; samples continue.

## Updates (no shell)

```shell
sudo blockperf update --check
sudo blockperf update --yes
sudo blockperf update --yes --version 3.11.261202
sudo blockperf update --yes --allow-beta   # beta only when you mean it
```

With `check_updates=notify` (default), `doctor` / `init` / other CLI commands
print a banner when a newer stable exists, and the `run` service logs the same
notice periodically. `check_updates=off` disables checks; `auto` attempts
`blockperf update --yes` and falls back to the notify banner on failure.
