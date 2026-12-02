# Versioning (date patch)

Product versions are SemVer-shaped **`MAJOR.MINOR.YYMMDD`** where the patch
is a UTC calendar date (`YYMMDD`). Example: `3.0.261202` is 2026-12-02.

`MAJOR.MINOR` is the product series in `Cargo.toml`. Release builds stamp the
patch from the UTC date (or from the Git tag).

## Local

```bash
# Stamp today's UTC date into Cargo.toml + Cargo.lock, then test + release build
./contrib/build-release.sh

# Explicit date
./contrib/build-release.sh --date 261203

# Stamp only
./contrib/set-version.sh
./contrib/set-version.sh --print          # e.g. 3.0.261202
./contrib/set-version.sh --from-tag v3.0.261202
```

Commit the stamped `Cargo.toml` / `Cargo.lock` when you want the tree to match
the release tag. CI also stamps at build time so a tag alone is enough.

## GitHub Releases

1. Tag **`vMAJOR.MINOR.YYMMDD`** matching the series in `Cargo.toml`
   (example: `v3.0.261202`) and push the tag.
2. `.github/workflows/release.yml` runs `contrib/set-version.sh --from-tag`,
   builds `x86_64` + `aarch64`, and publishes the GitHub Release.
3. `workflow_dispatch` dry-run stamps **today UTC** (optional `date_patch`
   input) and packages artifacts without publishing.

Tag series must match `Cargo.toml` major.minor. Patch must be six digits.

## Notes

- One public release per UTC day is the intended cadence for a given series.
- CI (`ci.yml`) does not rewrite the version; it tests the committed tree.
- Installers pin with `RELEASE_VERSION=3.0.YYMMDD` once that tag exists.
