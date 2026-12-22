# CLI setup: doctor, init, update

Setup and diagnostics live in the Rust `blockperf` binary. The shell
installer is only the first-touch bootstrap: obtain and verify a binary
(or accept `LOCAL_BINARY` / `--from-source`), then hand off to `init`.

## Decisions

1. Executable name stays `blockperf`; service stays `openblockperf.service`.
2. `blockperf doctor` is read-only and local: no registration, no telemetry.
3. `blockperf init` is the config/systemd wizard (interactive by default).
4. `blockperf update` is the shared upgrade path (interactive, `--yes`, shell `--update`).
5. Node TraceOptions / `AMARU_LOG_JSON` + `AMARU_TRACE` change only with explicit
   `--apply-node-logging` approval (suggestions are always printed; node units
   are not rewritten by default).
6. Registration (`register-ip` / `register-calidus`) is never part of shell
   bootstrap. `blockperf init` may register via Calidus when `--pool-id` and
   `--calidus-skey` are set (or via the interactive prompt) and stores `api_key`
   in `config.json`.

## Config axes

| Field | Role |
|-------|------|
| `node_systemd_unit` | Selected node unit (`After=` / `BindsTo=` / `PartOf=` + discovery); prompt is kind-specific after `node_kind` |
| `node_unit_name` | Journal source unit when `tracer_log_file` is unset |
| `logfile_host_filter` | File-mode content filter (empty = accept all) |
| `local_addr` / `local_port` | Fallback when node listen derivation fails; hourly nodestats carry derived `listen_endpoints` |
| `obfuscate_internal_ips` | Extra addresses rewritten before submit (legacy key `obfuscate_ips` still loads) |
| `check_updates` | `off` \| `notify` (default) \| `auto` (attempt `blockperf update --yes` on newer stable) |
| `features.*` | Underscore names: `block_sample`, `peer_events`, `node_stats`, `host_stats`, `host_bench`, `peer_traceroute` (legacy compact names still load). `host_bench` is consent only; scores stay in `host-bench.json`. |

Legacy file-mode configs that stored the host in `node_unit_name` migrate on
load into `logfile_host_filter`.

## doctor

```shell
# After install (uses OPENBLOCKPERF_CONFIG / install config when present)
blockperf doctor

# Before install / explicit probe
blockperf --config ./probe.json doctor --window 600 --max-lines 800
blockperf doctor --tracer-log-file /var/log/tracer.json --logfile-host-filter hh-hongkong

# Follow the live log source for 30s (default) or N seconds
blockperf doctor --follow
blockperf doctor --follow 60
```

For Amaru journals, doctor also does a `journalctl --grep` pass for blocksample
markers (`header.announced` / `block.*` / `amaru::blockperf`), because a plain
tail of a few hundred lines is often only consensus DEBUG noise.

Reports: source access, log format, detected node, peer/block signal counts,
whether a complete sample was observed, node-logging readiness, and any config
keys the current client expects that the loaded file never stored.
Distinguishes **config error** vs **insufficient evidence** in a quiet window.

When startup markers are missing (common if the node was not restarted
recently), interactive doctor offers:

1. Restart the node unit, wait, and re-scan for startup + first block samples
2. Skip startup/version check; verify live block samples (and Haskell metrics)
3. Abort and keep the current findings

Unattended / non-TTY paths keep findings only (no restart prompt).

## init

Interactive wizard (default when bootstrap finishes without `--yes`):

```shell
sudo blockperf init
```

Prompts for node kind, kind-specific node systemd unit (with discovery),
journal vs logfile, network, node name, then each feature with a short
explainer (default Yes / opt-out), plus `check_updates`; runs doctor; prints
the planned unit (including `PartOf=` on the node); then applies config +
systemd.

Unattended:

```shell
sudo blockperf init --yes \
  --install-dir /opt/cardano/openblockperf \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service

sudo blockperf init --dry-run --node-kind amaru

# Unattended init skips the host bench unless --bench is passed
sudo blockperf init --yes --bench --node-kind haskell \
  --node-systemd-unit cardano-node.service
```

Registration: pass `--pool-id` / `--calidus-skey` to `init`, answer the
interactive Calidus prompt, or run `blockperf register-ip` /
`register-calidus` later. Successful registration writes `api_key` into the
install `config.json`.

## web-access-token

After registration, request a one-time token for the manage UI (SPO-scoped insights
for pools/relays bound to this API key). The token is printed once and is **not**
written to `config.json`. Issuing a new token invalidates any previous one for that
API key.

```shell
blockperf web-access-token
blockperf web-access-token --yes
```

Output includes `WEB_ACCESS_TOKEN=…` and
`MANAGE_URL=https://network.cardano.org/<network>/manage` (network from config).

## completions

Install shell tab-completion into a standard path (default shell: bash). Does **not**
dump the script unless you ask:

```shell
sudo blockperf completions          # bash → /etc/bash_completion.d/blockperf
blockperf completions zsh
blockperf completions fish
blockperf completions bash --stdout # print script only (for piping)
```

## update

```shell
blockperf update --check
sudo blockperf update
sudo blockperf update --yes
sudo blockperf update --yes --version 3.11.261202
sudo blockperf update --yes --allow-beta
sudo blockperf update --yes --local-artifact-dir ./dist --allow-replace-local
```

Official GitHub Releases (musl) are the default; latest **stable** only unless
`--allow-beta`. Provenance is recorded under
`${INSTALL_DIR}/install-provenance.json`. Concurrent updates are serialized;
the previous binary is kept as `bin/blockperf.prev`.
Interactive update (TTY, no `--yes`) asks for any missing config keys and
suggests defaults. `--yes` writes those defaults without asking.

`doctor` / `init` / other CLI commands print a banner when a newer stable
exists. The `run` service logs the same notice about every six hours.

### Optional timer (off by default)

See [`contrib/systemd/openblockperf-update.timer`](../contrib/systemd/openblockperf-update.timer).
Do not enable until you have reviewed `blockperf update --check`.

## Bootstrap relationship

```shell
sudo ./blockperf-install.sh          # binary + interactive init
sudo ./blockperf-install.sh --yes …  # binary + init --yes
sudo ./blockperf-install.sh --update # delegates to blockperf update
```

See [blockperf-install.md](blockperf-install.md).
