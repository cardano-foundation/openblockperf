# Introduction

The OpenBlockperf Client collects various data points from a running cardano-node.
It reads the nodes logs and collects the entries it is interested in. These
can be categorize into three main parts.

* **Block timings** is about measuring different times regarding to a specific block.
    See blocksample.md
* **Node Peers** is about connection sessions (HandshakeSuccess, temperatures,
    node generation / restart). See peers.md.
    Terminology (inbound/outbound vs upstream/downstream):
    network-terminology.md
    Backend ingest notes: backend-peer-events.md, backend-blocksample.md
    Plan: peer-data-plan.md
    Local metrics: local-peer-metrics.md
* **Transactions** is about the transactions this node sees and has seen.
    Transactions have not been implemented yet

### Log parsing

- Haskell baseline (namespaces for blocksamples, peering, restarts):
  [haskell-log-parsing.md](haskell-log-parsing.md)
- Amaru mapping (blockperf four steps + peer sessions):
  [amaru-log-parsing.md](amaru-log-parsing.md)
- Python→Rust upgrade: [upgrade-rust.md](upgrade-rust.md)
- Amaru oBPF signal catalogue (for node team / journal):
  [obpf-amaru-signals.md](obpf-amaru-signals.md)

### Install / setup

- Bootstrap + init wizard: [blockperf-install.md](blockperf-install.md)
  (`blockperf-install.sh` → `blockperf init`)
- Amaru notes: [blockperf-install-amaru.md](blockperf-install-amaru.md)
- CLI day-2 (`doctor` / `init` / `update`): [blockperf-cli-setup.md](blockperf-cli-setup.md)
- Python→Rust cutover: [upgrade-rust.md](upgrade-rust.md)

Everything is specific to the local cardano-node this client is supposed to
run with.

## OpenBlockperf API

The OpenBlockperf client collects the data and sends it to the api.

### API Key

To access that api, the client needs to have an api key.

### Client UUID

Every client creates a uuid, which will be stored locally. Should that
uuid be deleted, then the client will simply generate a new one. The
user should not need to worry about this at all. The idea behind this is
to allow the server to uniquely identify each client. The API Key alone
would not be able to do that, because we assume that people might not want
to issue individual keys for all their relays but just have one that they
share among them. But uniquely identifiying each client is important to
better understand the peer connections and its access to the cardano network.
