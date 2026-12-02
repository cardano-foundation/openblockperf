#!/usr/bin/env bash
# blockperf-install.sh — first-touch bootstrap for OpenBlockPerf (Rust)
#
# Shell only prepares the binary on disk, with an interactive summary and
# Y/n confirmation per step. Then it hands off to `blockperf init`.
# Day-2 upgrades use the binary: `blockperf update` (no shell required).
#
# Recommended:
#   curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
#   less blockperf-install.sh   # optional review
#   bash blockperf-install.sh   # asks for sudo when needed
#
# Unattended:
#   sudo bash blockperf-install.sh --yes --node-kind haskell --node-systemd-unit cardano-node.service
#
set -euo pipefail

INSTALLER_VERSION="0.5.0"
GITHUB_REPO="${GITHUB_REPO:-cardano-foundation/openblockperf}"

INSTALL_DIR="${INSTALL_DIR:-/opt/cardano/openblockperf}"
RELEASE_VERSION="${RELEASE_VERSION:-}"
LOCAL_BINARY="${LOCAL_BINARY:-}"
SERVICE_USER="${SERVICE_USER:-openblockperf}"
SERVICE_GROUP="${SERVICE_GROUP:-${SERVICE_USER}}"
WRAPPER_COMMAND="${WRAPPER_COMMAND:-/usr/local/bin/blockperf}"
FROM_SOURCE="${FROM_SOURCE:-false}"
MODE="${MODE:-install}"
ASSUME_YES="${ASSUME_YES:-false}"
DRY_RUN="${DRY_RUN:-false}"
PURGE_CONFIG="${PURGE_CONFIG:-false}"
SKIP_INIT="${SKIP_INIT:-false}"
ALLOW_BETA="${ALLOW_BETA:-false}"
LOCAL_BUILD_FLAG="${LOCAL_BUILD_FLAG:-false}"
# After sudo re-exec, bootstrap steps may auto-confirm while init stays interactive.
BOOTSTRAP_AUTO="${BOOTSTRAP_AUTO:-false}"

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
SERVICE_FILE="${SERVICE_FILE:-/etc/systemd/system/openblockperf.service}"
PREV_SERVICE_FILE="${SERVICE_FILE}.prev"

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[0;33m'; BOLD='\033[1m'; NC='\033[0m'
ok()   { echo -e "${GREEN}[ OK ]${NC} $*"; }
info() { echo -e "${BOLD}[ .. ]${NC} $*"; }
warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
die()  { echo -e "${RED}[FAIL]${NC} $*" >&2; exit 1; }

confirm_step() {
    local msg="$1"
    if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
        ok "$msg (auto-yes)"
        return 0
    fi
    echo
    echo -e "${BOLD}${msg}${NC}"
    read -r -p "Proceed? [y/N] " ans || true
    [[ "${ans,,}" == "y" || "${ans,,}" == "yes" ]] || die "Aborted by operator."
}

need_root() {
    if [[ "$(id -u)" -eq 0 ]]; then
        return 0
    fi
    command -v sudo &>/dev/null || die "Root required and sudo is not available."
    info "This step needs elevated privileges."
    local sudo_env=(
        INSTALL_DIR="${INSTALL_DIR}"
        RELEASE_VERSION="${RELEASE_VERSION}"
        LOCAL_BINARY="${LOCAL_BINARY}"
        SERVICE_USER="${SERVICE_USER}"
        SERVICE_GROUP="${SERVICE_GROUP}"
        WRAPPER_COMMAND="${WRAPPER_COMMAND}"
        FROM_SOURCE="${FROM_SOURCE}"
        MODE="${MODE}"
        ASSUME_YES="${ASSUME_YES}"
        BOOTSTRAP_AUTO="true"
        DRY_RUN="${DRY_RUN}"
        PURGE_CONFIG="${PURGE_CONFIG}"
        SKIP_INIT="${SKIP_INIT}"
        ALLOW_BETA="${ALLOW_BETA}"
        LOCAL_BUILD_FLAG="${LOCAL_BUILD_FLAG}"
        NODE_KIND="${NODE_KIND}"
        NODE_SYSTEMD_UNIT="${NODE_SYSTEMD_UNIT}"
        NODE_UNIT_NAME="${NODE_UNIT_NAME}"
        TRACER_LOG_FILE="${TRACER_LOG_FILE}"
        LOGFILE_HOST_FILTER="${LOGFILE_HOST_FILTER}"
        NETWORK="${NETWORK}"
        NODE_NAME="${NODE_NAME}"
        OPENBLOCKPERF_API_KEY="${API_KEY}"
        GITHUB_REPO="${GITHUB_REPO}"
    )
    if [[ "${ASSUME_YES}" != "true" ]]; then
        confirm_step "Re-run the remaining bootstrap steps with sudo?"
    fi
    exec sudo -E env "${sudo_env[@]}" bash "$0" --internal-continue "$@"
}

usage() {
    cat <<EOF
OpenBlockPerf bootstrap ${INSTALLER_VERSION}

  --install / --update / --remove
  --yes                 Non-interactive
  --dry-run             Hand off to init --dry-run
  --from-source         cargo build (requires rustc/cargo)
  --binary PATH         Use existing binary (LOCAL_BINARY)
  --allow-beta          Allow beta/prerelease GitHub assets
  --skip-init           Stop after binary install
  --purge-config        With --remove, delete config.json
  --install-dir DIR
  --user-context USER
  --node-kind haskell|amaru
  --node-systemd-unit UNIT
  --node-unit-name UNIT
  --tracer-log-file PATH
  --logfile-host-filter FILTER
  --network NET
  --node-name NAME
  --api-key KEY
  --version / -h

No OS package manager installs. Requires: curl (or wget), tar, sha256sum, systemd.
EOF
}

parse_args() {
    INTERNAL_CONTINUE="false"
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --internal-continue) INTERNAL_CONTINUE="true"; shift ;;
            --install) MODE="install"; shift ;;
            --update) MODE="update"; shift ;;
            --remove) MODE="remove"; shift ;;
            --reinstall) MODE="install"; shift ;;
            --yes|-y) ASSUME_YES="true"; shift ;;
            --dry-run) DRY_RUN="true"; shift ;;
            --from-source) FROM_SOURCE="true"; LOCAL_BUILD_FLAG="true"; shift ;;
            --allow-beta) ALLOW_BETA="true"; shift ;;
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
            --node-kind) [[ $# -ge 2 ]] || die "missing kind"; NODE_KIND="$2"; shift 2 ;;
            --node-systemd-unit) [[ $# -ge 2 ]] || die "missing unit"; NODE_SYSTEMD_UNIT="$2"; shift 2 ;;
            --node-unit-name) [[ $# -ge 2 ]] || die "missing unit"; NODE_UNIT_NAME="$2"; shift 2 ;;
            --tracer-log-file) [[ $# -ge 2 ]] || die "missing path"; TRACER_LOG_FILE="$2"; shift 2 ;;
            --logfile-host-filter) [[ $# -ge 2 ]] || die "missing filter"; LOGFILE_HOST_FILTER="$2"; shift 2 ;;
            --network) [[ $# -ge 2 ]] || die "missing network"; NETWORK="$2"; shift 2 ;;
            --node-name) [[ $# -ge 2 ]] || die "missing name"; NODE_NAME="$2"; shift 2 ;;
            --api-key) [[ $# -ge 2 ]] || die "missing key"; API_KEY="$2"; shift 2 ;;
            --version) echo "${INSTALLER_VERSION}"; exit 0 ;;
            -h|--help) usage; exit 0 ;;
            *) die "unknown argument: $1 (try --help)" ;;
        esac
    done
}

require_linux() {
    [[ "$(uname -s)" == "Linux" ]] || die "Linux only."
}

check_host_tools() {
    local missing=()
    if ! command -v curl &>/dev/null && ! command -v wget &>/dev/null; then
        missing+=(curl)
    fi
    command -v tar &>/dev/null || missing+=(tar)
    command -v sha256sum &>/dev/null || command -v shasum &>/dev/null || missing+=(sha256sum)
    command -v systemctl &>/dev/null || missing+=(systemd/systemctl)
    if [[ ${#missing[@]} -gt 0 ]]; then
        die "Missing host tools: ${missing[*]}. Install them with your OS package manager, then re-run."
    fi
    ok "Host tools present (curl/wget, tar, sha256sum, systemctl)"
}

# Resolve latest stable tag without jq (follows /releases/latest redirect).
obp_latest_tag() {
    local url effective
    if [[ -n "${RELEASE_VERSION}" ]]; then
        echo "v${RELEASE_VERSION#v}"
        return 0
    fi
    url="https://github.com/${GITHUB_REPO}/releases/latest"
    if command -v curl &>/dev/null; then
        effective="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "${url}")"
    else
        effective="$(wget -S --spider "${url}" 2>&1 | awk '/^  Location: /{print $2}' | tail -n1 | tr -d '\r')"
    fi
    [[ -n "${effective}" ]] || die "Could not resolve latest release URL"
    echo "${effective##*/}"
}

obp_detect_arch() {
    case "$(uname -m)" in
        x86_64|amd64) echo "x86_64-unknown-linux-musl" ;;
        aarch64|arm64) echo "aarch64-unknown-linux-musl" ;;
        *) die "Unsupported architecture $(uname -m) (need x86_64 or aarch64)" ;;
    esac
}

obp_download() {
    local url="$1" dest="$2"
    if command -v curl &>/dev/null; then
        curl -fsSL "${url}" -o "${dest}"
    else
        wget -qO "${dest}" "${url}"
    fi
}

obp_download_and_verify() {
    local dest_dir="$1"
    mkdir -p "${dest_dir}"
    local tag arch archive url_base expected actual
    tag="$(obp_latest_tag)"
    if [[ "${tag}" == *"-beta"* || "${tag}" == *"-beta."* ]] && [[ "${ALLOW_BETA}" != "true" ]]; then
        die "Latest tag ${tag} looks like beta; pass --allow-beta or set RELEASE_VERSION= to a stable tag"
    fi
    arch="$(obp_detect_arch)"
    archive="blockperf-${tag}-${arch}.tar.gz"
    url_base="https://github.com/${GITHUB_REPO}/releases/download/${tag}"
    info "Downloading ${archive}"
    obp_download "${url_base}/${archive}" "${dest_dir}/${archive}"
    obp_download "${url_base}/SHA256SUMS" "${dest_dir}/SHA256SUMS"
    expected="$(grep -E "[[:space:]]${archive}\$" "${dest_dir}/SHA256SUMS" | awk '{print $1}')"
    [[ -n "${expected}" ]] || die "No checksum entry for ${archive}"
    if command -v sha256sum &>/dev/null; then
        actual="$(sha256sum "${dest_dir}/${archive}" | awk '{print $1}')"
    else
        actual="$(shasum -a 256 "${dest_dir}/${archive}" | awk '{print $1}')"
    fi
    [[ "${actual}" == "${expected}" ]] || die "Checksum mismatch for ${archive}"
    ok "Checksum verified"
    tar -xzf "${dest_dir}/${archive}" -C "${dest_dir}"
    local extracted
    extracted="$(find "${dest_dir}" -type f -name blockperf | head -n1)"
    [[ -n "${extracted}" && -x "${extracted}" ]] || die "Archive missing blockperf binary"
    echo "${extracted}"
}

# shellcheck source=/dev/null
load_common_optional() {
    local here script_dir
    here="${BASH_SOURCE[0]:-}"
    if [[ -n "${here}" && -f "${here}" ]]; then
        script_dir="$(cd "$(dirname "${here}")" && pwd)"
        if [[ -f "${script_dir}/contrib/blockperf-install-common.sh" ]]; then
            # shellcheck disable=SC1091
            source "${script_dir}/contrib/blockperf-install-common.sh"
            return 0
        fi
    fi
    return 1
}

ensure_service_user() {
    if id "${SERVICE_USER}" &>/dev/null; then
        SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
        ok "Service user ${SERVICE_USER}:${SERVICE_GROUP}"
        return 0
    fi
    confirm_step "Create system user ${SERVICE_USER}?"
    useradd --system --home "${INSTALL_DIR}" --shell /usr/sbin/nologin "${SERVICE_USER}" \
        || useradd --system --home "${INSTALL_DIR}" --shell /bin/false "${SERVICE_USER}"
    SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
    ok "Created ${SERVICE_USER}:${SERVICE_GROUP}"
}

install_binary_file() {
    local src="$1"
    mkdir -p "${BIN_DIR}"
    if [[ -x "${BIN_PATH}" ]]; then
        cp -a "${BIN_PATH}" "${PREV_BIN_PATH}"
    fi
    if [[ "$(id -u)" -eq 0 ]]; then
        install -o root -g root -m 755 "${src}" "${BIN_PATH}"
    else
        install -m 755 "${src}" "${BIN_PATH}"
    fi
    ok "Installed ${BIN_PATH}"
}

write_wrapper() {
    mkdir -p "$(dirname "${WRAPPER_COMMAND}")"
    cat > "${WRAPPER_COMMAND}" <<EOF
#!/usr/bin/env bash
export OPENBLOCKPERF_CONFIG="\${OPENBLOCKPERF_CONFIG:-${CONFIG_FILE}}"
exec "${BIN_PATH}" "\$@"
EOF
    chmod 755 "${WRAPPER_COMMAND}"
    [[ "$(id -u)" -eq 0 ]] && chown root:root "${WRAPPER_COMMAND}" || true
    ok "Wrapper ${WRAPPER_COMMAND}"
}

check_rust_toolchain() {
    local missing=()
    command -v rustc &>/dev/null || missing+=(rustc)
    command -v cargo &>/dev/null || missing+=(cargo)
    if [[ ${#missing[@]} -gt 0 ]]; then
        cat >&2 <<EOF
Missing Rust tools: ${missing[*]}
Install a toolchain (e.g. rustup), then re-run with --from-source.
EOF
        die "Rust environment incomplete"
    fi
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
            return 0
        fi
    fi
    work="$(mktemp -d)"
    confirm_step "Clone https://github.com/${GITHUB_REPO}.git and cargo build --release?"
    git clone --depth 1 "https://github.com/${GITHUB_REPO}.git" "${work}/src"
    (cd "${work}/src" && cargo build --release --locked)
    LOCAL_BINARY="${work}/src/target/release/blockperf"
    trap 'rm -rf "'"${work}"'"' EXIT
}

remove_installation() {
    systemctl stop openblockperf.service 2>/dev/null || true
    systemctl disable openblockperf.service 2>/dev/null || true
    rm -f "${SERVICE_FILE}" "${PREV_SERVICE_FILE}" "${WRAPPER_COMMAND}" \
        "${BIN_PATH}" "${PREV_BIN_PATH}"
    rm -f "${INSTALL_DIR}/install-provenance.json" "${INSTALL_DIR}/update.lock"
    if [[ "${PURGE_CONFIG}" == "true" ]]; then
        rm -f "${CONFIG_FILE}"
    else
        warn "Keeping ${CONFIG_FILE} (use --purge-config to delete)"
    fi
    systemctl daemon-reload 2>/dev/null || true
    rmdir "${BIN_DIR}" 2>/dev/null || true
    ok "Remove complete"
}

run_init_handoff() {
    [[ -x "${BIN_PATH}" ]] || die "No runnable ${BIN_PATH}"
    local args=(init --install-dir "${INSTALL_DIR}"
        --service-user "${SERVICE_USER}"
        --service-group "${SERVICE_GROUP}")
    [[ "${ASSUME_YES}" == "true" ]] && args+=(--yes)
    [[ "${DRY_RUN}" == "true" ]] && args+=(--dry-run)
    [[ "${LOCAL_BUILD_FLAG}" == "true" ]] && args+=(--local-build)
    [[ -n "${NODE_KIND}" ]] && args+=(--node-kind "${NODE_KIND}")
    [[ -n "${NODE_SYSTEMD_UNIT}" ]] && args+=(--node-systemd-unit "${NODE_SYSTEMD_UNIT}")
    [[ -n "${NODE_UNIT_NAME}" ]] && args+=(--node-unit-name "${NODE_UNIT_NAME}")
    [[ -n "${TRACER_LOG_FILE}" ]] && args+=(--tracer-log-file "${TRACER_LOG_FILE}")
    [[ -n "${LOGFILE_HOST_FILTER}" ]] && args+=(--logfile-host-filter "${LOGFILE_HOST_FILTER}")
    [[ -n "${NODE_NAME}" ]] && args+=(--node-name "${NODE_NAME}")
    local global=()
    [[ -n "${NETWORK}" ]] && global+=(--network "${NETWORK}")
    [[ -n "${API_KEY}" ]] && global+=(--api-key "${API_KEY}")
    ok "Handing off to blockperf init"
    exec "${BIN_PATH}" "${global[@]}" "${args[@]}"
}

print_plan() {
    echo
    echo -e "${BOLD}OpenBlockPerf bootstrap ${INSTALLER_VERSION}${NC}"
    echo "Repo releases: https://github.com/${GITHUB_REPO}/releases"
    echo "Mode: ${MODE}"
    echo "Install dir: ${INSTALL_DIR}"
    echo "Service user: ${SERVICE_USER}"
    echo "Binary source: $(
        if [[ -n "${LOCAL_BINARY}" ]]; then echo "LOCAL_BINARY=${LOCAL_BINARY}"
        elif [[ "${FROM_SOURCE}" == "true" ]]; then echo "cargo --from-source"
        else echo "GitHub Release (musl, stable${ALLOW_BETA:+; beta allowed})"
        fi)"
    echo "After binary install: blockperf init wizard (unless --skip-init)"
    echo "Day-2 updates: blockperf update (no shell script)"
    echo
}

main() {
    parse_args "$@"
    require_linux
    # Re-bind paths
    BIN_DIR="${INSTALL_DIR}/bin"
    BIN_PATH="${BIN_DIR}/blockperf"
    PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
    CONFIG_FILE="${INSTALL_DIR}/config.json"
    API_KEY="${API_KEY:-${OPENBLOCKPERF_API_KEY:-}}"

    if [[ "${INTERNAL_CONTINUE}" != "true" ]]; then
        print_plan
        confirm_step "Start bootstrap?"
    fi

    if [[ "${MODE}" == "remove" ]]; then
        need_root
        confirm_step "Remove OpenBlockPerf binary, wrapper, and unit?"
        remove_installation
        exit 0
    fi

    confirm_step "Check required host tools (no package installs)?"
    check_host_tools

    if [[ "${MODE}" == "update" ]]; then
        need_root
        if [[ ! -x "${BIN_PATH}" ]]; then
            warn "No existing binary; installing first"
            MODE="install"
        else
            confirm_step "Run: ${BIN_PATH} update --yes ?"
            local uargs=(update --install-dir "${INSTALL_DIR}" --yes)
            [[ -n "${RELEASE_VERSION}" ]] && uargs+=(--version "${RELEASE_VERSION}")
            [[ "${ALLOW_BETA}" == "true" ]] && uargs+=(--allow-beta)
            exec "${BIN_PATH}" "${uargs[@]}"
        fi
    fi

    # install
    need_root
    confirm_step "Ensure service user ${SERVICE_USER} and install directory ${INSTALL_DIR}?"
    ensure_service_user
    mkdir -p "${BIN_DIR}"
    chown "${SERVICE_USER}:${SERVICE_GROUP}" "${INSTALL_DIR}" || true

    if [[ "${FROM_SOURCE}" == "true" ]]; then
        confirm_step "Build blockperf from source?"
        build_from_source
    fi

    if [[ -n "${LOCAL_BINARY}" ]]; then
        confirm_step "Install local binary ${LOCAL_BINARY} → ${BIN_PATH}?"
        [[ -x "${LOCAL_BINARY}" ]] || die "LOCAL_BINARY not executable: ${LOCAL_BINARY}"
        LOCAL_BUILD_FLAG="true"
        install_binary_file "${LOCAL_BINARY}"
    else
        confirm_step "Download and verify latest stable musl release from GitHub?"
        tmp="$(mktemp -d)"
        # shellcheck disable=SC2064
        trap "rm -rf '${tmp}'" RETURN
        extracted="$(obp_download_and_verify "${tmp}")"
        install_binary_file "${extracted}"
    fi

    confirm_step "Write PATH wrapper ${WRAPPER_COMMAND}?"
    write_wrapper
    # Drop legacy Python venv if present
    [[ -d "${INSTALL_DIR}/venv" ]] && rm -rf "${INSTALL_DIR}/venv" && ok "Removed legacy venv"

    if [[ "${SKIP_INIT}" == "true" ]]; then
        warn "Skipping init. Next: ${BIN_PATH} init"
        exit 0
    fi

    confirm_step "Run blockperf init wizard now?"
    run_init_handoff
}

main "$@"
