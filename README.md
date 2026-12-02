# OpenBlockPerf

CLI tool and systemd service that collects Cardano relay telemetry (block
propagation timings and peer sessions) and submits it to the OpenBlockPerf
backend.

**Production client:** Rust binary `blockperf` (this repository root).  
Historical Python code lives under [`archive/python/`](archive/python/) only.

Releases: https://github.com/cardano-foundation/openblockperf/releases  
Versioning: [`docs/versioning.md`](docs/versioning.md) (`3.11.YYMMDD`, musl Linux).

## Install (Linux relay)

Review, then run (asks for confirmation and sudo when needed):

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
bash blockperf-install.sh
```

What happens:

1. Bootstrap downloads a verified **musl** release binary into
   `/opt/cardano/openblockperf` (or uses `LOCAL_BINARY` / `--from-source`).
2. `blockperf init` wizard configures the log source and
   `openblockperf.service` (`After=` / `PartOf=` your node unit).
3. Register an API key when prompted by docs / next steps:
   `blockperf register-ip` or `blockperf register-calidus`.

Pinned release:

```bash
RELEASE_VERSION=3.11.261202 bash blockperf-install.sh --yes \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service
```

Amaru: add `--node-kind amaru` (or use `blockperf-install-amaru.sh`).

Full guide: [`docs/blockperf-install.md`](docs/blockperf-install.md).  
Haskell TraceOptions: [`docs/blockperf-traceoptions.md`](docs/blockperf-traceoptions.md).  
Amaru logging: [`docs/amaru-log-parsing.md`](docs/amaru-log-parsing.md).

## After install

```bash
blockperf doctor
systemctl status openblockperf
journalctl -fu openblockperf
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
