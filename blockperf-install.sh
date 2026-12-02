#!/usr/bin/env bash
# blockperf-install.sh — first-touch bootstrap for OpenBlockPerf (Rust)
#
# Shell only prepares the binary on disk, with an interactive summary and
# Y/n confirmation for privileged steps. Then it hands off to `blockperf init`.
# Day-2 upgrades use the binary: `blockperf update` (no shell required).
#
# Recommended:
#   curl -fsSL https://raw.githubusercontent.com/cardano-foundation/openblockperf/main/blockperf-install.sh -o blockperf-install.sh
#   less blockperf-install.sh   # optional review
#   bash blockperf-install.sh   # asks for sudo when needed
#
# Tip: run as (or sudo from) the same OS account that runs cardano-node/amaru so
# journald / logfile permissions need no extra ACL work.
#
# Unattended:
#   sudo bash blockperf-install.sh --yes --user-context cardano --node-kind haskell \
#     --node-systemd-unit cardano-node.service
#
set -euo pipefail

INSTALLER_VERSION="0.5.2"
GITHUB_REPO="${GITHUB_REPO:-cardano-foundation/openblockperf}"

INSTALL_DIR="${INSTALL_DIR:-/opt/cardano/openblockperf}"
RELEASE_VERSION="${RELEASE_VERSION:-}"
LOCAL_BINARY="${LOCAL_BINARY:-}"
# Empty = prompt / derive from invoking user (preferred: same as node operator).
SERVICE_USER="${SERVICE_USER:-}"
SERVICE_GROUP="${SERVICE_GROUP:-}"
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
USER_EXPLICIT="${USER_EXPLICIT:-false}"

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

RED='\033[0;31m'; GREEN='\033[0;32m'; YELLOW='\033[0;33m'; CYAN='\033[0;36m'; BOLD='\033[1m'; NC='\033[0m'
# Status to stderr so command substitutions only capture return values.
ok()   { echo -e "${GREEN}[ OK ]${NC} $*" >&2; }
info() { echo -e "${BOLD}[ .. ]${NC} $*" >&2; }
warn() { echo -e "${YELLOW}[WARN]${NC} $*" >&2; }
die()  { echo -e "${RED}[FAIL]${NC} $*" >&2; exit 1; }

# ### Step title ###  (bold cyan marker for every interactive step)
print_step() {
    echo >&2
    echo -e "${BOLD}${CYAN}### $* ###${NC}" >&2
}

# confirm_step "Step title" "description..." ["Choice prompt"]
# Layout: marked title → normal description → question/choice
confirm_step() {
    local title="$1"
    local explain="${2:-}"
    local choice="${3:-Proceed? [y/N]}"
    if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
        ok "${title} (auto-yes)"
        return 0
    fi
    print_step "${title}"
    if [[ -n "${explain}" ]]; then
        echo "${explain}" >&2
    fi
    local ans=""
    read -r -p "${choice} " ans || true
    [[ "${ans,,}" == "y" || "${ans,,}" == "yes" ]] || die "Aborted by operator."
}

# prompt_value "Step title" "default" "description..."
# Layout: marked title → normal description → value prompt
prompt_value() {
    local title="$1" default="$2" explain="${3:-}" out
    if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
        echo "${default}"
        return 0
    fi
    print_step "${title}"
    if [[ -n "${explain}" ]]; then
        echo "${explain}" >&2
    fi
    if [[ -n "${default}" ]]; then
        read -r -p "${title} [${default}]: " out || true
    else
        read -r -p "${title}: " out || true
    fi
    if [[ -z "${out}" ]]; then
        echo "${default}"
    else
        echo "${out}"
    fi
}

print_welcome() {
    echo >&2
    echo -e "${BOLD}${CYAN}### OpenBlockPerf bootstrap ${INSTALLER_VERSION} ###${NC}" >&2
    echo >&2
    echo "This script prepares a local OpenBlockPerf client environment in a few steps:" >&2
    echo "  1) Choose install location and the OS service user" >&2
    echo "  2) Download the latest stable musl release of blockperf" >&2
    echo "  3) Install the binary + PATH wrapper, then hand off to blockperf init" >&2
    echo >&2
    echo "Config, log source, and systemd unit details are handled by the init wizard," >&2
    echo "not by this bootstrap. Day-2 upgrades use: blockperf update" >&2
    echo "Releases: https://github.com/${GITHUB_REPO}/releases" >&2
}

# Empty existing dir is fine. Non-empty: warn + Continue/Abort. No cleanup.
dir_is_empty() {
    local path="$1"
    [[ -d "${path}" ]] || return 1
    # Any entry (including dotfiles) means non-empty.
    [[ -z "$(find "${path}" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null)" ]]
}

clarify_existing_install_dir() {
    local path="$1"
    [[ -e "${path}" ]] || return 0

    if [[ -d "${path}" ]] && dir_is_empty "${path}"; then
        info "Install directory exists and is empty: ${path}"
        return 0
    fi

    if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
        warn "Install directory already exists and is not empty: ${path} (continuing; --yes / auto)"
        return 0
    fi

    print_step "Existing install directory"
    echo "Path ${path} already exists and is not empty." >&2
    echo "Bootstrap will not delete or clean this folder. Later steps may overwrite" >&2
    echo "managed files under it (binary, wrapper paths, config if init runs)." >&2
    echo >&2
    if [[ -d "${path}" ]]; then
        echo "Top-level contents:" >&2
        ls -la "${path}" 2>/dev/null | head -n 25 >&2 || true
        echo >&2
    else
        echo "Note: this path exists and is not a directory." >&2
        echo >&2
    fi
    echo "Recommended: Abort unless you know this tree is for OpenBlockPerf and accept overwrites." >&2
    local ans=""
    read -r -p "Continue using this folder or Abort (c/A): " ans || true
    case "${ans,,}" in
        c|continue) return 0 ;;
        *) die "Aborted by operator (existing install directory)." ;;
    esac
}

invoking_user() {
    if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
        echo "${SUDO_USER}"
    elif [[ "$(id -u)" -ne 0 ]]; then
        id -un
    else
        echo ""
    fi
}

# Re-exec under sudo with no extra prompt. Call only after the operator already
# confirmed a step that warned about elevated rights (e.g. installation plan).
need_root() {
    if [[ "$(id -u)" -eq 0 ]]; then
        return 0
    fi
    command -v sudo &>/dev/null || die "Root required and sudo is not available."
    info "Requesting elevated privileges (sudo)…"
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
        USER_EXPLICIT="${USER_EXPLICIT}"
        NODE_KIND="${NODE_KIND}"
        NODE_SYSTEMD_UNIT="${NODE_SYSTEMD_UNIT}"
        NODE_UNIT_NAME="${NODE_UNIT_NAME}"
        TRACER_LOG_FILE="${TRACER_LOG_FILE}"
        LOGFILE_HOST_FILTER="${LOGFILE_HOST_FILTER}"
        NETWORK="${NETWORK}"
        NODE_NAME="${NODE_NAME}"
        OPENBLOCKPERF_API_KEY="${API_KEY}"
        GITHUB_REPO="${GITHUB_REPO}"
        SUDO_USER="${SUDO_USER:-$(id -un)}"
    )
    # Pass needed vars via env=… only. Avoid sudo -E (often ignored / warns:
    # "preserving the entire environment is not supported").
    exec sudo env "${sudo_env[@]}" bash "$0" --internal-continue "$@"
}

usage() {
    cat <<EOF
OpenBlockPerf bootstrap ${INSTALLER_VERSION}

  --install             First-touch bootstrap + init (default)
  --update              Refresh this installer script if newer, then blockperf update
  --remove              Confirm install dir, then wipe unit + wrapper + install dir
  --yes                 Non-interactive
  --dry-run             Hand off to init --dry-run
  --from-source         cargo build (requires rustc/cargo)
  --binary PATH         Use existing binary (LOCAL_BINARY)
  --allow-beta          Allow beta/prerelease GitHub assets
  --skip-init           Stop after binary install
  --purge-config        Deprecated with --remove (full wipe always deletes config)
  --install-dir DIR
  --user-context USER   OS account for openblockperf.service (prefer node user)
  --node-kind haskell|amaru
  --node-systemd-unit UNIT
  --node-unit-name UNIT
  --tracer-log-file PATH
  --logfile-host-filter FILTER
  --network NET
  --node-name NAME
  --api-key KEY
  --version / -h

Host tools: curl|wget, tar, sha256sum, systemctl. Missing packages can be
installed via apt/dnf/yum/pacman after you grant sudo.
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
                rebind_paths
                shift 2 ;;
            --user-context)
                [[ $# -ge 2 ]] || die "--user-context requires a username"
                SERVICE_USER="$2"
                USER_EXPLICIT="true"
                shift 2 ;;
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

rebind_paths() {
    BIN_DIR="${INSTALL_DIR}/bin"
    BIN_PATH="${BIN_DIR}/blockperf"
    PREV_BIN_PATH="${BIN_DIR}/blockperf.prev"
    CONFIG_FILE="${INSTALL_DIR}/config.json"
}

require_linux() {
    [[ "$(uname -s)" == "Linux" ]] || die "Linux only."
}

detect_pkg_family() {
    if command -v apt-get &>/dev/null; then echo debian
    elif command -v dnf &>/dev/null; then echo rhel-dnf
    elif command -v yum &>/dev/null; then echo rhel-yum
    elif command -v pacman &>/dev/null; then echo arch
    else echo other
    fi
}

# Prints missing tool names to stdout (one line, space-separated). Empty = ok.
missing_host_tools() {
    local missing=()
    if ! command -v curl &>/dev/null && ! command -v wget &>/dev/null; then
        missing+=(curl)
    fi
    command -v tar &>/dev/null || missing+=(tar)
    command -v sha256sum &>/dev/null || command -v shasum &>/dev/null || missing+=(coreutils)
    command -v systemctl &>/dev/null || missing+=(systemd)
    echo "${missing[*]}"
}

# Run a package-manager command; use sudo only for this step (no full re-exec).
pkg_root() {
    if [[ "$(id -u)" -eq 0 ]]; then
        "$@"
    else
        command -v sudo &>/dev/null || die "Root required to install packages and sudo is not available."
        sudo "$@"
    fi
}

install_host_packages() {
    local missing=("$@")
    [[ ${#missing[@]} -gt 0 ]] || return 0
    local family pkgs=()
    family="$(detect_pkg_family)"
    # Map logical names to packages.
    local m
    for m in "${missing[@]}"; do
        case "${m}" in
            curl|tar|systemd|coreutils) pkgs+=("${m}") ;;
            *) pkgs+=("${m}") ;;
        esac
    done
    info "Installing packages: ${pkgs[*]} (family=${family})"
    case "${family}" in
        debian)
            pkg_root apt-get update -y
            pkg_root env DEBIAN_FRONTEND=noninteractive apt-get install -y "${pkgs[@]}" ca-certificates
            ;;
        rhel-dnf)
            pkg_root dnf install -y "${pkgs[@]}" ca-certificates
            ;;
        rhel-yum)
            pkg_root yum install -y "${pkgs[@]}" ca-certificates
            ;;
        arch)
            pkg_root pacman -Sy --noconfirm "${pkgs[@]}"
            ;;
        *)
            die "Cannot auto-install on this distro. Install manually: ${pkgs[*]}"
            ;;
    esac
}

# Check before the installation plan is finalized. Package install uses sudo
# for the pkg command only so the interactive plan can continue afterwards.
ensure_host_tools() {
    local missing
    missing="$(missing_host_tools)"

    # After sudo re-exec / --yes: quiet recheck only.
    if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
        if [[ -z "${missing}" ]]; then
            ok "Host tools OK (curl|wget, tar, sha256sum, systemctl)"
            return 0
        fi
        # shellcheck disable=SC2206
        local arr=( ${missing} )
        install_host_packages "${arr[@]}"
        missing="$(missing_host_tools)"
        [[ -z "${missing}" ]] || die "Still missing after install: ${missing}"
        ok "Host tools OK after package install"
        return 0
    fi

    print_step "Host tools"
    echo "Required on this host: curl (or wget), tar, sha256sum, and systemctl." >&2
    if [[ -z "${missing}" ]]; then
        ok "All required host tools are present."
        return 0
    fi
    echo "Missing: ${missing}." >&2
    echo "Recommended: let the script install the distro packages now (may ask for sudo)," >&2
    echo "then continue to the installation plan." >&2
    local ans=""
    read -r -p "Proceed? [y/N] " ans || true
    [[ "${ans,,}" == "y" || "${ans,,}" == "yes" ]] || die "Aborted by operator."
    # shellcheck disable=SC2206
    local arr=( ${missing} )
    install_host_packages "${arr[@]}"
    missing="$(missing_host_tools)"
    [[ -z "${missing}" ]] || die "Still missing after install: ${missing}"
    ok "Host tools OK after package install"
}

resolve_operator_choices() {
    # Install directory
    if [[ "${INTERNAL_CONTINUE}" != "true" ]]; then
        INSTALL_DIR="$(prompt_value "Install directory" "${INSTALL_DIR}" \
            "Where binaries and config live on this host. Recommended default is fine for most relays; change only if you keep Cardano under a custom prefix.")"
        rebind_paths
        clarify_existing_install_dir "${INSTALL_DIR}"
    fi

    # Service user: prefer the node operator account (least friction for logs).
    if [[ "${USER_EXPLICIT}" != "true" && -z "${SERVICE_USER}" ]]; then
        local guess
        guess="$(invoking_user)"
        if [[ -z "${guess}" ]]; then
            guess="openblockperf"
        fi
        if [[ "${ASSUME_YES}" == "true" || "${BOOTSTRAP_AUTO}" == "true" ]]; then
            SERVICE_USER="${guess}"
        else
            SERVICE_USER="$(prompt_value "Service user" "${guess}" \
                "OS account for openblockperf.service. Recommended: the same user that runs the Cardano node (journald or logfile permissions then usually just work). You may use a dedicated openblockperf user; we can create it if missing.")"
        fi
    fi
    [[ -n "${SERVICE_USER}" ]] || die "SERVICE_USER is empty"
    if [[ "${SERVICE_USER}" == "root" ]]; then
        die "Refusing to run openblockperf as root. Choose the Cardano node OS user or a dedicated openblockperf user."
    fi
    if [[ -z "${SERVICE_GROUP}" ]]; then
        if id "${SERVICE_USER}" &>/dev/null; then
            SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
        else
            SERVICE_GROUP="${SERVICE_USER}"
        fi
    fi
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

# Resolve archive filename for a release tag (handles CI naming quirks).
# Prefer blockperf-<tag>-<arch>.tar.gz; if missing, use SHA256SUMS / strip -pre.
obp_resolve_archive_name() {
    local tag="$1" arch="$2" url_base="$3" dest_dir="$4"
    local primary alt sums
    primary="blockperf-${tag}-${arch}.tar.gz"
    # Strip first -pre segment for asset-name fallback (e.g. v3.11.261202-beta → v3.11.261202).
    alt="blockperf-${tag%%-*}-${arch}.tar.gz"
    if [[ "${alt}" == "${primary}" ]]; then
        alt=""
    fi

    obp_download "${url_base}/SHA256SUMS" "${dest_dir}/SHA256SUMS"
    sums="${dest_dir}/SHA256SUMS"

    if grep -Eq "[[:space:]]${primary}\$" "${sums}"; then
        echo "${primary}"
        return 0
    fi
    if [[ -n "${alt}" ]] && grep -Eq "[[:space:]]${alt}\$" "${sums}"; then
        warn "Release ${tag} ships asset ${alt} (no -pre in archive name); using that"
        echo "${alt}"
        return 0
    fi
    # Last resort: any musl archive for this arch listed in SHA256SUMS.
    local found
    found="$(awk -v arch="${arch}" '
        $2 ~ ("^blockperf-.*-" arch "\\.tar\\.gz$") { print $2; exit }
    ' "${sums}")"
    if [[ -n "${found}" ]]; then
        warn "Using SHA256SUMS entry ${found} for tag ${tag}"
        echo "${found}"
        return 0
    fi
    die "No matching archive in SHA256SUMS for tag ${tag} arch ${arch}"
}

# stdout: absolute path to extracted blockperf only
obp_download_and_verify() {
    local dest_dir="$1"
    mkdir -p "${dest_dir}"
    local tag arch archive url_base expected actual extracted
    tag="$(obp_latest_tag)"
    if [[ "${tag}" == *"-beta"* || "${tag}" == *"-beta."* ]] && [[ "${ALLOW_BETA}" != "true" ]]; then
        die "Latest tag ${tag} looks like beta; pass --allow-beta or set RELEASE_VERSION= to a stable tag"
    fi
    arch="$(obp_detect_arch)"
    url_base="https://github.com/${GITHUB_REPO}/releases/download/${tag}"
    archive="$(obp_resolve_archive_name "${tag}" "${arch}" "${url_base}" "${dest_dir}")"
    info "Downloading ${archive}"
    obp_download "${url_base}/${archive}" "${dest_dir}/${archive}"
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
    extracted="$(find "${dest_dir}" -type f -name blockperf | head -n1)"
    [[ -n "${extracted}" && -x "${extracted}" ]] || die "Archive missing blockperf binary"
    printf '%s\n' "${extracted}"
}

ensure_service_user() {
    if id "${SERVICE_USER}" &>/dev/null; then
        SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
        ok "Service user ${SERVICE_USER}:${SERVICE_GROUP}"
        # Journal access helps when reading node logs via journald.
        if getent group systemd-journal &>/dev/null; then
            if id -nG "${SERVICE_USER}" | tr ' ' '\n' | grep -qx systemd-journal; then
                ok "User already in systemd-journal"
            else
                confirm_step "Journal group access" \
                    "Add ${SERVICE_USER} to group systemd-journal. Needed if blockperf reads the node via journald. Recommended: yes. Skip if you only use a dedicated logfile path."
                usermod -aG systemd-journal "${SERVICE_USER}" || warn "Could not add to systemd-journal"
            fi
        fi
        return 0
    fi
    confirm_step "Create service user" \
        "User ${SERVICE_USER} does not exist yet. Recommended: create it as a system account for the collector, or abort and pick the existing Cardano node OS user instead."
    useradd --system --home "${INSTALL_DIR}" --shell /usr/sbin/nologin "${SERVICE_USER}" \
        || useradd --system --home "${INSTALL_DIR}" --shell /bin/false "${SERVICE_USER}"
    SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
    if getent group systemd-journal &>/dev/null; then
        usermod -aG systemd-journal "${SERVICE_USER}" || true
    fi
    ok "Created ${SERVICE_USER}:${SERVICE_GROUP}"
}

install_binary_file() {
    local src="$1"
    [[ -n "${src}" && -f "${src}" ]] || die "Binary not found: '${src}'"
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
    confirm_step "Clone and build from source" \
        "No local checkout found. Will clone https://github.com/${GITHUB_REPO}.git and run cargo build --release. Recommended for developers only; operators should use the GitHub musl release instead of --from-source."
    git clone --depth 1 "https://github.com/${GITHUB_REPO}.git" "${work}/src"
    (cd "${work}/src" && cargo build --release --locked)
    LOCAL_BINARY="${work}/src/target/release/blockperf"
    trap 'rm -rf "'"${work}"'"' EXIT
}

remove_installation() {
    info "Stopping and disabling openblockperf.service…"
    systemctl stop openblockperf.service 2>/dev/null || true
    systemctl disable openblockperf.service 2>/dev/null || true
    rm -f "${SERVICE_FILE}" "${PREV_SERVICE_FILE}"
    rm -f "${WRAPPER_COMMAND}"
    if [[ -d "${INSTALL_DIR}" ]]; then
        info "Removing install directory ${INSTALL_DIR}"
        rm -rf "${INSTALL_DIR}"
    else
        warn "Install directory not present: ${INSTALL_DIR}"
    fi
    systemctl daemon-reload 2>/dev/null || true
    ok "Remove complete (unit, wrapper, ${INSTALL_DIR})"
}

# Confirm install dir only, elevate, wipe. No install wizard.
run_remove_mode() {
    print_step "Remove OpenBlockPerf"
    echo "This removes the systemd unit, PATH wrapper, and the entire install directory" >&2
    echo "(binary, config, provenance). It does not uninstall distro packages." >&2
    echo >&2
    if [[ "${INTERNAL_CONTINUE}" != "true" ]]; then
        INSTALL_DIR="$(prompt_value "Install directory to remove" "${INSTALL_DIR}" \
            "Confirm the folder that holds this OpenBlockPerf install. Default is the usual path.")"
        rebind_paths
        echo >&2
        echo "Will remove:" >&2
        echo "  unit:    ${SERVICE_FILE}" >&2
        echo "  wrapper: ${WRAPPER_COMMAND}" >&2
        echo "  tree:    ${INSTALL_DIR}" >&2
        if [[ -d "${INSTALL_DIR}" ]]; then
            echo >&2
            echo "Top-level contents:" >&2
            ls -la "${INSTALL_DIR}" 2>/dev/null | head -n 25 >&2 || true
        fi
        confirm_step "Confirm full removal" \
            "Irreversible wipe of the paths above. Recommended: only continue if this is the OpenBlockPerf install you intend to delete. Continuing requires sudo; the password prompt follows immediately."
        BOOTSTRAP_AUTO="true"
        need_root
    fi
    remove_installation
}

# Fetch latest blockperf-install.sh from main; replace self and re-exec if changed.
maybe_refresh_installer() {
    local remote_url="https://raw.githubusercontent.com/${GITHUB_REPO}/main/blockperf-install.sh"
    local tmp remote_ver self_path
    print_step "Installer script"
    echo "Checking ${remote_url} for a newer bootstrap script…" >&2
    tmp="$(mktemp)"
    if ! obp_download "${remote_url}" "${tmp}" 2>/dev/null; then
        rm -f "${tmp}"
        warn "Could not download remote installer; continuing with local ${INSTALLER_VERSION}"
        return 0
    fi
    remote_ver="$(grep -E '^INSTALLER_VERSION=' "${tmp}" | head -n1 | cut -d= -f2- | tr -d '"')"
    if [[ -z "${remote_ver}" ]]; then
        rm -f "${tmp}"
        warn "Remote installer has no INSTALLER_VERSION; skipping self-update"
        return 0
    fi
    if [[ "${remote_ver}" == "${INSTALLER_VERSION}" ]]; then
        # Same version string: still replace if content differs (hotfixes).
        if command -v sha256sum &>/dev/null && [[ -f "$0" ]]; then
            local local_hash remote_hash
            local_hash="$(sha256sum "$0" | awk '{print $1}')"
            remote_hash="$(sha256sum "${tmp}" | awk '{print $1}')"
            if [[ "${local_hash}" == "${remote_hash}" ]]; then
                rm -f "${tmp}"
                ok "Installer script up to date (${INSTALLER_VERSION})"
                return 0
            fi
            info "Same version ${INSTALLER_VERSION} but content differs; offering refresh"
        else
            rm -f "${tmp}"
            ok "Installer script up to date (${INSTALLER_VERSION})"
            return 0
        fi
    else
        info "Local installer ${INSTALLER_VERSION} → remote ${remote_ver}"
    fi
    confirm_step "Refresh installer script" \
        "Replace this script with the copy from main (${remote_ver}) and re-run the same command. Recommended: yes before binary update."
    self_path="$(readlink -f "$0" 2>/dev/null || realpath "$0" 2>/dev/null || printf '%s' "$0")"
    if [[ ! -w "${self_path}" ]]; then
        rm -f "${tmp}"
        die "Cannot write ${self_path}; re-download the installer or run from a writable path"
    fi
    cp "${tmp}" "${self_path}"
    rm -f "${tmp}"
    chmod +x "${self_path}" || true
    ok "Wrote ${self_path} (${remote_ver}); re-executing…"
    # Avoid update loop: mark that we already refreshed once this invocation chain.
    exec env INSTALLER_SELF_REFRESHED=true bash "${self_path}" "${ORIG_ARGS[@]}"
}

# Streamlined day-2 update: refresh installer, then blockperf update.
run_update_mode() {
    print_step "Update OpenBlockPerf"
    echo "Day-2 path: optionally refresh this bootstrap script, then run blockperf update." >&2
    if [[ "${INTERNAL_CONTINUE}" != "true" ]]; then
        INSTALL_DIR="$(prompt_value "Install directory" "${INSTALL_DIR}" \
            "Folder that already holds the managed blockperf binary.")"
        rebind_paths
        if [[ "${INSTALLER_SELF_REFRESHED:-false}" != "true" ]]; then
            maybe_refresh_installer
        fi
        if [[ ! -x "${BIN_PATH}" ]]; then
            die "No binary at ${BIN_PATH}. Use default install mode first (omit --update)."
        fi
        confirm_step "Run blockperf update" \
            "Uses the installed binary to fetch the latest release (stable unless --allow-beta / RELEASE_VERSION). Continuing may require sudo for the binary updater."
        BOOTSTRAP_AUTO="true"
        need_root
    fi
    rebind_paths
    [[ -x "${BIN_PATH}" ]] || die "No binary at ${BIN_PATH}"
    local uargs=(update --install-dir "${INSTALL_DIR}" --yes)
    [[ -n "${RELEASE_VERSION}" ]] && uargs+=(--version "${RELEASE_VERSION}")
    [[ "${ALLOW_BETA}" == "true" ]] && uargs+=(--allow-beta)
    ok "Handing off to ${BIN_PATH} update"
    exec "${BIN_PATH}" "${uargs[@]}"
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

binary_source_label() {
    if [[ -n "${LOCAL_BINARY}" ]]; then
        echo "LOCAL_BINARY=${LOCAL_BINARY}"
    elif [[ "${FROM_SOURCE}" == "true" ]]; then
        echo "cargo --from-source"
    elif [[ "${ALLOW_BETA}" == "true" ]]; then
        echo "GitHub Release (musl; beta allowed)"
    else
        echo "GitHub Release (musl, stable only)"
    fi
}

print_plan() {
    print_step "Installation Plan"
    echo "  Mode:          ${MODE}" >&2
    echo "  Install dir:   ${INSTALL_DIR}" >&2
    echo "  Service user:  ${SERVICE_USER}:${SERVICE_GROUP}" >&2
    echo "  Binary source: $(binary_source_label)" >&2
    echo "  Host tools:    curl|wget, tar, sha256sum, systemctl (checked)" >&2
    echo "  Next:          blockperf init (node unit, log source, systemd)" >&2
}

main() {
    ORIG_ARGS=("$@")
    parse_args "$@"
    require_linux
    rebind_paths
    API_KEY="${API_KEY:-${OPENBLOCKPERF_API_KEY:-}}"

    # Dedicated day-2 / teardown paths (no install wizard).
    if [[ "${MODE}" == "remove" ]]; then
        run_remove_mode
        exit 0
    fi
    if [[ "${MODE}" == "update" ]]; then
        run_update_mode
        exit 0
    fi

    if [[ "${INTERNAL_CONTINUE}" != "true" ]]; then
        print_welcome
        resolve_operator_choices
        ensure_host_tools
        print_plan
        confirm_step "Confirm installation plan" \
            "Review the installation plan above. Continuing requires elevated sudo rights for the service user, install directory, binary, and PATH wrapper. Recommended: continue if the plan looks right; the sudo password prompt follows immediately."
        # Plan confirmation is the last gate; elevate now without another question.
        BOOTSTRAP_AUTO="true"
        need_root
    else
        # Values already chosen before sudo re-exec (install path only).
        [[ -n "${SERVICE_USER}" ]] || die "SERVICE_USER missing after sudo re-exec"
        if [[ -z "${SERVICE_GROUP}" ]]; then
            if id "${SERVICE_USER}" &>/dev/null; then
                SERVICE_GROUP="$(id -gn "${SERVICE_USER}")"
            else
                SERVICE_GROUP="${SERVICE_USER}"
            fi
        fi
        rebind_paths
        echo >&2
        echo -e "${BOLD}${CYAN}### OpenBlockPerf bootstrap ${INSTALLER_VERSION} ###${NC} (continuing with sudo)" >&2
        ensure_host_tools
    fi

    confirm_step "Prepare service user and install directory" \
        "Creates ${INSTALL_DIR} if needed and ensures user ${SERVICE_USER} exists (and journal access when useful). Recommended: yes."
    ensure_service_user
    mkdir -p "${BIN_DIR}"
    chown "${SERVICE_USER}:${SERVICE_GROUP}" "${INSTALL_DIR}" || true

    if [[ "${FROM_SOURCE}" == "true" ]]; then
        confirm_step "Build from source" \
            "Requires a local Rust toolchain. Recommended only for developers; operators should use the GitHub musl release."
        build_from_source
    fi

    if [[ -n "${LOCAL_BINARY}" ]]; then
        confirm_step "Install local binary" \
            "Copies ${LOCAL_BINARY} → ${BIN_PATH}. Recommended for field tests before a release is published."
        [[ -x "${LOCAL_BINARY}" ]] || die "LOCAL_BINARY not executable: ${LOCAL_BINARY}"
        LOCAL_BUILD_FLAG="true"
        install_binary_file "${LOCAL_BINARY}"
    else
        confirm_step "Download release" \
            "Download and verify the latest stable musl release from GitHub Releases (SHA256SUMS). Recommended for production relays."
        tmp="$(mktemp -d)"
        # shellcheck disable=SC2064
        trap "rm -rf '${tmp}'" RETURN
        extracted="$(obp_download_and_verify "${tmp}")"
        install_binary_file "${extracted}"
    fi

    confirm_step "Write PATH wrapper" \
        "Adds ${WRAPPER_COMMAND} pointing at the managed binary and config. Recommended: yes."
    write_wrapper
    [[ -d "${INSTALL_DIR}/venv" ]] && rm -rf "${INSTALL_DIR}/venv" && ok "Removed legacy venv"

    if [[ "${SKIP_INIT}" == "true" ]]; then
        warn "Skipping init. Next: ${BIN_PATH} init"
        exit 0
    fi

    confirm_step "Run init wizard" \
        "Init discovers your node unit and log source, writes config.json and openblockperf.service (After=/PartOf= the node), then starts the collector. Recommended: yes."
    run_init_handoff
}

main "$@"
