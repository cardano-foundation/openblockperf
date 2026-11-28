# Rust production client

**Status:** Rust is the production OpenBlockPerf client. The former Python
package lives under [`archive/python/`](../archive/python/) as a reference only.

**Decisions (2026-11-28)**

1. Replace (not dual): operators install the Rust `blockperf` binary.
2. Crate lives at the repository root (`Cargo.toml`, `src/`).
3. Shared golden JSON stays in [`testdata/`](../testdata/).
4. Installers download verified GitHub Release assets (or a local binary).
5. Existing PyPI releases remain historical; no new Python publishes from this
   repo.
6. First public tag/release is cut by maintainers after review.

## Build

```bash
cargo test --locked
cargo build --release --locked
```

Binary: `target/release/blockperf`.

## Staging / relay checks

Some checks need a real relay or staging API. See the acceptance evidence
table in the upgrade guide. A green `systemctl status` alone is not enough.
