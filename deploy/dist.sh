#!/usr/bin/env bash
# Build and package a self-contained, zero-Docker WPRS (wprs) release tarball.
#
# Output:
#   <out-dir>/wprs-<version>-<os>-<arch>.tar.gz
#   <out-dir>/wprs-<version>-<os>-<arch>.tar.gz.sha256
#
# Examples:
#   ./deploy/dist.sh
#   ./deploy/dist.sh --slim
#   ./deploy/dist.sh --no-build --binary target/release/wprs --slim
#   ./deploy/dist.sh --target aarch64-unknown-linux-gnu --version 0.2.0 --slim

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

VERSION=""
TARGET=""
BINARY_PATH=""
NO_BUILD=0
SLIM=0
NO_STRIP=0
DRY_RUN=0
OUT_DIR="${REPO_ROOT}/dist"

usage() {
    cat <<'EOF'
Usage: deploy/dist.sh [OPTIONS]

Build and package a self-contained WPRS (wprs) release tarball with
SHA-256 checksum. Zero Docker required.

Options:
  --version <ver>     Release version (default: workspace version in Cargo.toml)
  --target <triple>   Rust target triple (e.g. x86_64-unknown-linux-gnu,
                      aarch64-unknown-linux-gnu, aarch64-apple-darwin)
  --binary <path>     Use a prebuilt wprs binary instead of running cargo build
  --no-build          Skip cargo build (expects binary in target/[<target>/]release/wprs)
  --slim              Strip .map files and unminified .js/.css where a .min.* sibling
                      exists (~43% smaller assets, 100% of production assets kept)
  --out-dir <dir>     Output directory (default: ./dist)
  --no-strip          Do not strip debug symbols from the packaged binary
  --dry-run           Show what would be built and packaged without writing files
  -h, --help          Show this help message
EOF
}

log() {
    printf '[dist] %s\n' "$*"
}

die() {
    printf '[dist] ERROR: %s\n' "$*" >&2
    exit 1
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            [[ $# -ge 2 ]] || die "--version requires a value"
            VERSION="$2"
            shift 2
            ;;
        --target)
            [[ $# -ge 2 ]] || die "--target requires a value"
            TARGET="$2"
            shift 2
            ;;
        --binary)
            [[ $# -ge 2 ]] || die "--binary requires a value"
            BINARY_PATH="$2"
            NO_BUILD=1
            shift 2
            ;;
        --no-build)
            NO_BUILD=1
            shift
            ;;
        --slim)
            SLIM=1
            shift
            ;;
        --out-dir)
            [[ $# -ge 2 ]] || die "--out-dir requires a value"
            OUT_DIR="$2"
            shift 2
            ;;
        --no-strip)
            NO_STRIP=1
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "Unknown option: $1 (try --help)"
            ;;
    esac
done

detect_version() {
    if [[ -n "${VERSION}" ]]; then
        printf '%s' "${VERSION#v}"
        return
    fi
    local cargo_ver
    cargo_ver="$(awk '
        /^\[workspace\.package\]/ { in_pkg=1; next }
        /^\[/ { in_pkg=0 }
        in_pkg && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"/, "")
            gsub(/".*/, "")
            print
            exit
        }
    ' "${REPO_ROOT}/Cargo.toml")"
    [[ -n "${cargo_ver}" ]] || cargo_ver="0.1.0"
    printf '%s' "${cargo_ver#v}"
}

detect_os_arch() {
    if [[ -n "${TARGET}" ]]; then
        case "${TARGET}" in
            x86_64-unknown-linux-*)  printf 'linux x86_64' ;;
            aarch64-unknown-linux-*) printf 'linux aarch64' ;;
            x86_64-apple-darwin)     printf 'darwin x86_64' ;;
            aarch64-apple-darwin)    printf 'darwin arm64' ;;
            *)
                local arch_part os_part
                arch_part="${TARGET%%-*}"
                case "${TARGET}" in
                    *linux*)  os_part="linux" ;;
                    *darwin*) os_part="darwin" ;;
                    *windows*) os_part="windows" ;;
                    *) os_part="unknown" ;;
                esac
                printf '%s %s' "${os_part}" "${arch_part}"
                ;;
        esac
        return
    fi

    local raw_os raw_arch os_name arch_name
    raw_os="$(uname -s)"
    raw_arch="$(uname -m)"

    case "${raw_os}" in
        Linux)  os_name="linux" ;;
        Darwin) os_name="darwin" ;;
        *)      os_name="$(printf '%s' "${raw_os}" | tr '[:upper:]' '[:lower:]')" ;;
    esac

    case "${raw_arch}" in
        x86_64|amd64)  arch_name="x86_64" ;;
        aarch64|arm64)
            if [[ "${os_name}" == "darwin" ]]; then
                arch_name="arm64"
            else
                arch_name="aarch64"
            fi
            ;;
        *) arch_name="${raw_arch}" ;;
    esac

    printf '%s %s' "${os_name}" "${arch_name}"
}

sha256_file() {
    local dir="$1"
    local filename="$2"
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "${dir}" && sha256sum "${filename}")
    elif command -v shasum >/dev/null 2>&1; then
        (cd "${dir}" && shasum -a 256 "${filename}")
    else
        die "Neither sha256sum nor shasum found in PATH"
    fi
}

slim_assets() {
    local assets_dir="$1"
    local removed=0

    while IFS= read -r -d '' file; do
        rm -f "${file}"
        removed=$((removed + 1))
    done < <(find "${assets_dir}" -type f -name '*.map' -print0)

    while IFS= read -r -d '' file; do
        case "${file}" in
            *.min.js|\
            */wp-includes/js/wp-tooltip.js|\
            */wp-admin/js/site-icon.js|\
            */wp-includes/js/customize-models.js|\
            */wp-includes/js/customize-views.js|\
            */wp-admin/js/svg-painter.js) continue ;;
        esac
        local min_sibling="${file%.js}.min.js"
        if [[ -f "${min_sibling}" ]]; then
            rm -f "${file}"
            removed=$((removed + 1))
        fi
    done < <(find "${assets_dir}" -type f -name '*.js' -print0)

    while IFS= read -r -d '' file; do
        case "${file}" in
            *.min.css|*/wp-content/themes/*) continue ;;
        esac
        local min_sibling="${file%.css}.min.css"
        if [[ -f "${min_sibling}" ]]; then
            rm -f "${file}"
            removed=$((removed + 1))
        fi
    done < <(find "${assets_dir}" -type f -name '*.css' -print0)

    log "Slim mode removed ${removed} source-map / unminified duplicate asset files"
}

RESOLVED_VERSION="$(detect_version)"
read -r OS_NAME ARCH_NAME <<<"$(detect_os_arch)"

BUNDLE_NAME="wprs-${RESOLVED_VERSION}-${OS_NAME}-${ARCH_NAME}"
TARBALL_NAME="${BUNDLE_NAME}.tar.gz"
TARBALL_PATH="${OUT_DIR}/${TARBALL_NAME}"
CHECKSUM_PATH="${TARBALL_PATH}.sha256"

if [[ -z "${BINARY_PATH}" ]]; then
    if [[ -n "${TARGET}" ]]; then
        BINARY_PATH="${REPO_ROOT}/target/${TARGET}/release/wprs"
    else
        BINARY_PATH="${REPO_ROOT}/target/release/wprs"
    fi
fi

BUILD_CMD=(cargo build --release --locked -p wprs --bin wprs)
if [[ -n "${TARGET}" ]]; then
    BUILD_CMD+=(--target "${TARGET}")
fi

log "Version:     ${RESOLVED_VERSION}"
log "Platform:    ${OS_NAME}-${ARCH_NAME}"
log "Binary:      ${BINARY_PATH}"
log "Slim assets: $([[ "${SLIM}" -eq 1 ]] && echo "yes" || echo "no")"
log "Output:      ${TARBALL_PATH}"

if [[ "${DRY_RUN}" -eq 1 ]]; then
    if [[ "${NO_BUILD}" -eq 0 ]]; then
        log "[dry-run] Would run: ${BUILD_CMD[*]}"
    else
        log "[dry-run] Would reuse binary: ${BINARY_PATH}"
    fi
    log "[dry-run] Would stage ${BUNDLE_NAME}/ containing:"
    log "[dry-run]   bin/wprs"
    log "[dry-run]   assets/ (from ${REPO_ROOT}/assets, slim=${SLIM})"
    log "[dry-run]   wprs.toml.example"
    log "[dry-run]   deploy/wprs.toml.prod.example"
    log "[dry-run]   deploy/wprs.service"
    log "[dry-run]   deploy/Caddyfile"
    log "[dry-run]   deploy/nginx.conf"
    log "[dry-run]   deploy/install.sh"
    log "[dry-run]   LICENSE"
    log "[dry-run]   NOTICE"
    log "[dry-run]   VERSION"
    log "[dry-run] Would write ${TARBALL_PATH} and ${CHECKSUM_PATH}"
    exit 0
fi

if [[ "${NO_BUILD}" -eq 0 ]]; then
    command -v cargo >/dev/null 2>&1 || die "cargo not found in PATH (or pass --binary <path>)"
    log "Building production release binary..."
    (
        cd "${REPO_ROOT}"
        CARGO_INCREMENTAL=0 "${BUILD_CMD[@]}"
    )
fi

[[ -f "${BINARY_PATH}" ]] || die "Binary not found at ${BINARY_PATH}"
[[ -d "${REPO_ROOT}/assets" ]] || die "Static assets directory not found at ${REPO_ROOT}/assets"

STAGE_PARENT="$(mktemp -d "${TMPDIR:-/tmp}/wprs-dist.XXXXXX")"
cleanup() {
    rm -rf "${STAGE_PARENT}"
}
trap cleanup EXIT

STAGE_DIR="${STAGE_PARENT}/${BUNDLE_NAME}"
mkdir -p "${STAGE_DIR}/bin" "${STAGE_DIR}/assets" "${STAGE_DIR}/deploy"

log "Staging binary..."
cp "${BINARY_PATH}" "${STAGE_DIR}/bin/wprs"
chmod 0755 "${STAGE_DIR}/bin/wprs"

if [[ "${NO_STRIP}" -eq 0 ]] && command -v strip >/dev/null 2>&1; then
    # Ignore strip failures when cross-compiling with a host strip binary.
    if strip "${STAGE_DIR}/bin/wprs" 2>/dev/null; then
        log "Stripped debug symbols from bin/wprs"
    else
        log "Skipped stripping bin/wprs (cross-target or already stripped)"
    fi
fi

log "Staging static web assets..."
cp -R "${REPO_ROOT}/assets/." "${STAGE_DIR}/assets/"
if [[ -d "${REPO_ROOT}/wp-content" ]]; then
    mkdir -p "${STAGE_DIR}/assets/wp-content"
    cp -R "${REPO_ROOT}/wp-content/." "${STAGE_DIR}/assets/wp-content/"
    # Strip Rust source/manifest files from compiled theme/plugin crates inside wp-content/.
    find "${STAGE_DIR}/assets/wp-content" \( -name 'Cargo.toml' -o -name 'Cargo.lock' -o -name '*.rs' \) -delete
    find "${STAGE_DIR}/assets/wp-content" -type d \( -name 'src' -o -name 'target' -o -name 'tests' \) -prune -exec rm -rf {} +
fi
# Never ship local uploads or cache inside a release bundle.
rm -rf "${STAGE_DIR}/assets/wp-content/uploads" \
       "${STAGE_DIR}/assets/wp-content/cache" \
       "${STAGE_DIR}/assets/wp-content/languages"

if [[ "${SLIM}" -eq 1 ]]; then
    slim_assets "${STAGE_DIR}/assets"
fi

log "Staging config and deployment templates..."
cp "${REPO_ROOT}/wprs.toml.example" "${STAGE_DIR}/wprs.toml.example"
cp "${REPO_ROOT}/deploy/wprs.toml.prod.example" "${STAGE_DIR}/deploy/wprs.toml.prod.example"
cp "${REPO_ROOT}/deploy/wprs.service" "${STAGE_DIR}/deploy/wprs.service"
cp "${REPO_ROOT}/deploy/Caddyfile" "${STAGE_DIR}/deploy/Caddyfile"
cp "${REPO_ROOT}/deploy/nginx.conf" "${STAGE_DIR}/deploy/nginx.conf"
cp "${REPO_ROOT}/deploy/install.sh" "${STAGE_DIR}/deploy/install.sh"
chmod 0755 "${STAGE_DIR}/deploy/install.sh"
cp "${REPO_ROOT}/LICENSE" "${STAGE_DIR}/LICENSE"
cp "${REPO_ROOT}/NOTICE" "${STAGE_DIR}/NOTICE"
printf '%s\n' "${RESOLVED_VERSION}" > "${STAGE_DIR}/VERSION"

mkdir -p "${OUT_DIR}"
log "Creating ${TARBALL_PATH}..."
COPYFILE_DISABLE=1 tar -C "${STAGE_PARENT}" -czf "${TARBALL_PATH}" "${BUNDLE_NAME}"

sha256_file "${OUT_DIR}" "${TARBALL_NAME}" > "${CHECKSUM_PATH}"

TAR_SIZE="$(du -h "${TARBALL_PATH}" | awk '{print $1}')"
log "Done: ${TARBALL_PATH} (${TAR_SIZE})"
log "SHA-256: $(cat "${CHECKSUM_PATH}")"
