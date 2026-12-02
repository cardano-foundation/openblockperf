# Shared golden fixtures

JSON (and small text) fixtures consumed by Rust `cargo test`
(`openblockperf::load_testdata_json`). The archived Python suite under
`archive/python/tests/` also resolves this directory.

When changing event parse, peer FSM, or API payload shape, update the matching
file here.

Amaru fixtures under `amaru/` use synthetic documentation-range addresses
(for example `203.0.113.0/24`), not captured public relay IPs. Scrape contract:
Amaru #1683 `amaru::blockperf` DEBUG steps.
