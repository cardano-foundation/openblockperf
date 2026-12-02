# OpenBlockPerf

CLI tool and systemd service that collects Cardano relay telemetry (block
propagation timings and peer sessions) and submits it to the OpenBlockPerf
backend.

**Production client:** Rust binary `blockperf` (this repository root).  

Releases: https://github.com/cardano-foundation/openblockperf/releases  
Versioning: [`docs/versioning.md`](docs/versioning.md) (`3.11.YYMMDD`, musl Linux).

## Install

A guided wizard will prepare the blockperf client on your Linux Relay node.

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
bash blockperf-install.sh
```

What happens:

1. Bootstrap downloads a verified **musl** release binary into
   `/opt/cardano/openblockperf` (or uses `LOCAL_BINARY` / `--from-source`).
2. `blockperf init` wizard configures the log source and
   `openblockperf.service` (`After=` / `BindsTo=` / `PartOf=` your node unit).
3. Register an API key when prompted by docs / next steps:
   `blockperf register-ip` or `blockperf register-calidus`.

Pinned **stable** release (does not follow `/releases/latest`):

```bash
RELEASE_VERSION=3.11.261202 bash blockperf-install.sh --yes \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service
```

Default bootstrap only installs the latest **stable** release. GitHub
prereleases (`…-beta`) are skipped unless you opt in with `--allow-beta`
and pin the tag:

```bash
RELEASE_VERSION=3.11.261202-beta bash blockperf-install.sh --allow-beta
```

Day-2: `sudo blockperf update --yes --allow-beta --version 3.11.261202-beta`.

Amaru: add `--node-kind amaru`.

Full guide: [`docs/blockperf-install.md`](docs/blockperf-install.md).  
Haskell TraceOptions: [`docs/blockperf-traceoptions.md`](docs/blockperf-traceoptions.md).  
Amaru logging: [`docs/amaru-log-parsing.md`](docs/amaru-log-parsing.md).

## After install

```bash
blockperf doctor
systemctl status openblockperf
journalctl -fu openblockperf
blockperf web-access-token       # one-time SPO manage-UI token (needs api_key)
sudo blockperf update --check    # look for newer stable releases
sudo blockperf update --yes      # apply latest stable
```

Day-2 upgrades do **not** need the shell installer.

## Docs map

| Doc | Topic |
|-----|--------|
| [`docs/blockperf-client.md`](docs/blockperf-client.md) | What the client reports |
| [`docs/blockperf-cli-setup.md`](docs/blockperf-cli-setup.md) | `doctor` / `init` / `update` |
| [`docs/upgrade-rust.md`](docs/upgrade-rust.md) | Python → Rust cutover |
| [`docs/index.md`](docs/index.md) | Full documentation index |

## Development

```bash
cargo test --locked
cargo build --release --locked
./contrib/build-release.sh
```
