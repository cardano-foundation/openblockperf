# <img src="assets/favicon.svg" alt="" width="36" height="36" /> OpenBlockPerf client

CLI tool and systemd service that collects Cardano node telemetry (block
propagation timings and peer sessions) and submits it to the OpenBlockPerf
backend.

Compatible with nodes:

- [Cardano-node (Haskell)](https://github.com/IntersectMBO/cardano-node)
- [Amaru (Rust)](https://github.com/pragma-org/amaru)

Releases: https://github.com/cardano-foundation/openblockperf/releases  
Versioning: [`docs/versioning.md`](docs/versioning.md) (`3.11.YYMMDD`, musl Linux).

## Install the client

A guided wizard prepares the `blockperf` client on Linux. It is intended for
**relay** and **standalone** nodes. It can also run on a **producer** (block-producing)
node, but that is not the main deployment target.

```shell
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
bash blockperf-install.sh
```

What happens:

1. Bootstrap downloads a verified **musl** release binary into
   `/opt/cardano/openblockperf` (or uses `LOCAL_BINARY` / `--from-source`).
2. `blockperf init` (and doctor) configure the log source and
   `openblockperf.service` (`After=` / `BindsTo=` / `PartOf=` your node unit).
   Optional Calidus registration during init (`--pool-id` /
   `--calidus-skey`, or interactive prompt) stores `api_key` in config.
3. Or register later:
   `blockperf register-ip` or `blockperf register-calidus` (both write `api_key`).

Full guide: [`docs/blockperf-install.md`](docs/blockperf-install.md).  
Haskell TraceOptions: [`docs/blockperf-traceoptions.md`](docs/blockperf-traceoptions.md).  
Amaru logging: [`docs/amaru-log-parsing.md`](docs/amaru-log-parsing.md).

### Pin stable / beta releases

Pinned **stable** release (does not follow `/releases/latest`):

```shell
RELEASE_VERSION=3.11.261202 bash blockperf-install.sh --yes \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service
```

Default bootstrap only installs the latest **stable** release. GitHub
prereleases (`…-beta`) are skipped unless you opt in with `--allow-beta`
and pin the tag:

```shell
RELEASE_VERSION=3.11.261202-beta bash blockperf-install.sh --allow-beta
```

Amaru: add `--node-kind amaru`.

### Upgrades

Day-2 upgrades use the installed binary (no need to re-run the shell installer):

```shell
sudo blockperf update --check
sudo blockperf update --yes
sudo blockperf update --yes --allow-beta --version 3.11.261202-beta
```

## After install

The installer writes and enables `openblockperf.service`, bound to your node
unit (`After=` / `BindsTo=` / `PartOf=`). When the node stops or restarts,
openblockperf follows it. Init/doctor already ran during bootstrap; use the CLI
for day-2 checks, registration, and upgrades.

| Command | What it does |
|---------|----------------|
| `systemctl status openblockperf` | Service health |
| `journalctl -fu openblockperf` | Follow collector logs |
| `blockperf doctor` | Re-check log source, startup markers, block samples |
| `blockperf register-ip` | Issue/renew an API key bound to this relay's public IP(s) |
| `blockperf register-calidus …` | Issue/renew an API key via Calidus; writes `api_key` into config |
| `blockperf web-access-token` | One-time SPO manage-UI token (needs `api_key`) |
| `blockperf completions bash` | Install bash tab-completion (use `--stdout` to print only) |
| `sudo blockperf update --check` | See if a newer stable release exists |
| `sudo blockperf update --yes` | Apply the latest stable release |

More detail: [`docs/blockperf-cli-setup.md`](docs/blockperf-cli-setup.md).

## Docs map

| Doc | Topic |
|-----|--------|
| [`docs/blockperf-client.md`](docs/blockperf-client.md) | What the client reports |
| [`docs/blockperf-cli-setup.md`](docs/blockperf-cli-setup.md) | `doctor` / `init` / `update` |
| [`docs/upgrade-rust.md`](docs/upgrade-rust.md) | Python → Rust cutover |
| [`docs/index.md`](docs/index.md) | Full documentation index |

## Development

```shell
cargo test --locked
cargo build --release --locked
./contrib/build-release.sh
```
