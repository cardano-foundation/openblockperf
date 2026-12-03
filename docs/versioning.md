# Versioning

Product versions are SemVer-shaped **`MAJOR.MINOR.YYMMDD`** with an optional
pre-release suffix.

| Part | Meaning | Example |
|------|---------|---------|
| Major | OpenBlockPerf v3 product line (long-lived) | `3` |
| Minor | Cardano **network protocol** version | `11` → `3.11.*` |
| Patch | UTC calendar date `YYMMDD` | `261202` (2026-12-02) |
| Pre | optional `-beta` (or `-beta.N`) for next-protocol / experimental builds | `3.12.270315-beta` |

Examples: `3.11.261202` (stable), `3.12.270315-beta` (beta; not selected as
“latest” unless the operator opts in).

## Local

```shell
# Stamp today's UTC date into Cargo.toml + Cargo.lock, then test + release build
./contrib/build-release.sh

# Explicit date
./contrib/build-release.sh --date 261203

# Stamp only
./contrib/set-version.sh
./contrib/set-version.sh --print          # e.g. 3.11.261202
./contrib/set-version.sh --from-tag v3.11.261202
./contrib/set-version.sh --from-tag v3.12.270315-beta
```

Commit the stamped `Cargo.toml` / `Cargo.lock` when you want the tree to match
the release tag. CI also stamps at build time so a tag alone is enough.

## GitHub Releases

Official channel: https://github.com/cardano-foundation/openblockperf/releases

1. Tag **`vMAJOR.MINOR.YYMMDD`** (or `…-beta`) matching the series in
   `Cargo.toml` and push the tag.
2. `.github/workflows/release.yml` stamps the version, builds **musl**
   Linux binaries for `x86_64` and `aarch64`, and publishes the GitHub Release
   with `SHA256SUMS`. Tags containing `-beta` are marked prerelease.
3. `workflow_dispatch` dry-run stamps today UTC (optional `date_patch`) and
   packages artifacts without publishing.

Asset names (example):

```text
blockperf-v3.11.261202-x86_64-unknown-linux-musl.tar.gz
blockperf-v3.11.261202-aarch64-unknown-linux-musl.tar.gz
SHA256SUMS
```

Installer / `blockperf update` defaults to the latest **stable** release.
Beta requires an explicit operator flag (`--allow-beta`).

## Notes

- One public stable release per UTC day is the intended cadence for a given
  protocol minor.
- CI (`ci.yml`) does not rewrite the version; it tests the committed tree.
- Pin installs with `RELEASE_VERSION=3.11.261202` once that tag exists.
