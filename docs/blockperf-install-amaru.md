# OpenBlockPerf on Amaru

Use the unified bootstrap with Amaru defaults. Do not use a separate Python
or venv path.

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
chmod +x blockperf-install.sh
sudo ./blockperf-install.sh --node-kind amaru
```

Or the compatibility shim (same result):

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install-amaru.sh | sudo bash
```

Unattended:

```bash
sudo ./blockperf-install.sh --yes \
  --node-kind amaru \
  --node-systemd-unit amaru.service \
  --node-unit-name amaru.service \
  --network mainnet
```

`blockperf init` then writes config with Amaru product defaults
(`sync_check_enabled: false`, peerevents off until the Amaru network stack
emits them) and an `openblockperf.service` with `After=` / `PartOf=` on the
Amaru unit.

Required node logging: [amaru-log-parsing.md](amaru-log-parsing.md).

Full install reference: [blockperf-install.md](blockperf-install.md).
CLI day-2: [blockperf-cli-setup.md](blockperf-cli-setup.md).
