# Log readers

The client reads Cardano node / tracer logs as JSON lines. Two transports
share the same `NodeLogReader` trait in `src/logreader.rs`:

| Transport | When | Implementation |
|-----------|------|----------------|
| journald | `tracer_log_file` unset | `JournalCtlLogReader` (`journalctl -f --unit …`) |
| logfile | `tracer_log_file` set to a path | `FileLogReader` (tail, rotate, truncate) |

Selection is `make_log_reader(tracer_log_file, node_unit_name)`. Same event
parse path for Haskell and Amaru once a line is in; only the source differs.

OpenBlockPerf does not support the pre-10.6 legacy tracing system. Use the
new tracing system / `cardano-tracer`, or Amaru JSON traces. See
[New tracing System](https://developers.cardano.org/docs/operators/monitoring/new-tracing-system/cardano-tracer/#cardano-tracer).

## JournalCtlLogReader

Spawns `journalctl` for the configured systemd unit (`node_unit_name`, e.g.
`cardano-tracer` or `amaru.service`). Follows from `--since now`. Real
journal end-to-end against a relay stays an operator / staging check; CI
covers the shared collectors via file mode plus the selection helpers above.

## FileLogReader

Set `tracer_log_file` to an absolute JSON logfile path (cardano-tracer file
backend or node / Amaru file sink). The reader tails that path, follows
rename/create and copytruncate rotation, and parses one JSON object per line.

**Unit / line filter:** `node_unit_name` is a content filter (not a systemd
lookup) when the path is set:

- Empty `node_unit_name` → accept every JSON line (typical Amaru logfile).
- Otherwise: match `unit` / `syslog_identifier` fields, else require the
  raw line to contain `node_unit_name` (often the tracer JSON `host`).
- Do not leave a systemd unit like `cnode.service` as the filter unless that
  string appears in each log line; otherwise every line is skipped.

On connect, live tailing seeks to EOF (only new lines after start). Historical
replay helpers still search for the startup marker
`"ns":"Net.Server.Local.Started"` in the active file.

See [Installer Guide](blockperf-install.md#switching-an-existing-install-to-logfile-mode)
and [Trace Options](blockperf-traceoptions.md#logfile-mode-and-node_unit_name)
for operator configuration.
