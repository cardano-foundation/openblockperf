# Release checklist: v3.11.261202 (first stable musl)

Target date: 2026-12-02 (patch `261202`).  
Channel: https://github.com/cardano-foundation/openblockperf/releases

## 0. Preconditions

- [ ] `rust-dev` contains bootstrap + init wizard + musl release workflow +
      update notices (this work).
- [ ] `cargo test --locked` green locally.
- [ ] README + `docs/blockperf-install.md` describe the operator path.
- [ ] Repo default branch will be `main` (or release is tagged from the
      commit that lands on `main`).

## 1. Land on main today

1. Open PR `rust-dev` → `main` (or merge with your usual review).
2. Title suggestion: `OpenBlockPerf v3.11.261202: Rust client, musl bootstrap, init wizard`.
3. Merge when CI on the PR is green.
4. Pull `main` locally and confirm:
   ```bash
   git checkout main && git pull
   grep '^version' Cargo.toml   # 3.11.261202
   ```

## 2. Optional dry-run of release artifacts

On GitHub → Actions → **Release** → Run workflow:

- `dry_run: true`
- `date_patch: 261202` (or empty for “today UTC”)

Confirm artifacts:

- `blockperf-v3.11.261202-x86_64-unknown-linux-musl.tar.gz`
- `blockperf-v3.11.261202-aarch64-unknown-linux-musl.tar.gz`

Smoke: extract x86_64 archive, run `./blockperf version` → `openblockperf 3.11.261202`.

## 3. Cut the tag (publishes the GitHub Release)

From the merged `main` commit:

```shell
git tag -a v3.11.261202 -m "OpenBlockPerf 3.11.261202 (first stable musl client)"
git push origin v3.11.261202
```

- Tag push runs `.github/workflows/release.yml`.
- Job **publish** creates the GitHub Release and uploads tar.gz + `SHA256SUMS`.
- Confirm the release is **not** marked prerelease (no `-beta` in the tag).

## 4. Operator smoke (same day or next morning)

On a throwaway or relay host:

```shell
curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
bash blockperf-install.sh
# or unattended:
# sudo bash blockperf-install.sh --yes --node-kind haskell \
#   --node-systemd-unit cardano-node.service \
#   --node-unit-name cardano-tracer.service
blockperf doctor
systemctl status openblockperf
blockperf update --check
```

If GitHub “latest” still points at an old Python release until this tag is
newest non-prerelease, pin explicitly:

```shell
RELEASE_VERSION=3.11.261202 bash blockperf-install.sh --yes …
```

## 5. Announce

- Point operators at README quick start + release page.
- Note: day-2 upgrades via `blockperf update` (no shell).
- Haskell TraceOptions / Amaru logging links as required.

## Rollback

- Keep previous binary as `bin/blockperf.prev` after updates.
- Delete or mark the GitHub Release if assets are wrong; retag only with a
  new patch date (do not move `v3.11.261202` after operators may have pulled it).
