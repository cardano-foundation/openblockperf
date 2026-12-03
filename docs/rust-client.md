# OpenBlockPerf Rust client

Production client binary: `blockperf`. See also
[`rust-production.md`](rust-production.md).

## Build / test

```shell
cargo test --locked
cargo build --release --locked
./target/release/blockperf version
```

Shared golden JSON lives in [`../testdata/`](../testdata/).

## CLI

| Command | Status |
|---------|--------|
| `blockperf version` | implemented |
| `blockperf run` | implemented |
| `blockperf register-calidus` | implemented |
| `blockperf register-ip` | implemented |

Config: `--config` / `OPENBLOCKPERF_CONFIG` (JSON or YAML). Env vars use the
`OPENBLOCKPERF_*` prefix. Precedence: defaults &lt; file &lt; env &lt; CLI.
