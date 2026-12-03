# Manual installation (Rust binary)

Prefer the shell installers when possible. This page mirrors what they do with
a locally built or downloaded `blockperf` binary.

## Prerequisites

Linux (Ubuntu 22.04+ / Debian 12+ glibc baseline), `systemd`, `curl`, `jq`.
Root for unit and `/usr/local/bin` wrapper.

## Build or download

```shell
cargo build --release --locked
# binary: ./target/release/blockperf
```

Or download a GitHub Release archive for your arch, verify `SHA256SUMS`, extract
`blockperf`.

## Layout

```shell
INSTALL_DIR=/opt/cardano/openblockperf
sudo mkdir -p "${INSTALL_DIR}/bin"
sudo install -o root -g root -m 755 ./target/release/blockperf "${INSTALL_DIR}/bin/blockperf"
```

Write `${INSTALL_DIR}/config.json` (see installer templates). Restrict the API
key file:

```shell
sudo chown SERVICE_USER:SERVICE_GROUP "${INSTALL_DIR}/config.json"
sudo chmod 640 "${INSTALL_DIR}/config.json"
```

## systemd unit

```ini
[Unit]
Description=OpenBlockPerf Client
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=SERVICE_USER
Group=SERVICE_GROUP
WorkingDirectory=/opt/cardano/openblockperf
ExecStart=/opt/cardano/openblockperf/bin/blockperf --config /opt/cardano/openblockperf/config.json run
Restart=on-failure
RestartSec=10s

[Install]
WantedBy=multi-user.target
```

## Wrapper

```shell
sudo tee /usr/local/bin/blockperf >/dev/null <<'EOF'
#!/usr/bin/env bash
export OPENBLOCKPERF_CONFIG="${OPENBLOCKPERF_CONFIG:-/opt/cardano/openblockperf/config.json}"
exec /opt/cardano/openblockperf/bin/blockperf "$@"
EOF
sudo chmod 755 /usr/local/bin/blockperf
```

## Registration

```shell
blockperf --config /opt/cardano/openblockperf/config.json register-ip
blockperf --config /opt/cardano/openblockperf/config.json register-calidus --pool-id <bech32> --calidus-skey /path/to/calidus.skey
```

Do not put the Calidus skey into the systemd unit.

## Upgrade from Python venv

See [upgrade-rust.md](upgrade-rust.md). Remove `${INSTALL_DIR}/venv` after the
Rust binary is the only ExecStart.
