#!/usr/bin/env bash
# Local release-style build with date patch version (MAJOR.MINOR.YYMMDD).
#
# Usage:
#   ./contrib/build-release.sh
#   ./contrib/build-release.sh --date 261203
#   ./contrib/build-release.sh --target x86_64-unknown-linux-gnu
#   ./contrib/build-release.sh --skip-tests

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DATE_ARGS=()
TARGET=""
SKIP_TESTS=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --date)
      DATE_ARGS=(--date "$2")
      shift 2
      ;;
    --target)
      TARGET="$2"
      shift 2
      ;;
    --skip-tests) SKIP_TESTS=1; shift ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

./contrib/set-version.sh "${DATE_ARGS[@]}"
VERSION="$(./contrib/set-version.sh --print "${DATE_ARGS[@]}")"

if [[ "$SKIP_TESTS" -eq 0 ]]; then
  cargo test --locked
fi

if [[ -n "$TARGET" ]]; then
  cargo build --release --locked --target "$TARGET"
  BIN="target/${TARGET}/release/blockperf"
else
  cargo build --release --locked
  BIN="target/release/blockperf"
fi

"$BIN" version
echo "build-release: ok version=${VERSION} binary=${BIN}"
