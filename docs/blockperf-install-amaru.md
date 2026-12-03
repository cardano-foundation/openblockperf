# OpenBlockPerf on Amaru

Same bootstrap as Haskell; set node kind to Amaru:

```shell
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
bash blockperf-install.sh --node-kind amaru
```

Or the shim: `blockperf-install-amaru.sh`.

Unattended:

```shell
sudo bash blockperf-install.sh --yes \
  --node-kind amaru \
  --node-systemd-unit amaru.service \
  --node-unit-name amaru.service \
  --network mainnet
```

Logging: [`amaru-log-parsing.md`](amaru-log-parsing.md).  
Install reference: [`blockperf-install.md`](blockperf-install.md).
