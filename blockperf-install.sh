#!/usr/bin/env bash
# blockperf-install.sh — thin bootstrap for the OpenBlockPerf Rust client
#
# Shell owns only what must be local prep:
#   1. root / Linux / arch checks
#   2. minimal OS packages (curl, jq, systemd, ca-certificates)
#   3. download+verify latest GitHub release binary, OR LOCAL_BINARY / --from-source
#   4. install binary + PATH wrapper + service user
#   5. hand off to `blockperf init` (interactive wizard, or --yes unattended)
#
# Config, log-source decisions, systemd unit After=/PartOf=, and registration
# live in the Rust binary (`blockperf init` / `doctor` / `register-*`).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh | sudo bash
#   sudo ./blockperf-install.sh
#   sudo ./blockperf-install.sh --yes --node-kind haskell --node-systemd-unit cardano-node.service
#   sudo ./blockperf-install.sh --from-source
#   sudo LOCAL_BINARY=./target/release/blockperf ./blockperf-install.sh --yes
#   sudo ./blockperf-install.sh --update
#   sudo ./blockperf-install.sh --remove
#
set -euo pipefail

INSTALLER_VERSION="0.4.0"
GITHUB_REPO="${GITHUB_REPO:-cardano-foundation/openblockperf}"
INSTALLER_REMOTE_URL="${INSTALLER_REMOTE_URL:-https://raw.githubusercontent.com/${GITHUB_REPO}/main/blockperf-install.sh}"

INSTALL_DIR="${INSTALL_DIR:-/opt/cardano/openblockperf}"
RELEASE_VERSION="${RELEASE_VERSION:-}"
LOCAL_BINARY="${LOCAL_BINARY:-}"
SERVICE_USER="${SERVICE_USER:-openblockperf}"
SERVICE_GROUP="${SERVICE_GROUP:-${SERVICE_USER}}"
SERVICE_FILE="${SERVICE_FILE:-/etc/systemd/system/openblockperf.service}"
WRAPPER_COMMAND="${WRAPPER_COMMAND:-/usr/local/bin/blockperf}"
FROM_SOURCE="false"
MODE="install"   # install | update | remove
ASSUME_YES="false"
DRY_RUN="false"
PURGE_CONFIG="false"
SKIP_INIT="false"
LOCAL_BUILD_FLAG="false"

# Forwarded to `blockperf init`
NODE_KIND="${NODE_KIND:-}"
NODE_SYSTEMD_UNIT="${NODE_SYSTEMD_UNIT:-}"
NODE_UNIT_NAME="${NODE_UNIT_NAME:-}"
TRACER_LOG_FILE="${TRACER_LOG_FILE:-}"
LOGFILE_HOST_FILTER="${LOGFILE_HOST_FILTER:-}"
NETWORK="${NETWORK:-}"
NODE_NAME="${NODE_NAME:-}"
API_KEY="${OPENBLOCKPERF_API_KEY:-}"

BIN_DIR="${INSTALL_DIR}/bin"
BIN_PATH="${BIN_DIR}/blockperf"
PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
CONFIG_FILE="${INSTALL_DIR}/config.json"
PREV_SERVICE_FILE="${SERVICE_FILE}.prev"

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[0;33m'; BOLD='\033[1m'; NC='\033[0m'
ok()   { echo -e "${GREEN}[ OK ]${NC} $*"; }
info() { echo -e "${BOLD}[ .. ]${NC} $*"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
die()  { echo -e "${RED}[FAIL]${NC} $*" >&2; exit 1; }

usage() {
    cat <<EOF
OpenBlockPerf bootstrap ${INSTALLER_VERSION}

  --install          Download/install binary and run blockperf init (default)
  --update           Upgrade managed binary via blockperf update
  --remove           Stop unit, remove binary/wrapper/unit (keeps config unless --purge-config)
  --yes              Non-interactive (forwarded to init/update)
  --dry-run          Bootstrap binary prep only; init runs with --dry-run
  --from-source      Clone/build with cargo instead of GitHub release
  --binary PATH      Use an existing local binary (same as LOCAL_BINARY=)
  --skip-init        Install binary only; do not run blockperf init
  --purge-config     With --remove, also delete config.json
  --install-dir DIR  Default ${INSTALL_DIR}
  --user-context U   Service user (default ${SERVICE_USER})
  --node-kind KIND   haskell|amaru (forwarded to init)
  --node-systemd-unit UNIT
  --node-unit-name UNIT
  --tracer-log-file PATH
  --logfile-host-filter FILTER
  --network NET      mainnet|preprod|preview
  --node-name NAME
  --api-key KEY      Or set OPENBLOCKPERF_API_KEY
  --version          Print bootstrap version
  -h, --help         This help

Environment: INSTALL_DIR RELEASE_VERSION LOCAL_BINARY GITHUB_REPO SERVICE_USER
EOF
}

parse_args() {
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --install) MODE="install"; shift ;;
            --update) MODE="update"; shift ;;
            --remove) MODE="remove"; shift ;;
            --reinstall) MODE="install"; shift ;; # synonym: re-run bootstrap + init
            --yes|-y) ASSUME_YES="true"; shift ;;
            --dry-run) DRY_RUN="true"; shift ;;
            --from-source) FROM_SOURCE="true"; LOCAL_BUILD_FLAG="true"; shift ;;
            --binary)
                [[ $# -ge 2 ]] || die "--binary requires a path"
                LOCAL_BINARY="$2"; LOCAL_BUILD_FLAG="true"; shift 2 ;;
            --skip-init) SKIP_INIT="true"; shift ;;
            --purge-config) PURGE_CONFIG="true"; shift ;;
            --install-dir)
                [[ $# -ge 2 ]] || die "--install-dir requires a path"
                INSTALL_DIR="$2"
                BIN_DIR="${INSTALL_DIR}/bin"
                BIN_PATH="${BIN_DIR}/blockperf"
                PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
                CONFIG_FILE="${INSTALL_DIR}/config.json"
                shift 2 ;;
            --user-context)
                [[ $# -ge 2 ]] || die "--user-context requires a username"
                SERVICE_USER="$2"; SERVICE_GROUP="${SERVICE_GROUP:-$2}"; shift 2 ;;
            --node-kind)
                [[ $# -ge 2 ]] || die "--node-kind requires haskell|amaru"
                NODE_KIND="$2"; shift 2 ;;
            --node-systemd-unit)
                [[ $# -ge 2 ]] || die "--node-systemd-unit requires a unit name"
                NODE_SYSTEMD_UNIT="$2"; shift 2 ;;
            --node-unit-name)
                [[ $# -ge 2 ]] || die "--node-unit-name requires a unit name"
                NODE_UNIT_NAME="$2"; shift 2 ;;
            --tracer-log-file)
                [[ $# -ge 2 ]] || die "--tracer-log-file requires a path"
                TRACER_LOG_FILE="$2"; shift 2 ;;
            --logfile-host-filter)
                [[ $# -ge 2 ]] || die "--logfile-host-filter requires a value"
                LOGFILE_HOST_FILTER="$2"; shift 2 ;;
            --network)
                [[ $# -ge 2 ]] || die "--network requires mainnet|preprod|preview"
                NETWORK="$2"; shift 2 ;;
            --node-name)
                [[ $# -ge 2 ]] || die "--node-name requires a label"
                NODE_NAME="$2"; shift 2 ;;
            --api-key)
                [[ $# -ge 2 ]] || die "--api-key requires a value"
                API_KEY="$2"; shift 2 ;;
            --version) echo "${INSTALLER_VERSION}"; exit 0 ;;
            -h|--help) usage; exit 0 ;;
            *) die "unknown argument: $1 (try --help)" ;;
        esac
    done
}

require_root_linux() {
    [[ "$(uname -s)" == "Linux" ]] || die "This bootstrap supports Linux only."
    if [[ "$(id -u)" -ne 0 ]]; then
        command -v sudo &>/dev/null || die "Run as root or install sudo."
        die "Re-run with sudo: sudo $0 $*"
    fi
}

detect_pkg_family() {
    if command -v apt-get &>/dev/null; then echo debian
    elif command -v dnf &>/dev/null || command -v yum &>/dev/null; then echo rhel
    else echo other
    fi
}

ensure_packages() {
    local need=()
    command -v curl &>/dev/null || need+=(curl)
    command -v jq &>/dev/null || need+=(jq)
    command -v systemctl &>/dev/null || need+=(systemd)
    command -v tar &>/dev/null || need+=(tar)
    command -v sha256sum &>/dev/null || command -v shasum &>/dev/null || need+=(coreutils)
    if [[ "${FROM_SOURCE}" == "true" ]]; then
        command -v git &>/dev/null || need+=(git)
    fi
    [[ ${#need[@]} -eq 0 ]] && return 0

    local family
    family="$(detect_pkg_family)"
    info "Missing packages: ${need[*]}"
    if [[ "${ASSUME_YES}" != "true" ]]; then
        read -r -p "Install missing packages now? [y/N] " ans || true
        [[ "${ans,,}" == "y" || "${ans,,}" == "yes" ]] || die "Install ${need[*]} and re-run."
    fi
    case "${family}" in
        debian)
            apt-get update -y
            DEBIAN_FRONTEND=noninteractive apt-get install -y "${need[@]}" ca-certificates
            ;;
        rhel)
            if command -v dnf &>/dev/null; then
                dnf install -y "${need[@]}" ca-certificates
            else
                yum install -y "${need[@]}" ca-certificates
            fi
            ;;
        *)
            die "Cannot auto-install packages on this OS. Install: ${need[*]}"
            ;;
    esac
}

# shellcheck source=/dev/null
load_common() {
    local here script_dir remote
    here="${BASH_SOURCE[0]:-}"
    if [[ -n "${here}" && -f "${here}" ]]; then
        script_dir="$(cd "$(dirname "${here}")" && pwd)"
        if [[ -f "${script_dir}/contrib/blockperf-install-common.sh" ]]; then
            # shellcheck disable=SC1091
            source "${script_dir}/contrib/blockperf-install-common.sh"
            return 0
        fi
    fi
    # curl|bash: fetch shared helpers from the same ref as this script when possible.
    remote="https://raw.githubusercontent.com/${GITHUB_REPO}/main/contrib/blockperf-install-common.sh"
    info "Fetching shared helpers from ${remote}"
    # shellcheck disable=SC1091
    source <(curl -fsSL "${remote}")
}

ensure_service_user() {
    if id "${SERVICE_USER}" &>/dev/null; then
        SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
        ok "Service user ${SERVICE_USER}:${SERVICE_GROUP}"
        return 0
    fi
    info "Creating service user ${SERVICE_USER}"
    if command -v useradd &>/dev/null; then
        useradd --system --home "${INSTALL_DIR}" --shell /usr/sbin/nologin "${SERVICE_USER}" \
            || useradd --system --home "${INSTALL_DIR}" --shell /bin/false "${SERVICE_USER}"
    else
        die "useradd not found; create user ${SERVICE_USER} manually"
    fi
    SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
    ok "Created ${SERVICE_USER}:${SERVICE_GROUP}"
}

check_rust_toolchain() {
    local missing=()
    command -v rustc &>/dev/null || missing+=(rustc)
    command -v cargo &>/dev/null || missing+=(cargo)
    if [[ ${#missing[@]} -gt 0 ]]; then
        cat >&2 <<EOF
Missing Rust build tools: ${missing[*]}

Prepare a Rust toolchain, then re-run with --from-source. For example:
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  source "\$HOME/.cargo/env"

Also install a C toolchain (build-essential / gcc) if cargo fails linking.
EOF
        die "Rust environment incomplete"
    fi
    ok "Rust toolchain: $(rustc --version) / $(cargo --version)"
}

build_from_source() {
    check_rust_toolchain
    local work src here
    here="${BASH_SOURCE[0]:-}"
    if [[ -n "${here}" && -f "${here}" ]]; then
        src="$(cd "$(dirname "${here}")" && pwd)"
        if [[ -f "${src}/Cargo.toml" ]]; then
            info "Building from local checkout ${src}"
            (cd "${src}" && cargo build --release --locked)
            LOCAL_BINARY="${src}/target/release/blockperf"
            [[ -x "${LOCAL_BINARY}" ]] || die "build produced no binary at ${LOCAL_BINARY}"
            return 0
        fi
    fi
    work="$(mktemp -d)"
    info "Cloning ${GITHUB_REPO} into ${work}"
    git clone --depth 1 "https://github.com/${GITHUB_REPO}.git" "${work}/src"
    (cd "${work}/src" && cargo build --release --locked)
    LOCAL_BINARY="${work}/src/target/release/blockperf"
    [[ -x "${LOCAL_BINARY}" ]] || die "build produced no binary at ${LOCAL_BINARY}"
    # Keep workdir until process exits so binary path remains valid through install.
    trap 'rm -rf "'"${work}"'"' EXIT
}

prepare_install_dir() {
    mkdir -p "${BIN_DIR}"
    chown root:root "${INSTALL_DIR}" 2>/dev/null || true
    # Config/data writable by service user; binary stays root-owned.
    if [[ -d "${INSTALL_DIR}" ]]; then
        chown "${SERVICE_USER}:${SERVICE_GROUP}" "${INSTALL_DIR}" || true
    fi
}

remove_installation() {
    info "Stopping openblockperf.service (if present)"
    systemctl stop openblockperf.service 2>/dev/null || true
    systemctl disable openblockperf.service 2>/dev/null || true
    rm -f "${SERVICE_FILE}" "${PREV_SERVICE_FILE}" "${WRAPPER_COMMAND}" \
        "${BIN_PATH}" "${PREV_BIN_PATH}"
    rm -f "${INSTALL_DIR}/install-provenance.json" "${INSTALL_DIR}/update.lock"
    if [[ "${PURGE_CONFIG}" == "true" ]]; then
        rm -f "${CONFIG_FILE}"
        ok "Removed config ${CONFIG_FILE}"
    else
        warn "Keeping config ${CONFIG_FILE} (pass --purge-config to delete)"
    fi
    systemctl daemon-reload 2>/dev/null || true
    # Remove empty bin dir; keep install dir if config remains.
    rmdir "${BIN_DIR}" 2>/dev/null || true
    ok "Remove complete"
}

run_init_handoff() {
    [[ -x "${BIN_PATH}" ]] || die "No runnable ${BIN_PATH}"
    local args=(init --install-dir "${INSTALL_DIR}"
        --service-user "${SERVICE_USER}"
        --service-group "${SERVICE_GROUP}")
    if [[ "${ASSUME_YES}" == "true" ]]; then
        args+=(--yes)
    fi
    if [[ "${DRY_RUN}" == "true" ]]; then
        args+=(--dry-run)
    fi
    if [[ "${LOCAL_BUILD_FLAG}" == "true" ]]; then
        args+=(--local-build)
    fi
    [[ -n "${NODE_KIND}" ]] && args+=(--node-kind "${NODE_KIND}")
    [[ -n "${NODE_SYSTEMD_UNIT}" ]] && args+=(--node-systemd-unit "${NODE_SYSTEMD_UNIT}")
    [[ -n "${NODE_UNIT_NAME}" ]] && args+=(--node-unit-name "${NODE_UNIT_NAME}")
    [[ -n "${TRACER_LOG_FILE}" ]] && args+=(--tracer-log-file "${TRACER_LOG_FILE}")
    [[ -n "${LOGFILE_HOST_FILTER}" ]] && args+=(--logfile-host-filter "${LOGFILE_HOST_FILTER}")
    [[ -n "${NODE_NAME}" ]] && args+=(--node-name "${NODE_NAME}")

    local global=()
    [[ -n "${NETWORK}" ]] && global+=(--network "${NETWORK}")
    [[ -n "${API_KEY}" ]] && global+=(--api-key "${API_KEY}")

    ok "Handing off to: ${BIN_PATH} ${global[*]} ${args[*]}"
    "${BIN_PATH}" "${global[@]}" "${args[@]}"
}

main() {
    parse_args "$@"
    require_root_linux "$@"
    load_common
    # Re-bind paths after common may set defaults.
    BIN_DIR="${INSTALL_DIR}/bin"
    BIN_PATH="${BIN_DIR}/blockperf"
    PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
    CONFIG_FILE="${INSTALL_DIR}/config.json"

    echo -e "${BOLD}OpenBlockPerf bootstrap ${INSTALLER_VERSION}${NC}"
    echo "Mode: ${MODE}  install_dir: ${INSTALL_DIR}"

    if [[ "${MODE}" == "remove" ]]; then
        remove_installation
        exit 0
    fi

    ensure_packages
    ensure_service_user
    prepare_install_dir

    if [[ "${MODE}" == "update" ]]; then
        if [[ ! -x "${BIN_PATH}" ]]; then
            warn "No existing binary; bootstrapping first"
            if [[ "${FROM_SOURCE}" == "true" ]]; then
                build_from_source
            fi
            obp_install_release_or_local_binary
            obp_write_wrapper
            obp_remove_legacy_venv
        fi
        obp_delegate_update
        exit 0
    fi

    # install path
    if [[ "${FROM_SOURCE}" == "true" ]]; then
        build_from_source
    fi
    if [[ -n "${LOCAL_BINARY}" ]]; then
        LOCAL_BUILD_FLAG="true"
    fi
    obp_install_release_or_local_binary
    obp_write_wrapper
    obp_remove_legacy_venv
    ok "Binary ready at ${BIN_PATH}"

    if [[ "${SKIP_INIT}" == "true" ]]; then
        warn "Skipping init (--skip-init). Next: ${BIN_PATH} init"
        exit 0
    fi
    run_init_handoff
}

main "$@"
