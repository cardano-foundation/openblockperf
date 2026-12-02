#!/usr/bin/env bash
# Stamp Cargo package version as MAJOR.MINOR.YYMMDD[-pre] (UTC date patch).
#
# Usage:
#   ./contrib/set-version.sh              # today UTC → e.g. 3.11.261202
#   ./contrib/set-version.sh --date 261203
#   ./contrib/set-version.sh --from-tag v3.11.261202
#   ./contrib/set-version.sh --from-tag v3.12.270315-beta
#   ./contrib/set-version.sh --print      # print version only (no write)
#   ./contrib/set-version.sh --print-date # print YYMMDD only
#
# MAJOR.MINOR are taken from the current Cargo.toml version (patch/pre ignored),
# unless --from-tag supplies a full tag (series must still match Cargo.toml).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_TOML="${ROOT}/Cargo.toml"
CARGO_LOCK="${ROOT}/Cargo.lock"

die() { echo "set-version: $*" >&2; exit 1; }

read_cargo_version() {
  sed -nE 's/^version = "([^"]+)".*/\1/p' "${CARGO_TOML}" | head -n1
}

# Strip optional -pre; return MAJOR.MINOR from MAJOR.MINOR.PATCH[-pre]
major_minor_of() {
  local v="$1" base
  base="${v%%-*}"
  [[ "$base" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] \
    || die "expected MAJOR.MINOR.PATCH[-pre], got: $v"
  echo "${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
}

utc_yymmdd() {
  date -u +%y%m%d
}

validate_yymmdd() {
  local d="$1"
  [[ "$d" =~ ^[0-9]{6}$ ]] || die "date patch must be YYMMDD (6 digits), got: $d"
}

# Parse vMAJOR.MINOR.YYMMDD[-pre] → prints: SERIES DATE_PATCH PRE
parse_tag() {
  local raw="${1#v}"
  if [[ "$raw" =~ ^([0-9]+)\.([0-9]+)\.([0-9]{6})(-[A-Za-z0-9.]+)?$ ]]; then
    echo "${BASH_REMATCH[1]}.${BASH_REMATCH[2]}"
    echo "${BASH_REMATCH[3]}"
    echo "${BASH_REMATCH[4]#\-}"
  else
    die "tag must be vMAJOR.MINOR.YYMMDD[-pre], got: $1"
  fi
}

MODE="stamp"
DATE_PATCH=""
FROM_TAG=""
PRE_RELEASE=""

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
      [[ $# -ge 2 ]] || die "--from-tag requires vMAJOR.MINOR.YYMMDD[-pre]"
      FROM_TAG="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,14p' "$0"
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
  mapfile -t PARSED < <(parse_tag "$FROM_TAG")
  SERIES="${PARSED[0]}"
  DATE_PATCH="${PARSED[1]}"
  PRE_RELEASE="${PARSED[2]:-}"
  CURRENT_SERIES="$(major_minor_of "$CURRENT")"
  [[ "$SERIES" == "$CURRENT_SERIES" ]] \
    || die "tag series $SERIES does not match Cargo.toml series $CURRENT_SERIES"
fi

if [[ -z "$DATE_PATCH" ]]; then
  DATE_PATCH="$(utc_yymmdd)"
fi
validate_yymmdd "$DATE_PATCH"

NEW_VERSION="${SERIES}.${DATE_PATCH}"
if [[ -n "$PRE_RELEASE" ]]; then
  NEW_VERSION="${NEW_VERSION}-${PRE_RELEASE}"
fi

if [[ "$MODE" == "print-date" ]]; then
  echo "$DATE_PATCH"
  exit 0
fi

if [[ "$MODE" == "print" ]]; then
  # With --from-tag / explicit rebuild inputs, print the computed version.
  # Otherwise report Cargo.toml as-is so a prior stamp that included -beta
  # (or other pre) is not stripped when CI runs `--print` after `--from-tag`.
  if [[ -n "$FROM_TAG" ]]; then
    echo "$NEW_VERSION"
  else
    echo "$CURRENT"
  fi
  exit 0
fi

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
