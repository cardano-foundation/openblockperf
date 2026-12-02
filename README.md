

# OpenBlockperf
*- A cli tool and systemd service to capture and share network metrics from a cardano relay node.*

> **Production client:** Rust binary `blockperf` (crate at the repository root).
> Python under [`archive/python/`](archive/python/) is historical reference only.
> Upgrade guide: [`docs/upgrade-rust.md`](docs/upgrade-rust.md).
> CLI setup (`doctor` / `init` / `update`): [`docs/blockperf-cli-setup.md`](docs/blockperf-cli-setup.md).

The OpenBlockperf Client is a cli tool that collects various data points from
a local Cardano relay node, run by a stake pool operator. If you are setting up or
operating a stake pool, start with this guideline:
[https://developers.cardano.org/docs/operate-a-stake-pool/](https://developers.cardano.org/docs/operators/)

openBlockperf is designed to run on relay nodes located between the stake pool
(producer) node and the global network. It can also run on producer nodes if
desired, albeit it is not recommended. In normal operation, OpenBlockperf runs
as a systemd service. OpenBlockPerf watches and monitors the global data flow
between the relay nodes of different stake pools.

---

## Installation / Get started

As it stands, this installer is based on the Haskell cardano-node. Support for other node implementations is planned. 

The installer targets Linux environments typically used for Cardano nodes
(for example Ubuntu/Debian server setups with systemd) and requires some specific
traceOptions enabled in the configuration (see [Trace Options Guide](docs/blockperf-traceoptions.md) )

Install OpenBlockperf with the installer script below, or alternatively
- See [Installer Guide](docs/blockperf-install.md) for all installer modes and options.
- See [Manual Installation Guide](docs/blockperf-install-manual.md) for step-by-step manual setup.
- See [OpenBlockPerf Client Overview](docs/blockperf-client.md) for a high-level explanation of what the client does and why the shared telemetry matters.

```bash
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/v0.1.0/blockperf-install.sh -o blockperf-install.sh
chmod +x blockperf-install.sh
sudo ./blockperf-install.sh
```

Prefer a pinned release tag once maintainers publish `v3.0.0`. Until then,
build locally with `cargo build --release --locked` and install with
`LOCAL_BINARY=./target/release/blockperf`.

### interactive

By default this starts an interactive command line wizard that guides you step
by step through the installation and configuration:

```console
OpenBlockPerf installer overview
  Version: 0.1.1
  1) Check/install prerequisites (Debian/Ubuntu and RHEL-family)
  2) Resolve service user/group, node name, and cardano-node unit/config
  3) Resolve network and API-key strategy
  4) Install release binary, write config+unit+wrapper, enable service
  5) Print summary and next steps

Continue? [y/N]: y

~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
Step 1/5  Check/install prerequisites...

[INFO]  Verifying: Python (python3), jq, curl, systemd, core utilities, ensurepip...
[INFO]    Status: satisfied — no extra OS packages needed.
[ OK ]  All prerequisites are ready.
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
Step 2/5  Configure service user, node name, cardano-node unit and config...

[INFO]  Using Python 3.12 (python3)
[INFO]  determining openblockperf service identity (user and group)
Service user [user1] (Enter to keep):
Service group [user1] (Enter to keep):
[INFO]  Service identity: user1:user1

You can contribute blockperf data from multiple relay nodes and assign them individual
names for your internal use only. These names will not be shared publicly.
This systems name [relay-seoul]:
[INFO]  Node name: relay-seoul

[INFO]  Cardano node unit: cnode.service
[INFO]  Node config: /opt/cardano/cnode/files/config.json (from cnode.service ExecStart/Environment)
[ OK ]  Node config JSON OK (/opt/cardano/cnode/files/config.json).
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
Step 3/5  Configure network and API key...

[INFO]  Network: mainnet (from Shelley genesis networkMagic)
Do you already have a Blockperf API key? [y/N]: y
Enter api_key value (input hidden):

OpenBlockPerf Installer (install)
  Version:       0.1.2
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
  Install dir:   /opt/cardano/openblockperf
  Python:        python3
  Package:       openblockperf
  Service user:  user1:user1
  Node name:     relay-seoul
  Node unit:     cnode.service
  Node config:   /opt/cardano/cnode/files/config.json
  Network:       mainnet
  API key:       set
  Service file:  /etc/systemd/system/openblockperf.service
  Config file:   /opt/cardano/openblockperf/config.json
  Command:       /usr/local/bin/blockperf
━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
Step 4/5  Install virtualenv, package, config file, systemd unit, and wrapper...

[ OK ]  Creating installation directory: /opt/cardano/openblockperf
[INFO]  Changing ownership of /opt/cardano/openblockperf to mtn:mtn before venv/pip (pip runs as this user).
[ OK ]  Creating virtual environment at /opt/cardano/openblockperf/venv ...
[ OK ]  Installing openblockperf from PyPI ...
[ OK ]  Ownership of /opt/cardano/openblockperf set to mtn:mtn.
Config file /opt/cardano/openblockperf/config.json already exists. Replace with a new file from this run, or keep the existing file? [R/k] (default R):
[ OK ]  Replacing existing config file: /opt/cardano/openblockperf/config.json
[ OK ]  Writing config file: /opt/cardano/openblockperf/config.json

[ OK ]  Writing systemd unit: /etc/systemd/system/openblockperf.service
[ OK ]  Writing wrapper command: /usr/local/bin/blockperf
[ OK ]  Reloading systemd daemon ...
[ OK ]  Enabling openblockperf.service ...
Created symlink /etc/systemd/system/multi-user.target.wants/openblockperf.service → /etc/systemd/system/openblockperf.service.
[ OK ]  Service enabled. To start use 'systemctl start openblockperf.service'.
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~
Step 5/5  Optional service start and installation summary...

Start openblockperf.service now (API key is configured)? [y/N]: y
[ OK ]  Started openblockperf.service.

Installation complete.

Next steps (API key not set in this run):
  1. Register and obtain an API key using your stake pool Calidus key or this node's public IP:
       /opt/cardano/openblockperf/venv/bin/blockperf --config /opt/cardano/openblockperf/config.json register-ip
       /opt/cardano/openblockperf/venv/bin/blockperf --config /opt/cardano/openblockperf/config.json register-calidus --help
  2. Set "api_key" in /opt/cardano/openblockperf/config.json
  3. Start the service:  systemctl start openblockperf.service
  4. Status:  systemctl status openblockperf.service
  5. Logs:    journalctl -fu openblockperf.service
```

Once installed you should have a 'blockperf' executable installed.

```console
$ blockperf version
Installed version: 0.0.25
Python version: 3.12.3
Platform: Linux-6.8.0-100-generic-x86_64-with-glibc2.39
```

### non-interactive

You can also run the installer in non-interactive mode with command line
options, or predefine settings via environment variables (useful for
containerized/deployment automation workflows: see [Installer Guide](docs/blockperf-install.md)).

When no explicit API key is provided, non-interactive `--yes` now defaults to
`--api-key-mode relay` and attempts automatic public-IP registration.
You can force legacy behavior with `--api-key-mode calidus`.

### install result

- systemd unit: `openblockperf.service` (`After=` / `PartOf=` the cardano-node unit so a node restart also restarts openblockperf)
- config file: `/opt/cardano/openblockperf/config.json` (includes peer-event and local-metrics defaults)
- CLI wrapper: `/usr/local/bin/blockperf`
- app install + venv: `/opt/cardano/openblockperf`
- logs: `journalctl -fu openblockperf.service`

### Updates

Use update mode to check for both installer and OpenBlockperf client updates and
install them if confirmed.

```bash
sudo ./blockperf-install.sh --update
```

## blockperf usage

The installer configures and starts OpenBlockperf as a systemd service, which
is the recommended way to run it continuously on node hosts.

You can also run it in your console for tests and explorations.

### Command structure

```
blockperf [SHARED OPTIONS] <COMMAND> [COMMAND OPTIONS]
```

Shared options must appear **before** the subcommand name; they are inherited
by every subcommand.

| Shared option | Default | Description |
| --- | --- | --- |
| `-n, --network {mainnet,preprod,preview}` | `mainnet` (or `network` in config file) | Cardano network. Selects chain magic and the `/{network}/` path on discovered API edges. |
| `--api-url URL` | unset (SRV discovery) | Skip SRV discovery and use this full API base URL (including port and path, e.g. `http://localhost:8000/mainnet/api/v0`). |
| `-c, --config FILE` | `OPENBLOCKPERF_CONFIG` | Path to a JSON or YAML configuration file (`.json`, `.yaml`, `.yml`) used to seed settings. When omitted, the env var is used if set (installer wrapper exports it). |

### Subcommands

| Command | Purpose | Command-specific options |
| --- | --- | --- |
| `version` | Print client version | (none) |
| `run` | Start the metrics collector (long-running) | `--node-unit-name TEXT`: journald systemd unit to follow; in logfile mode a line filter (JSON `host` or empty). Prefer `tracer_log_file` in the config file for logfile mode. |
| `register-ip` | Register for an API key bound to this relay's public IP | `--force-renewal`, `--update-ip` (mutually exclusive). |
| `register-calidus` | Register for an API key via Calidus challenge/response | `-p, --pool-id BECH32`, `--calidus-skey FILE`. |

### Examples

```shell
# Run with defaults (mainnet)
blockperf run

# Use preprod
blockperf --network preprod run

# Or set network in the install config file
blockperf --config /opt/cardano/openblockperf/config.json run

# Config file + override one value via flag (the flag wins)
blockperf --config /opt/cardano/openblockperf/config.json --network preview run

# Register using the installed config (required so api_srv / network / api_key are loaded)
blockperf --config /opt/cardano/openblockperf/config.json register-ip

# Local backend during development (skips SRV discovery)
blockperf --api-url http://localhost:8000/mainnet/api/v0 run
```

### Configuration file

The `--config` flag accepts a JSON or YAML file whose keys use snake_case and
match `AppSettings` field names (for example `api_key`, `network`,
`node_name`). The installer writes `${INSTALL_DIR}/config.json` with the
service settings; use the same format for manual or shared deployments. Values
are layered with the following precedence (highest wins):

1. CLI flags
2. Environment variables (`OPENBLOCKPERF_*`, optional overrides)
3. `.env` file
4. `--config` file

Example `config.json` (as written by the installer):

```json
{
  "api_key": "pk_replace_me",
  "network": "mainnet",
  "log_level": "WARNING",
  "node_name": "relay-seoul",
  "node_config": "/opt/cardano/cnode/files/config.json",
  "node_unit_name": "cnode.service",
  "local_addr": "0.0.0.0",
  "local_port": 3001,
  "peer_event_stable_seconds": 15,
  "peer_signal_ttl_seconds": 1800,
  "peer_traceroute_enabled": false,
  "peer_count_stats_interval": 5,
  "peer_prune_idle_seconds": 600,
  "local_metrics_enabled": false,
  "local_metrics_bind": "127.0.0.1",
  "local_metrics_port": 14041,
  "client_edge_poll_interval_secs": 300
}
```

For logfile mode instead of journald, also set `tracer_log_file` to the absolute
JSON logfile path and set `node_unit_name` to the tracer JSON `host` field (or
`""` to accept all lines). Do not use the systemd unit name as the logfile
filter unless that string appears in each log line. See
[Installer Guide](docs/blockperf-install.md#switching-an-existing-install-to-logfile-mode).

The equivalent YAML:

```yaml
api_key: pk_replace_me
network: mainnet
log_level: WARNING
node_name: relay-seoul
node_config: /opt/cardano/cnode/files/config.json
node_unit_name: cnode.service
local_addr: 0.0.0.0
local_port: 3001
peer_event_stable_seconds: 15
peer_signal_ttl_seconds: 1800
peer_traceroute_enabled: false
peer_count_stats_interval: 5
peer_prune_idle_seconds: 600
local_metrics_enabled: false
local_metrics_bind: 127.0.0.1
local_metrics_port: 14041
client_edge_poll_interval_secs: 300
```

Further optional keys (not set by the installer) include `api_srv`,
`api_url`, `ekg_url`, `sync_check_enabled`, `sync_check_threshold`,
`api_request_timeout_ms` (default `8000`), `api_request_retries`
(default `2`), and `obfuscate_ips` (extra addresses never sent to the
backend; private/loopback/link-local ranges are always replaced with
`0.0.0.0`). Peer-event and local-metrics keys are written by the installer
with defaults; see [peers.md](docs/peers.md) and
[local-peer-metrics.md](docs/local-peer-metrics.md).

`api_srv` defaults to `_obpf._tcp.network.cardano.org`. Set it (or
`OPENBLOCKPERF_API_SRV`) to resolve a different SRV name. `api_url` skips
discovery and uses that base URL as-is.

### API endpoint discovery

The client no longer uses a hardcoded API hostname. Unless `api_url` /
`--api-url` is set, it resolves the DNS SRV record in `api_srv`. SRV targets
are used as returned FQDNs (the client does not append `.network.cardano.org`).
The Cardano network is only a URL path:

- Health: `GET https://{fqdn}:{port}/{network}/api/health`
- API: `https://{fqdn}:{port}/{network}/api/v0/registration/...` and `.../submit/...`

`blockperf run` (service mode) probes each target's health endpoint in parallel,
ranks healthy edges by lowest RTT, and uses the fastest. The full ranked list
is logged at INFO. If later API calls time out (8000ms by default, two extra
retries; both are configurable via `api_request_timeout_ms` and
`api_request_retries`), or an edge returns HTTP 5xx (for example 503 when its
queue is full), it fails over to the next ranked edge without probing health
again. HTTP 4xx do not fail over. When the list is exhausted it waits 30
seconds, re-resolves SRV, re-ranks, and starts again with the fastest. The
ranked list is also refreshed once a day.

One-shot commands (`register-ip`, `register-calidus`) probe SRV targets for
health, shuffle the healthy edges for load balancing, and fail over to the next
healthy edge on transport errors or HTTP 5xx.

The `--config` flag must appear before the subcommand. After an installer
setup, `blockperf` (the `/usr/local/bin` wrapper) exports `OPENBLOCKPERF_CONFIG`
to the installed `config.json`, so most CLI commands work without `--config`.
You can still pass `--config` explicitly to override. The installer can also
add `OPENBLOCKPERF_CONFIG` to the service user's shell profile if it is not
already defined.

### Service activity and common file locations

```shell
# Check service state
sudo systemctl status openblockperf.service

# Follow OpenBlockperf logs
sudo journalctl -fu openblockperf.service
```

## Registration

OpenBlockperf is built around a shared global view: distributed stake pool
operators submit relay-side block samples and peering events into a common
backend. In return, each contributing operator gets insights about their own
block propagation and relay connectivity. To contribute data, each stake pool
registers once and receives an API key. There are two ways to register for an ApiKey.

### Calidus Key Registration

Initial operator identification uses the
[Calidus Stake Pool Key](https://forum.cardano.org/t/new-calidus-pool-key-for-spos-and-services-interacting-with-pools/143812):

You can generate and register your own stake pools Calidus key for example
with this [SPO script](https://github.com/gitmachtl/scripts/blob/master/cardano/mainnet/15_calidusPoolKey.sh)
or by using the CNTools text UI (Pool > Calidus > ...)

During registration the `blockperf register-calidus` command POSTs to
`/registration/calidus/challenge`, signs the challenge with your Calidus key,
then POSTs to `/registration/calidus/submit`. The issued API key is assigned to
this Calidus key's stake pool(s). See cardano-foundation/openblockperf#34.

```bash
blockperf register-calidus --pool-id [your pools bech32 id] --calidus-skey [path to your calidus skey file]
```

### IP based registration

For public relay IP-bound registration (IPv4/IPv6 proofs as available), use:

```bash
blockperf --config /opt/cardano/openblockperf/config.json register-ip
```

On dual-stack hosts the client calls `/registration/ip/proof` once per address
family (forcing AF_INET / AF_INET6), then POSTs both short-lived proof tokens to
`/registration/ip` with the same `X-Hostname`. The resulting ApiKey is valid
from any of the proven public IPs. If a proof fails, registration falls back to
legacy single-stack binding (request source IP only) and warns that the other
family may get `401` until you re-run with `--update-ip` and both proofs.

`register-ip` also supports `--force-renewal` (issue a new API key, invalidating
the old one) and `--update-ip` (replace all IP bindings on an existing API key
with the newly proven set; requires `api_key` in config). These two flags are
mutually exclusive.

Relay-IP registration is intended for operators without stake-pool credentials
who want to participate with a single relay node.
For SPO-level participation across a whole pool infrastructure (multiple relays
reported as one entity), use a Calidus-registered API key.

You only need to run `register-calidus` and provide your Calidus skey once on
one of your relay nodes to obtain the API key for your stake pool. After that,
you can copy and use this API key on additional relay nodes.

## Uninstall

When openBlockperf is no longer needed, it can be completely removed using the `blockperf-install.sh --remove` parameter.
