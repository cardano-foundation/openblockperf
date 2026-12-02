#!/usr/bin/env bash
# Stamp Cargo package version as MAJOR.MINOR.YYMMDD (UTC date patch).
#
# Usage:
#   ./contrib/set-version.sh              # today UTC → e.g. 3.0.261202
#   ./contrib/set-version.sh --date 261203
#   ./contrib/set-version.sh --from-tag v3.0.261202
#   ./contrib/set-version.sh --print      # print version only (no write)
#   ./contrib/set-version.sh --print-date # print YYMMDD only
#
# MAJOR.MINOR are taken from the current Cargo.toml version (patch ignored).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_TOML="${ROOT}/Cargo.toml"
CARGO_LOCK="${ROOT}/Cargo.lock"

die() { echo "set-version: $*" >&2; exit 1; }

read_cargo_version() {
  sed -nE 's/^version = "([^"]+)".*/\1/p' "${CARGO_TOML}" | head -n1
}

major_minor_of() {
  local v="$1"
  [[ "$v" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] \
    || die "expected MAJOR.MINOR.PATCH, got: $v"
  echo "${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
}

utc_yymmdd() {
  date -u +%y%m%d
}

validate_yymmdd() {
  local d="$1"
  [[ "$d" =~ ^[0-9]{6}$ ]] || die "date patch must be YYMMDD (6 digits), got: $d"
}

MODE="stamp"
DATE_PATCH=""
FROM_TAG=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --print) MODE="print"; shift ;;
    --print-date) MODE="print-date"; shift ;;
    --date)
      [[ $# -ge 2 ]] || die "--date requires YYMMDD"
      DATE_PATCH="$2"
      shift 2
      ;;
    --from-tag)
      [[ $# -ge 2 ]] || die "--from-tag requires vMAJOR.MINOR.YYMMDD"
      FROM_TAG="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *)
      die "unknown argument: $1"
      ;;
  esac
done

CURRENT="$(read_cargo_version)"
[[ -n "$CURRENT" ]] || die "could not read version from Cargo.toml"
SERIES="$(major_minor_of "$CURRENT")"

if [[ -n "$FROM_TAG" ]]; then
  TAG="${FROM_TAG#v}"
  [[ "$TAG" =~ ^([0-9]+)\.([0-9]+)\.([0-9]{6})$ ]] \
    || die "tag must be vMAJOR.MINOR.YYMMDD, got: $FROM_TAG"
  SERIES="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
  DATE_PATCH="${BASH_REMATCH[3]}"
  CURRENT_SERIES="$(major_minor_of "$CURRENT")"
  [[ "$SERIES" == "$CURRENT_SERIES" ]] \
    || die "tag series $SERIES does not match Cargo.toml series $CURRENT_SERIES"
fi

if [[ -z "$DATE_PATCH" ]]; then
  DATE_PATCH="$(utc_yymmdd)"
fi
validate_yymmdd "$DATE_PATCH"

NEW_VERSION="${SERIES}.${DATE_PATCH}"

if [[ "$MODE" == "print-date" ]]; then
  echo "$DATE_PATCH"
  exit 0
fi

if [[ "$MODE" == "print" ]]; then
  echo "$NEW_VERSION"
  exit 0
fi

# Cargo.toml [package] version (first occurrence only).
python3 - "$CARGO_TOML" "$NEW_VERSION" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
new = sys.argv[2]
text = path.read_text()
out, n = re.subn(
    r'(?m)^(version = ")[^"]+(")',
    rf'\g<1>{new}\g<2>',
    text,
    count=1,
)
if n != 1:
    raise SystemExit(f"expected one package version line in {path}, got {n}")
path.write_text(out)
PY

# Cargo.lock root package version for openblockperf.
if [[ -f "$CARGO_LOCK" ]]; then
  python3 - "$CARGO_LOCK" "$NEW_VERSION" <<'PY'
import pathlib, re, sys
path = pathlib.Path(sys.argv[1])
new = sys.argv[2]
text = path.read_text()
pattern = re.compile(
    r'(?ms)(^\[\[package\]\]\nname = "openblockperf"\nversion = ")[^"]+(")',
)
out, n = pattern.subn(rf'\g<1>{new}\g<2>', text, count=1)
if n != 1:
    raise SystemExit(f"expected one openblockperf package stanza in {path}, got {n}")
path.write_text(out)
PY
fi

echo "set-version: ${CURRENT} -> ${NEW_VERSION}"
