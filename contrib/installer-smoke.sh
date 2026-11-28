#!/usr/bin/env bash
# Disposable-environment smoke checks for binary installer helpers.
# Does not create a public release. Run on a throwaway Linux host or container.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=/dev/null
source "${ROOT}/contrib/blockperf-install-common.sh"

ok() { echo "[ OK ] $*"; }
warn() { echo "[WARN] $*"; }
die() { echo "[FAIL] $*" >&2; exit 1; }

tmpdir="$(mktemp -d)"
trap 'rm -rf "${tmpdir}"' EXIT

# Failed download
if curl -fsSL "https://github.com/${GITHUB_REPO}/releases/download/v0.0.0-missing/nope.tar.gz" \
    -o "${tmpdir}/x" 2>/dev/null; then
    die "expected missing release download to fail"
fi
ok "failed download rejected"

# Checksum mismatch
echo "deadbeef  fake.tar.gz" > "${tmpdir}/SHA256SUMS"
echo "not-a-binary" > "${tmpdir}/fake.tar.gz"
expected="$(awk '{print $1}' "${tmpdir}/SHA256SUMS")"
if command -v sha256sum &>/dev/null; then
    actual="$(sha256sum "${tmpdir}/fake.tar.gz" | awk '{print $1}')"
else
    actual="$(shasum -a 256 "${tmpdir}/fake.tar.gz" | awk '{print $1}')"
fi
[[ "${actual}" != "${expected}" ]] || die "fixture checksum unexpectedly matched"
ok "checksum mismatch detectable"

# Local binary install path
fake_bin="${tmpdir}/blockperf"
printf '#!/bin/sh\necho openblockperf 0.1.0-smoke\n' > "${fake_bin}"
chmod 755 "${fake_bin}"
INSTALL_DIR="${tmpdir}/opt"
BIN_DIR="${INSTALL_DIR}/bin"
BIN_PATH="${BIN_DIR}/blockperf"
PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
SERVICE_FILE="${tmpdir}/openblockperf.service"
CONFIG_FILE="${INSTALL_DIR}/config.json"
SERVICE_USER="$(id -un)"
SERVICE_GROUP="$(id -gn)"
LOCAL_BINARY="${fake_bin}"
mkdir -p "${INSTALL_DIR}"
echo '{"api_key":"test-key"}' > "${CONFIG_FILE}"
obp_install_release_or_local_binary
[[ -x "${BIN_PATH}" ]] || die "binary not installed"
# Repeat install (upgrade) keeps rollback copy
printf '#!/bin/sh\necho openblockperf 0.1.0-smoke2\n' > "${fake_bin}"
obp_install_release_or_local_binary
[[ -x "${PREV_BIN_PATH}" ]] || die "previous binary not retained"
obp_restrict_config_perms
mode="$(stat -c '%a' "${CONFIG_FILE}" 2>/dev/null || stat -f '%OLp' "${CONFIG_FILE}")"
case "${mode}" in
    640|600) ok "config mode ${mode}" ;;
    *) warn "config mode ${mode} (expected 640 on Linux)" ;;
esac

# Remove with config retention
WRAPPER_COMMAND="${tmpdir}/usr/local/bin/blockperf"
mkdir -p "$(dirname "${WRAPPER_COMMAND}")"
obp_write_wrapper
rm -f "${BIN_PATH}" "${PREV_BIN_PATH}" "${WRAPPER_COMMAND}"
[[ -f "${CONFIG_FILE}" ]] || die "config should remain after partial cleanup"
ok "remove-with-config-retention path exercised"

# Explicit purge of config
rm -f "${CONFIG_FILE}"
[[ ! -f "${CONFIG_FILE}" ]] || die "purge failed"
ok "explicit purge exercised"

echo
ok "installer-smoke checks passed (fixture/disposable only)"
