# Log readers

The client reads Cardano node / tracer logs as JSON lines. Two transports
share the same `NodeLogReader` trait in `src/logreader.rs`:

| Transport | When | Implementation |
|-----------|------|----------------|
| journald | `tracer_log_file` unset | `JournalCtlLogReader` (`journalctl -f --unit …`) |
| logfile | `tracer_log_file` set to a path | `FileLogReader` (tail, rotate, truncate) |

Selection is `make_log_reader(tracer_log_file, journal_unit, logfile_host_filter)`.
Same event parse path for Haskell and Amaru once a line is in; only the source
differs. Config axes: `node_unit_name` (journal), `logfile_host_filter` (file),
`node_systemd_unit` (node discovery for init/doctor).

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

**Host / line filter:** `logfile_host_filter` is the content filter when the
path is set:

- Empty → accept every JSON line (typical Amaru logfile).
- Otherwise: match `unit` / `syslog_identifier` fields, else require the
  raw line to contain the filter string (often the tracer JSON `host`).
- Keep `node_unit_name` as the journal unit even in file mode so switching
  transports does not scramble discovery.

On connect, live tailing seeks to EOF (only new lines after start). Historical
replay helpers still search for the startup marker
`"ns":"Net.Server.Local.Started"` in the active file.

See [Installer Guide](blockperf-install.md#switching-an-existing-install-to-logfile-mode)
and [Trace Options](blockperf-traceoptions.md#logfile-mode-and-node_unit_name)
for operator configuration.
