# CLI setup: doctor, init, update

Phase 4 moves setup and diagnostics into the Rust `blockperf` binary.
The shell installers stay as public entry points: they obtain and verify a
binary (or accept `LOCAL_BINARY` / `--binary`), then delegate.

## Decisions (2026-11-29)

1. Executable name stays `blockperf`; service stays `openblockperf.service`.
2. `blockperf doctor` is read-only and local: no registration, no telemetry.
3. `blockperf init` reuses doctor diagnostics and existing `register-*` commands.
4. `blockperf update` is the shared upgrade path (interactive, `--yes`, shell `--update`).
5. Node TraceOptions / `AMARU_LOG_JSON` + `AMARU_TRACE` change only with explicit
   `--apply-node-logging` approval (suggestions are always printed; node units
   are not rewritten by default). Doctor, init, and collector startup share one
   log-based readiness check (`src/node_logging.rs`).

## Config axes

| Field | Role |
|-------|------|
| `node_systemd_unit` | Cardano/Amaru node unit (discovery for init/doctor) |
| `node_unit_name` | Journal source unit when `tracer_log_file` is unset |
| `logfile_host_filter` | File-mode content filter (empty = accept all) |

Legacy file-mode configs that stored the host in `node_unit_name` migrate on
load into `logfile_host_filter`.

## doctor

```bash
# After install (uses OPENBLOCKPERF_CONFIG / install config when present)
blockperf doctor

# Before install / explicit probe
blockperf --config ./probe.json doctor --window 600 --max-lines 800
blockperf doctor --tracer-log-file /var/log/tracer.json --logfile-host-filter hh-hongkong
blockperf doctor --follow 30
```

Reports: source access, log format, detected node, peer/block signal counts,
whether a complete sample was observed, and node-logging readiness (Amaru
`trace.filter` / `AMARU_TRACE` with `amaru::openblockperf=debug`, Haskell
startup markers). Distinguishes **config error** vs **insufficient evidence**
in a quiet window; each actionable finding has a next step.

## init

```bash
sudo blockperf init --yes \
  --install-dir /opt/cardano/openblockperf \
  --node-kind haskell \
  --node-systemd-unit cardano-node.service \
  --node-unit-name cardano-tracer.service

sudo blockperf init --dry-run --node-kind amaru
```

Detects an existing install, reuses config/API key, prints a redacted plan and
systemd unit, then applies. Registration: run `blockperf register-ip` or
`register-calidus` when needed.

## update

```bash
blockperf update --check
sudo blockperf update --yes
sudo blockperf update --yes --version 0.1.0
sudo blockperf update --yes --local-artifact-dir ./dist --allow-replace-local
```

Official GitHub Releases are the default. Provenance is recorded under
`${INSTALL_DIR}/install-provenance.json`. Replacing a local/external binary
with an official artifact requires `--allow-replace-local`. Concurrent updates
are serialized; the previous binary is kept as `bin/blockperf.prev` and
restored if a restart startup check fails.

### Optional timer (off by default)

See [`contrib/systemd/openblockperf-update.timer`](../contrib/systemd/openblockperf-update.timer).
Do not enable until you have reviewed `blockperf update --check`. Doctor stays
usable offline; the collector unit stays unprivileged.

## Shell installer option deltas

Unattended flags (`--yes`, `--update`, `--reinstall`, `--binary` /
`LOCAL_BINARY`, `RELEASE_VERSION`) still work. `--update` now bootstraps a
binary if missing, then runs `blockperf update`. Prefer day-2 upgrades via
`blockperf update` directly. Full wizard install still writes config/unit in
Bash today and can call `blockperf init` for CLI-driven setup once the binary
is present (`obp_delegate_init` in the shared helpers).

## Real-relay gate

Run `blockperf doctor` on Haskell and Amaru relays (journal and file) and
record observations in [acceptance-evidence.md](acceptance-evidence.md) before
treating CLI-driven install as the default path. Bash remains the first-touch
bootstrap.
