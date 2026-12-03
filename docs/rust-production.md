# Rust production client

**Status:** Rust is the production OpenBlockPerf client. The former Python
package lives under [`archive/python/`](../archive/python/) as a reference only.

**Decisions (2026-11-28 / 2026-11-29)**

1. Replace (not dual): operators install the Rust `blockperf` binary.
2. Crate lives at the repository root (`Cargo.toml`, `src/`).
3. Shared golden JSON stays in [`testdata/`](../testdata/).
4. Installers download verified GitHub Release assets (or a local binary).
5. Existing PyPI releases remain historical; no new Python publishes from this
   repo.
6. Product / crate version for this Rust platform re-implementation: **3.0.0**
   (`CARGO_PKG_VERSION` / `blockperf version`). First public GitHub tag is
   still cut by maintainers after Linux field evidence (`v3.0.0`).

## Build

```shell
cargo test --locked
cargo build --release --locked
```

Binary: `target/release/blockperf`.

## Matrix (Haskell / Amaru × journal / file)

Fixture CI covers both node kinds on **file** transport and the journal vs
file reader selection. Journal end-to-end stays staging/relay (same collectors
once lines arrive). Details: [acceptance-evidence.md](acceptance-evidence.md),
[logreader.md](logreader.md).

## CLI setup (Phase 4)

`blockperf doctor`, `init`, and `update` live in the binary. Shell installers
bootstrap/verify and delegate. See [blockperf-cli-setup.md](blockperf-cli-setup.md).

## Staging / relay checks

First real-relay checks for phases 1–3 should run via `blockperf doctor` and
be recorded in the acceptance table before treating CLI init as the default
path. A green `systemctl status` alone is not enough.
