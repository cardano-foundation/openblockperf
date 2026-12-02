#!/usr/bin/env bash
# Thin Amaru entrypoint: same bootstrap as blockperf-install.sh with node-kind=amaru.
# Prefer the unified installer; this shim keeps old curl URLs working.
set -euo pipefail

HERE="${BASH_SOURCE[0]:-}"
if [[ -n "${HERE}" && -f "${HERE}" ]]; then
    SCRIPT_DIR="$(cd "$(dirname "${HERE}")" && pwd)"
    if [[ -f "${SCRIPT_DIR}/blockperf-install.sh" ]]; then
        exec bash "${SCRIPT_DIR}/blockperf-install.sh" --node-kind amaru "$@"
    fi
fi

GITHUB_REPO="${GITHUB_REPO:-cardano-foundation/openblockperf}"
REMOTE="https://raw.githubusercontent.com/${GITHUB_REPO}/main/blockperf-install.sh"
echo "Fetching unified bootstrap from ${REMOTE}" >&2
exec bash <(curl -fsSL "${REMOTE}") --node-kind amaru "$@"
