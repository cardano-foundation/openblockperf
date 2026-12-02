#!/usr/bin/env bash
# Shared binary install helpers for OpenBlockPerf shell installers.
# Sourced by blockperf-install.sh and blockperf-install-amaru.sh.
# When curl|bash runs a single script, the installer embeds a fetch of this
# file from the same GitHub ref as the installer version.

: "${INSTALL_DIR:=/opt/cardano/openblockperf}"
: "${WRAPPER_COMMAND:=/usr/local/bin/blockperf}"
: "${GITHUB_REPO:=cardano-foundation/openblockperf}"
: "${RELEASE_VERSION:=}"
: "${LOCAL_BINARY:=}"
: "${RELEASE_ASSET_PREFIX:=blockperf}"

BIN_DIR="${BIN_DIR:-${INSTALL_DIR}/bin}"
BIN_PATH="${BIN_PATH:-${BIN_DIR}/blockperf}"
PREV_BIN_PATH="${PREV_BIN_PATH:-${BIN_DIR}/blockperf.prev}"
PREV_SERVICE_FILE="${PREV_SERVICE_FILE:-${SERVICE_FILE:-/etc/systemd/system/openblockperf.service}.prev}"
CONFIG_FILE="${CONFIG_FILE:-${INSTALL_DIR}/config.json}"

obp_detect_arch() {
    local m
    m="$(uname -m)"
    case "${m}" in
        x86_64|amd64) echo "x86_64-unknown-linux-musl" ;;
        aarch64|arm64) echo "aarch64-unknown-linux-musl" ;;
        *) die "Unsupported architecture: ${m} (need x86_64 or aarch64)" ;;
    esac
}

obp_release_tag() {
    if [[ -n "${RELEASE_VERSION}" ]]; then
        echo "v${RELEASE_VERSION#v}"
    else
        # Follow /releases/latest redirect; no jq required.
        local effective
        effective="$(curl -fsSLI -o /dev/null -w '%{url_effective}' \
            "https://github.com/${GITHUB_REPO}/releases/latest")"
        echo "${effective##*/}"
    fi
}

obp_asset_names() {
    local tag arch
    tag="$(obp_release_tag)"
    [[ -n "${tag}" ]] || die "Could not resolve a GitHub release tag. Set RELEASE_VERSION=0.1.0 or pass --binary."
    arch="$(obp_detect_arch)"
    echo "${tag}"
    echo "${RELEASE_ASSET_PREFIX}-${tag}-${arch}.tar.gz"
    echo "SHA256SUMS"
}

obp_download_and_verify() {
    local dest_dir="$1"
    mkdir -p "${dest_dir}"
    local tag archive sums url_base
    tag="$(obp_asset_names | sed -n '1p')"
    archive="$(obp_asset_names | sed -n '2p')"
    sums="$(obp_asset_names | sed -n '3p')"
    url_base="https://github.com/${GITHUB_REPO}/releases/download/${tag}"

    ok "Downloading ${archive} from ${tag} ..."
    if ! curl -fsSL "${url_base}/${archive}" -o "${dest_dir}/${archive}"; then
        die "Failed to download ${url_base}/${archive}"
    fi
    if ! curl -fsSL "${url_base}/${sums}" -o "${dest_dir}/${sums}"; then
        die "Failed to download checksums ${url_base}/${sums}"
    fi
    (
        cd "${dest_dir}"
        local expected actual
        expected="$(grep -E "[[:space:]]${archive}\$" "${sums}" | awk '{print $1}')"
        [[ -n "${expected}" ]] || die "No checksum entry for ${archive} in ${sums}"
        if command -v sha256sum &>/dev/null; then
            actual="$(sha256sum "${archive}" | awk '{print $1}')"
        else
            actual="$(shasum -a 256 "${archive}" | awk '{print $1}')"
        fi
        if [[ "${actual}" != "${expected}" ]]; then
            die "Checksum mismatch for ${archive}: expected ${expected}, got ${actual}"
        fi
        ok "Checksum verified for ${archive}"
        tar -xzf "${archive}"
    )
    local extracted
    extracted="$(find "${dest_dir}" -type f -name blockperf | head -n1)"
    [[ -n "${extracted}" && -x "${extracted}" ]] || die "Archive did not contain an executable blockperf"
    echo "${extracted}"
}

obp_backup_for_rollback() {
    if [[ -x "${BIN_PATH}" ]]; then
        cp -a "${BIN_PATH}" "${PREV_BIN_PATH}"
        ok "Saved previous binary to ${PREV_BIN_PATH}"
    fi
    if [[ -f "${SERVICE_FILE}" ]]; then
        cp -a "${SERVICE_FILE}" "${PREV_SERVICE_FILE}"
        ok "Saved previous unit to ${PREV_SERVICE_FILE}"
    fi
}

obp_install_binary_file() {
    local src="$1"
    [[ -f "${src}" ]] || die "Binary not found: ${src}"
    mkdir -p "${BIN_DIR}"
    if [[ "$(id -u)" -eq 0 ]]; then
        install -o root -g root -m 755 "${src}" "${BIN_PATH}"
    else
        # Non-root smoke / local staging: keep caller ownership.
        install -m 755 "${src}" "${BIN_PATH}"
    fi
    ok "Installed binary: ${BIN_PATH}"
}

obp_install_release_or_local_binary() {
    if [[ -n "${LOCAL_BINARY}" ]]; then
        [[ -x "${LOCAL_BINARY}" ]] || die "LOCAL_BINARY is not executable: ${LOCAL_BINARY}"
        obp_backup_for_rollback
        obp_install_binary_file "${LOCAL_BINARY}"
        return 0
    fi
    local tmp extracted
    tmp="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '${tmp}'" RETURN
    extracted="$(obp_download_and_verify "${tmp}")"
    obp_backup_for_rollback
    obp_install_binary_file "${extracted}"
}

obp_rollback_binary() {
    if [[ -x "${PREV_BIN_PATH}" ]]; then
        install -o root -g root -m 755 "${PREV_BIN_PATH}" "${BIN_PATH}"
        warn "Restored previous binary from ${PREV_BIN_PATH}"
    fi
    if [[ -f "${PREV_SERVICE_FILE}" ]]; then
        cp -a "${PREV_SERVICE_FILE}" "${SERVICE_FILE}"
        systemctl daemon-reload || true
        warn "Restored previous unit from ${PREV_SERVICE_FILE}"
    fi
}

obp_restrict_config_perms() {
    # API key lives here: owner service user, group service group, no world read.
    if [[ -f "${CONFIG_FILE}" ]]; then
        chown "${SERVICE_USER}:${SERVICE_GROUP}" "${CONFIG_FILE}"
        chmod 640 "${CONFIG_FILE}"
    fi
}

obp_remove_legacy_venv() {
    if [[ -d "${INSTALL_DIR}/venv" ]]; then
        ok "Removing legacy Python venv at ${INSTALL_DIR}/venv"
        rm -rf "${INSTALL_DIR}/venv"
    fi
}

obp_write_wrapper() {
    ok "Writing wrapper command: ${WRAPPER_COMMAND}"
    mkdir -p "$(dirname "${WRAPPER_COMMAND}")"
    cat > "${WRAPPER_COMMAND}" <<EOF
#!/usr/bin/env bash
# Default config for CLI convenience; explicit --config still overrides.
export OPENBLOCKPERF_CONFIG="\${OPENBLOCKPERF_CONFIG:-${CONFIG_FILE}}"
exec "${BIN_PATH}" "\$@"
EOF
    if [[ "$(id -u)" -eq 0 ]]; then
        chown root:root "${WRAPPER_COMMAND}"
    fi
    chmod 755 "${WRAPPER_COMMAND}"
}

obp_managed_cleanup_paths() {
    # Only known managed paths (never wipe arbitrary trees).
    echo "${BIN_PATH}"
    echo "${PREV_BIN_PATH}"
    echo "${WRAPPER_COMMAND}"
    echo "${SERVICE_FILE}"
    echo "${PREV_SERVICE_FILE}"
    echo "${INSTALL_DIR}/venv"
}

# --- CLI delegation (Phase 4): Bash obtains/verifies the binary; setup/upgrade
# lives in `blockperf init` / `blockperf update`. ---

obp_delegate_update() {
    local args=(update --install-dir "${INSTALL_DIR}")
    if [[ "${DRY_RUN:-false}" == "true" ]]; then
        args+=(--check)
    else
        args+=(--yes)
    fi
    if [[ -n "${RELEASE_VERSION:-}" ]]; then
        args+=(--version "${RELEASE_VERSION}")
    fi
    if [[ -n "${LOCAL_BINARY:-}" ]]; then
        local arts
        arts="$(mktemp -d)"
        cp -a "${LOCAL_BINARY}" "${arts}/blockperf"
        args+=(--local-artifact-dir "${arts}" --allow-replace-local)
        # shellcheck disable=SC2064
        trap "rm -rf '${arts}'" RETURN
    fi
    [[ -x "${BIN_PATH}" ]] || die "No runnable ${BIN_PATH}; install or set LOCAL_BINARY first"
    ok "Delegating to: ${BIN_PATH} ${args[*]}"
    "${BIN_PATH}" "${args[@]}"
}

obp_delegate_init() {
    local args=(init --install-dir "${INSTALL_DIR}")
    if [[ "${ASSUME_YES:-false}" == "true" || "${YES:-false}" == "true" ]]; then
        args+=(--yes)
    fi
    if [[ "${DRY_RUN:-false}" == "true" ]]; then
        args+=(--dry-run)
    fi
    if [[ -n "${LOCAL_BINARY:-}" ]]; then
        args+=(--local-build)
    fi
    # Optional mapped flags from installer env / CLI (when set).
    if [[ -n "${CLI_NODE_KIND:-${NODE_KIND:-}}" ]]; then
        args+=(--node-kind "${CLI_NODE_KIND:-${NODE_KIND}}")
    fi
    if [[ -n "${CLI_TRACER_LOG_FILE:-${TRACER_LOG_FILE:-}}" ]]; then
        args+=(--tracer-log-file "${CLI_TRACER_LOG_FILE:-${TRACER_LOG_FILE}}")
    fi
    if [[ -n "${CLI_NODE_UNIT_NAME:-${NODE_UNIT_NAME:-}}" ]]; then
        args+=(--node-unit-name "${CLI_NODE_UNIT_NAME:-${NODE_UNIT_NAME}}")
    fi
    if [[ -n "${CLI_LOGFILE_HOST_FILTER:-${LOGFILE_HOST_FILTER:-}}" ]]; then
        args+=(--logfile-host-filter "${CLI_LOGFILE_HOST_FILTER:-${LOGFILE_HOST_FILTER}}")
    fi
    if [[ -n "${CLI_NODE_SYSTEMD_UNIT:-${NODE_SYSTEMD_UNIT:-}}" ]]; then
        args+=(--node-systemd-unit "${CLI_NODE_SYSTEMD_UNIT:-${NODE_SYSTEMD_UNIT}}")
    fi
    if [[ -n "${NODE_NAME:-}" ]]; then
        args+=(--node-name "${NODE_NAME}")
    fi
    if [[ -n "${SERVICE_USER:-}" ]]; then
        args+=(--service-user "${SERVICE_USER}")
    fi
    if [[ -n "${SERVICE_GROUP:-}" ]]; then
        args+=(--service-group "${SERVICE_GROUP}")
    fi
    [[ -x "${BIN_PATH}" ]] || die "No runnable ${BIN_PATH}; bootstrap the binary first"
    ok "Delegating setup to: ${BIN_PATH} ${args[*]}"
    "${BIN_PATH}" "${args[@]}"
}
