# Archived Python OpenBlockPerf client

Historical reference only. The production client is the Rust binary `blockperf`
at the repository root. Existing PyPI releases of `openblockperf` remain
available as historical artifacts; we do not publish new Python packages from
this tree.

## Layout

- `src/openblockperf/` – former production package
- `tests/` – reference tests (golden fixtures in repo-root `testdata/`)
- `pyproject.toml`, `uv.lock` – packaging lockfile as last published
- `pypi-release.md`, `publish_pypi.md` – former PyPI notes (inactive)

## Run archived tests

From the repository root (requires Python >= 3.12 and a venv with the archived
package editable-installed):

```bash
cd archive/python
python -m venv .venv
source .venv/bin/activate   # Windows: .venv\Scripts\activate
pip install -e ".[dev]"
pytest
```

Fixtures resolve to `../../testdata` (repository root). Do not copy `testdata/`
into this archive.

## Operator note

New installs and upgrades use the shell installers at the repository root,
which install a verified Rust release binary. Do not `pip install openblockperf`
for new deployments.
