#!/usr/bin/env bash
# Disposable-host smoke: local artifact update + .prev retention.
# Usage (from a built tree on Linux):
#   ./contrib/installer-update-smoke.sh /path/to/blockperf /tmp/obpf-smoke
set -euo pipefail

BIN="${1:?path to blockperf binary}"
ROOT="${2:-/tmp/obpf-update-smoke}"
ARTS="${ROOT}/arts"
INSTALL="${ROOT}/install"

rm -rf "${ROOT}"
mkdir -p "${ARTS}" "${INSTALL}/bin"
cp -a "${BIN}" "${ARTS}/blockperf"
cp -a "${BIN}" "${INSTALL}/bin/blockperf"
chmod 755 "${INSTALL}/bin/blockperf" "${ARTS}/blockperf"

cat > "${INSTALL}/install-provenance.json" <<EOF
{"source":"official-release","version":"0.0.9","tag":"v0.0.9"}
EOF

"${BIN}" update --install-dir "${INSTALL}" --local-artifact-dir "${ARTS}" --yes --allow-replace-local
test -f "${INSTALL}/bin/blockperf.prev"
test -f "${INSTALL}/install-provenance.json"
echo "ok: update smoke under ${INSTALL}"
