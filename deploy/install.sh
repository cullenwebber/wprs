#!/usr/bin/env bash
# One-command zero-Docker installer for WPRS (wprs) on Linux VPS and macOS.
#
# Installs /usr/local/bin/wprs, copies static runtime assets into /srv/wprs,
# creates the wprs system user and writable directories, generates a hardened
# /srv/wprs/wprs.toml with 8 CSPRNG secrets, initializes the WPRS database,
# installs & enables systemd (on Linux), and optionally configures Caddy HTTPS.
#
# Examples:
#   sudo ./deploy/install.sh --tarball ./dist/wprs-0.1.0-linux-x86_64.tar.gz \
#       --domain example.com --db-pass 's3cr3t' --enable-caddy
#   curl -fsSL https://raw.githubusercontent.com/cullenwebber/wprs/main/deploy/install.sh \
#       | sudo bash -s -- --domain example.com --db-pass 's3cr3t' --enable-caddy
#   ./deploy/install.sh --dry-run --domain example.com --db-pass testpass

set -euo pipefail

REPO="${WPRS_REPO:-cullenwebber/wprs}"
VERSION="latest"
TARBALL=""
CHECKSUM_FILE=""
SKIP_CHECKSUM=0

INSTALL_DIR="/srv/wprs"
BIN_DIR="/usr/local/bin"
LOG_DIR="/var/log/wprs"
SYSTEMD_DIR="/etc/systemd/system"
SERVICE_USER="wprs"
SERVICE_GROUP="wprs"

DOMAIN=""
SCHEME="https"
SITE_TITLE="My WPRS Site"
ADMIN_USER="admin"
ADMIN_EMAIL=""
ADMIN_PASS=""

DB_DRIVER="mysql"
DB_URL=""
SQLITE_PATH=""
DB_HOST="127.0.0.1"
DB_PORT="3306"
DB_NAME="wprs"
DB_USER="wprs"
DB_PASS=""
DB_PREFIX="wp_"

LISTEN_ADDR="127.0.0.1:8080"
MULTISITE=0
SUBDOMAINS=0
ENABLE_CADDY=0
INSTALL_MARIADB=0
SKIP_DB_INSTALL=0
SKIP_SYSTEMD=0
MANAGED_UPDATES=0
FORCE_CONFIG=0
NON_INTERACTIVE=0
DRY_RUN=0

usage() {
    cat <<'EOF'
Usage: deploy/install.sh [OPTIONS]

Install and configure WPRS (wprs) on Linux or macOS without Docker.

Source options:
  --tarball <path>       Install from a local wprs-*.tar.gz release bundle
  --checksum <path>      SHA-256 checksum file for --tarball (auto-detected if <tarball>.sha256 exists)
  --skip-checksum        Skip SHA-256 verification for a local tarball
  --version <ver>        GitHub Release tag to download (default: latest)
  --repo <owner/repo>    GitHub repository for releases (default: cullenwebber/wprs)

Site & database options:
  --domain <host>        Public site domain (e.g. example.com)
  --scheme <https|http>  URL scheme for WP_HOME/WP_SITEURL (default: https)
  --title <text>         Site title (default: "My WPRS Site")
  --admin-user <name>    Initial administrator username (default: admin)
  --admin-pass <pass>    Initial administrator password (default: auto-generated once by wprs)
  --email <addr>         Administrator email (default: admin@<domain>)
  --sqlite               Use embedded SQLite (no MariaDB/MySQL server needed)
  --sqlite-path <path>   Custom SQLite file path (default: <install-dir>/wp-content/database/site.sqlite)
  --postgres-url <url>   Use PostgreSQL / Neon via connection URL (implies driver=postgres)
  --db-host <host>       MySQL host (default: 127.0.0.1)
  --db-port <port>       MySQL port (default: 3306)
  --db-name <name>       MySQL database name (default: wprs)
  --db-user <user>       MySQL username (default: wprs)
  --db-pass <pass>       MySQL password
  --db-prefix <prefix>   Table prefix (default: wp_)
  --multisite            Initialize WPRS Multisite network tables & config
  --subdomains           Use subdomain multisite mode (requires --multisite)

Runtime & system options:
  --install-dir <dir>    Site root directory (default: /srv/wprs)
  --bin-dir <dir>        Binary install directory (default: /usr/local/bin)
  --log-dir <dir>        Log directory (default: /var/log/wprs)
  --listen <addr:port>   Internal HTTP listen address (default: 127.0.0.1:8080)
  --install-mariadb      Install local MariaDB and provision the database & user automatically
  --enable-caddy         Configure & reload Caddy for automatic Let's Encrypt HTTPS
  --skip-db-install      Skip running `wprs install` (keep existing DB or use web installer)
  --skip-systemd         Do not install or start the systemd service
  --managed-updates      Keep binary and wp-admin/wp-includes read-only (disable WP-Admin 1-click core updates)
  --force-config         Overwrite an existing wprs.toml (backs up old file first)
  --non-interactive      Never prompt for missing values
  --dry-run              Print every action without modifying the system
  -h, --help             Show this help message
EOF
}

log() {
    printf '[install] %s\n' "$*"
}

warn() {
    printf '[install] WARNING: %s\n' "$*" >&2
}

die() {
    printf '[install] ERROR: %s\n' "$*" >&2
    exit 1
}

run_cmd() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        printf '[dry-run] %s\n' "$*"
    else
        "$@"
    fi
}

toml_escape() {
    local s="$1"
    s="${s//\\/\\\\}"
    s="${s//\"/\\\"}"
    printf '%s' "${s}"
}

generate_secret() {
    if command -v openssl >/dev/null 2>&1; then
        openssl rand -hex 32
    elif command -v python3 >/dev/null 2>&1; then
        python3 -c 'import secrets; print(secrets.token_hex(32))'
    elif [[ -r /dev/urandom ]] && command -v od >/dev/null 2>&1; then
        od -vAn -N32 -tx1 /dev/urandom | tr -d ' \n'
        printf '\n'
    else
        die "Unable to generate cryptographic secrets (need openssl, python3, or /dev/urandom + od)"
    fi
}

detect_platform() {
    local raw_os raw_arch os_name arch_name
    raw_os="$(uname -s)"
    raw_arch="$(uname -m)"

    case "${raw_os}" in
        Linux)  os_name="linux" ;;
        Darwin) os_name="darwin" ;;
        *)      die "Unsupported operating system: ${raw_os}" ;;
    esac

    case "${raw_arch}" in
        x86_64|amd64)
            arch_name="x86_64"
            ;;
        aarch64|arm64)
            if [[ "${os_name}" == "darwin" ]]; then
                arch_name="arm64"
            else
                arch_name="aarch64"
            fi
            ;;
        *)
            die "Unsupported CPU architecture: ${raw_arch}"
            ;;
    esac

    printf '%s %s' "${os_name}" "${arch_name}"
}

detect_linux_distro() {
    if [[ -r /etc/os-release ]]; then
        # shellcheck disable=SC1091
        . /etc/os-release
        printf '%s' "${ID:-linux}"
    else
        printf 'linux'
    fi
}

verify_sha256() {
    local file_path="$1"
    local expected_hash="$2"
    local actual_hash=""

    if command -v sha256sum >/dev/null 2>&1; then
        actual_hash="$(sha256sum "${file_path}" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual_hash="$(shasum -a 256 "${file_path}" | awk '{print $1}')"
    else
        die "Neither sha256sum nor shasum found; cannot verify SHA-256 checksum"
    fi

    if [[ "${actual_hash}" != "${expected_hash}" ]]; then
        die "SHA-256 mismatch for ${file_path}: expected ${expected_hash}, got ${actual_hash}"
    fi
    log "SHA-256 verified: ${actual_hash}"
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --tarball)
            [[ $# -ge 2 ]] || die "--tarball requires a path"
            TARBALL="$2"
            shift 2
            ;;
        --checksum)
            [[ $# -ge 2 ]] || die "--checksum requires a path"
            CHECKSUM_FILE="$2"
            shift 2
            ;;
        --skip-checksum)
            SKIP_CHECKSUM=1
            shift
            ;;
        --version)
            [[ $# -ge 2 ]] || die "--version requires a value"
            VERSION="$2"
            shift 2
            ;;
        --repo)
            [[ $# -ge 2 ]] || die "--repo requires owner/repo"
            REPO="$2"
            shift 2
            ;;
        --domain)
            [[ $# -ge 2 ]] || die "--domain requires a hostname"
            DOMAIN="$2"
            shift 2
            ;;
        --scheme)
            [[ $# -ge 2 ]] || die "--scheme requires http or https"
            SCHEME="$2"
            shift 2
            ;;
        --title)
            [[ $# -ge 2 ]] || die "--title requires a value"
            SITE_TITLE="$2"
            shift 2
            ;;
        --admin-user)
            [[ $# -ge 2 ]] || die "--admin-user requires a value"
            ADMIN_USER="$2"
            shift 2
            ;;
        --admin-pass)
            [[ $# -ge 2 ]] || die "--admin-pass requires a value"
            ADMIN_PASS="$2"
            shift 2
            ;;
        --email)
            [[ $# -ge 2 ]] || die "--email requires an address"
            ADMIN_EMAIL="$2"
            shift 2
            ;;
        --sqlite)
            DB_DRIVER="sqlite"
            shift
            ;;
        --sqlite-path)
            [[ $# -ge 2 ]] || die "--sqlite-path requires a path"
            DB_DRIVER="sqlite"
            SQLITE_PATH="$2"
            shift 2
            ;;
        --postgres-url)
            [[ $# -ge 2 ]] || die "--postgres-url requires a URL"
            DB_DRIVER="postgres"
            DB_URL="$2"
            shift 2
            ;;
        --db-host)
            [[ $# -ge 2 ]] || die "--db-host requires a value"
            DB_HOST="$2"
            shift 2
            ;;
        --db-port)
            [[ $# -ge 2 ]] || die "--db-port requires a value"
            DB_PORT="$2"
            shift 2
            ;;
        --db-name)
            [[ $# -ge 2 ]] || die "--db-name requires a value"
            DB_NAME="$2"
            shift 2
            ;;
        --db-user)
            [[ $# -ge 2 ]] || die "--db-user requires a value"
            DB_USER="$2"
            shift 2
            ;;
        --db-pass)
            [[ $# -ge 2 ]] || die "--db-pass requires a value"
            DB_PASS="$2"
            shift 2
            ;;
        --db-prefix)
            [[ $# -ge 2 ]] || die "--db-prefix requires a value"
            DB_PREFIX="$2"
            shift 2
            ;;
        --install-dir)
            [[ $# -ge 2 ]] || die "--install-dir requires a path"
            INSTALL_DIR="$2"
            shift 2
            ;;
        --bin-dir)
            [[ $# -ge 2 ]] || die "--bin-dir requires a path"
            BIN_DIR="$2"
            shift 2
            ;;
        --log-dir)
            [[ $# -ge 2 ]] || die "--log-dir requires a path"
            LOG_DIR="$2"
            shift 2
            ;;
        --listen)
            [[ $# -ge 2 ]] || die "--listen requires host:port"
            LISTEN_ADDR="$2"
            shift 2
            ;;
        --multisite)
            MULTISITE=1
            shift
            ;;
        --subdomains)
            SUBDOMAINS=1
            shift
            ;;
        --enable-caddy)
            ENABLE_CADDY=1
            shift
            ;;
        --install-mariadb)
            INSTALL_MARIADB=1
            shift
            ;;
        --skip-db-install)
            SKIP_DB_INSTALL=1
            shift
            ;;
        --skip-systemd)
            SKIP_SYSTEMD=1
            shift
            ;;
        --managed-updates)
            MANAGED_UPDATES=1
            shift
            ;;
        --force-config)
            FORCE_CONFIG=1
            shift
            ;;
        --non-interactive)
            NON_INTERACTIVE=1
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

case "${SCHEME}" in
    http|https) ;;
    *) die "--scheme must be 'http' or 'https'" ;;
esac

if [[ "${SUBDOMAINS}" -eq 1 && "${MULTISITE}" -eq 0 ]]; then
    die "--subdomains requires --multisite"
fi

if [[ "${INSTALL_MARIADB}" -eq 1 && "${DB_DRIVER}" != "mysql" ]]; then
    die "--install-mariadb cannot be combined with --sqlite or --postgres-url"
fi

if [[ "${DB_DRIVER}" == "sqlite" && -z "${SQLITE_PATH}" ]]; then
    SQLITE_PATH="${INSTALL_DIR}/wp-content/database/site.sqlite"
fi

read -r OS_NAME ARCH_NAME <<<"$(detect_platform)"
DISTRO="macos"
if [[ "${OS_NAME}" == "linux" ]]; then
    DISTRO="$(detect_linux_distro)"
fi

# Interactive prompts only when attached to a TTY and not --non-interactive/--dry-run.
if [[ "${NON_INTERACTIVE}" -eq 0 && "${DRY_RUN}" -eq 0 && -t 0 ]]; then
    if [[ -z "${DOMAIN}" ]]; then
        read -r -p "Site domain (e.g. example.com) [localhost]: " DOMAIN
        DOMAIN="${DOMAIN:-localhost}"
    fi
    if [[ -z "${ADMIN_EMAIL}" ]]; then
        local_default_email="admin@${DOMAIN}"
        read -r -p "Admin email [${local_default_email}]: " ADMIN_EMAIL
        ADMIN_EMAIL="${ADMIN_EMAIL:-${local_default_email}}"
    fi
    if [[ "${DB_DRIVER}" == "mysql" && -z "${DB_PASS}" && "${INSTALL_MARIADB}" -eq 0 ]]; then
        read -r -s -p "MySQL password for user '${DB_USER}' (database '${DB_NAME}'): " DB_PASS
        printf '\n'
    fi
else
    DOMAIN="${DOMAIN:-localhost}"
    ADMIN_EMAIL="${ADMIN_EMAIL:-admin@${DOMAIN}}"
fi

if [[ "${INSTALL_MARIADB}" -eq 1 && -z "${DB_PASS}" ]]; then
    DB_PASS="$(generate_secret | cut -c1-32)"
    log "Generated strong random MariaDB password for '${DB_USER}' (stored in ${INSTALL_DIR}/wprs.toml)"
fi

if [[ "${DOMAIN}" == "localhost" || "${DOMAIN}" == "127.0.0.1" ]]; then
    if [[ "${SCHEME}" == "https" && "${ENABLE_CADDY}" -eq 0 ]]; then
        SCHEME="http"
    fi
fi

SITE_URL="${SCHEME}://${DOMAIN}"
CONFIG_PATH="${INSTALL_DIR}/wprs.toml"

if [[ "${DRY_RUN}" -eq 0 && "${OS_NAME}" == "linux" && "$(id -u)" -ne 0 ]]; then
    die "Please run as root (e.g. with sudo) to install into ${BIN_DIR}, ${INSTALL_DIR}, and ${SYSTEMD_DIR}."
fi

log "Platform:    ${OS_NAME}-${ARCH_NAME} (${DISTRO})"
log "Site URL:    ${SITE_URL}"
log "Install dir: ${INSTALL_DIR}"
log "Binary path: ${BIN_DIR}/wprs"
if [[ "${DB_DRIVER}" == "sqlite" ]]; then
    log "Database:    sqlite (${SQLITE_PATH}, prefix: ${DB_PREFIX})"
elif [[ "${DB_DRIVER}" == "postgres" ]]; then
    log "Database:    postgres (url configured, prefix: ${DB_PREFIX})"
else
    log "Database:    ${DB_USER}@${DB_HOST}:${DB_PORT}/${DB_NAME} (prefix: ${DB_PREFIX})"
fi
log "Multisite:   $([[ "${MULTISITE}" -eq 1 ]] && echo "yes (subdomains=${SUBDOMAINS})" || echo "no")"
log "MariaDB:     $([[ "${INSTALL_MARIADB}" -eq 1 ]] && echo "auto-install & provision" || echo "none/external")"
log "Caddy HTTPS: $([[ "${ENABLE_CADDY}" -eq 1 ]] && echo "yes" || echo "no")"
if [[ "${DRY_RUN}" -eq 1 ]]; then
    log "Mode:        DRY RUN (no files or services will be modified)"
fi

WORK_DIR=""
cleanup() {
    if [[ -n "${WORK_DIR}" && -d "${WORK_DIR}" ]]; then
        rm -rf "${WORK_DIR}"
    fi
}
trap cleanup EXIT

resolve_and_fetch_tarball() {
    if [[ -n "${TARBALL}" ]]; then
        if [[ "${DRY_RUN}" -eq 1 ]]; then
            log "[dry-run] Would install from local tarball: ${TARBALL}"
            if [[ "${SKIP_CHECKSUM}" -eq 0 ]]; then
                log "[dry-run] Would verify SHA-256 if ${CHECKSUM_FILE:-${TARBALL}.sha256} exists"
            fi
            return
        fi
        [[ -f "${TARBALL}" ]] || die "Tarball not found: ${TARBALL}"
        local csum_path="${CHECKSUM_FILE:-${TARBALL}.sha256}"
        if [[ "${SKIP_CHECKSUM}" -eq 0 && -f "${csum_path}" ]]; then
            local expected
            expected="$(awk '{print $1; exit}' "${csum_path}")"
            verify_sha256 "${TARBALL}" "${expected}"
        elif [[ "${SKIP_CHECKSUM}" -eq 0 ]]; then
            warn "No checksum file found at ${csum_path}; proceeding without SHA-256 verification"
        fi
        return
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would query GitHub Releases (${REPO}, version=${VERSION}) for wprs-*-${OS_NAME}-${ARCH_NAME}.tar.gz"
        log "[dry-run] Would download tarball and verify SHA-256 against SHA256SUMS.txt"
        return
    fi

    command -v curl >/dev/null 2>&1 || die "curl is required to download releases (or pass --tarball <path>)"

    WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/wprs-install.XXXXXX")"
    local release_tag="${VERSION}"
    if [[ "${release_tag}" == "latest" ]]; then
        log "Fetching latest release metadata from https://api.github.com/repos/${REPO}/releases/latest ..."
        release_tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
            | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
        [[ -n "${release_tag}" ]] || die "Could not determine latest release tag from GitHub (${REPO})"
    fi

    local ver_no_v="${release_tag#v}"
    local asset_name="wprs-${ver_no_v}-${OS_NAME}-${ARCH_NAME}.tar.gz"
    local base_url="https://github.com/${REPO}/releases/download/${release_tag}"

    TARBALL="${WORK_DIR}/${asset_name}"
    local sums_path="${WORK_DIR}/SHA256SUMS.txt"

    log "Downloading ${base_url}/${asset_name} ..."
    curl -fL --retry 3 --retry-delay 2 -o "${TARBALL}" "${base_url}/${asset_name}"

    if curl -fsSL --retry 2 -o "${sums_path}" "${base_url}/SHA256SUMS.txt" 2>/dev/null; then
        local expected
        expected="$(awk -v f="${asset_name}" '$2 == f || $2 == ("*" f) {print $1; exit}' "${sums_path}")"
        [[ -n "${expected}" ]] || die "${asset_name} not found in SHA256SUMS.txt"
        verify_sha256 "${TARBALL}" "${expected}"
    elif curl -fsSL --retry 2 -o "${TARBALL}.sha256" "${base_url}/${asset_name}.sha256" 2>/dev/null; then
        local expected
        expected="$(awk '{print $1; exit}' "${TARBALL}.sha256")"
        verify_sha256 "${TARBALL}" "${expected}"
    else
        die "Release checksum file (SHA256SUMS.txt or ${asset_name}.sha256) not found; refusing unverified download"
    fi
}

create_system_user() {
    if [[ "${OS_NAME}" != "linux" ]]; then
        SERVICE_USER="$(id -un)"
        SERVICE_GROUP="$(id -gn)"
        log "macOS detected: using current user ${SERVICE_USER}:${SERVICE_GROUP}"
        return
    fi

    if id -u "${SERVICE_USER}" >/dev/null 2>&1; then
        log "System user '${SERVICE_USER}' already exists"
        return
    fi

    log "Creating system user '${SERVICE_USER}'..."
    if command -v useradd >/dev/null 2>&1; then
        if ! getent group "${SERVICE_GROUP}" >/dev/null 2>&1; then
            run_cmd groupadd --system "${SERVICE_GROUP}"
        fi
        run_cmd useradd --system --gid "${SERVICE_GROUP}" \
            --home-dir "${INSTALL_DIR}" --no-create-home \
            --shell /usr/sbin/nologin "${SERVICE_USER}"
    elif command -v adduser >/dev/null 2>&1; then
        # Alpine / BusyBox
        if ! getent group "${SERVICE_GROUP}" >/dev/null 2>&1; then
            run_cmd addgroup -S "${SERVICE_GROUP}"
        fi
        run_cmd adduser -S -D -H -h "${INSTALL_DIR}" -s /sbin/nologin -G "${SERVICE_GROUP}" "${SERVICE_USER}"
    else
        die "Neither useradd nor adduser found; cannot create system user '${SERVICE_USER}'"
    fi
}

install_bundle_files() {
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would extract release bundle and install:"
        log "[dry-run]   ${BIN_DIR}/wprs (mode 0755)"
        log "[dry-run]   ${INSTALL_DIR}/ (wp-admin, wp-includes, wp-content/themes, wp-content/plugins)"
        log "[dry-run] Would create writable dirs owned by ${SERVICE_USER}:${SERVICE_GROUP}:"
        log "[dry-run]   ${INSTALL_DIR}/wp-content/uploads"
        log "[dry-run]   ${INSTALL_DIR}/wp-content/languages"
        log "[dry-run]   ${INSTALL_DIR}/wp-content/cache"
        log "[dry-run]   ${LOG_DIR}"
        return
    fi

    [[ -n "${WORK_DIR}" ]] || WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/wprs-install.XXXXXX")"
    local extract_dir="${WORK_DIR}/extracted"
    mkdir -p "${extract_dir}"
    tar -xzf "${TARBALL}" -C "${extract_dir}"

    BUNDLE_ROOT="$(find "${extract_dir}" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
    [[ -n "${BUNDLE_ROOT}" && -x "${BUNDLE_ROOT}/bin/wprs" ]] || die "Invalid release bundle: missing bin/wprs"

    if [[ "${MANAGED_UPDATES}" -eq 1 ]]; then
        log "Installing binary to ${BIN_DIR}/wprs (managed-updates mode) ..."
        mkdir -p "${BIN_DIR}"
        install -m 0755 "${BUNDLE_ROOT}/bin/wprs" "${BIN_DIR}/wprs.new"
        mv -f "${BIN_DIR}/wprs.new" "${BIN_DIR}/wprs"
        WPRS_EXEC_BIN="${BIN_DIR}/wprs"
    else
        log "Installing binary to ${INSTALL_DIR}/bin/wprs (1-click WP-Admin updates enabled) ..."
        mkdir -p "${INSTALL_DIR}/bin" "${BIN_DIR}"
        install -m 0755 "${BUNDLE_ROOT}/bin/wprs" "${INSTALL_DIR}/bin/wprs.new"
        mv -f "${INSTALL_DIR}/bin/wprs.new" "${INSTALL_DIR}/bin/wprs"
        ln -sfn "${INSTALL_DIR}/bin/wprs" "${BIN_DIR}/wprs"
        WPRS_EXEC_BIN="${INSTALL_DIR}/bin/wprs"
    fi

    log "Installing static assets to ${INSTALL_DIR}/ ..."
    mkdir -p "${INSTALL_DIR}/wp-content/uploads" \
             "${INSTALL_DIR}/wp-content/database" \
             "${INSTALL_DIR}/wp-content/languages" \
             "${INSTALL_DIR}/wp-content/cache" \
             "${INSTALL_DIR}/wp-content/upgrade" \
             "${INSTALL_DIR}/wp-content/plugins" \
             "${INSTALL_DIR}/wp-content/themes" \
             "${LOG_DIR}"

    for subdir in wp-admin wp-includes; do
        if [[ -d "${BUNDLE_ROOT}/assets/${subdir}" ]]; then
            rm -rf "${INSTALL_DIR:?}/${subdir}.new"
            cp -R "${BUNDLE_ROOT}/assets/${subdir}" "${INSTALL_DIR}/${subdir}.new"
            rm -rf "${INSTALL_DIR:?}/${subdir}"
            mv "${INSTALL_DIR}/${subdir}.new" "${INSTALL_DIR}/${subdir}"
        fi
    done

    for sub in themes plugins; do
        if [[ -d "${BUNDLE_ROOT}/assets/wp-content/${sub}" ]]; then
            mkdir -p "${INSTALL_DIR}/wp-content/${sub}"
            cp -R "${BUNDLE_ROOT}/assets/wp-content/${sub}/." "${INSTALL_DIR}/wp-content/${sub}/"
        fi
    done

    chown -R "${SERVICE_USER}:${SERVICE_GROUP}" \
        "${INSTALL_DIR}/wp-content/uploads" \
        "${INSTALL_DIR}/wp-content/database" \
        "${INSTALL_DIR}/wp-content/languages" \
        "${INSTALL_DIR}/wp-content/cache" \
        "${INSTALL_DIR}/wp-content/upgrade" \
        "${INSTALL_DIR}/wp-content/plugins" \
        "${INSTALL_DIR}/wp-content/themes" \
        "${LOG_DIR}"
    if [[ "${MANAGED_UPDATES}" -eq 0 ]]; then
        chown "${SERVICE_USER}:${SERVICE_GROUP}" "${INSTALL_DIR}"
        chown -R "${SERVICE_USER}:${SERVICE_GROUP}" \
            "${INSTALL_DIR}/bin" \
            "${INSTALL_DIR}/wp-admin" \
            "${INSTALL_DIR}/wp-includes"
    fi
    chmod 0750 "${INSTALL_DIR}/wp-content/database" "${LOG_DIR}"
}

write_production_config() {
    if [[ -f "${CONFIG_PATH}" && "${FORCE_CONFIG}" -eq 0 ]]; then
        log "Keeping existing ${CONFIG_PATH} (pass --force-config to regenerate)"
        return
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would generate ${CONFIG_PATH} (mode 0600, owner ${SERVICE_USER}:${SERVICE_GROUP}):"
        log "[dry-run]   - 8 x 64-hex CSPRNG keys & salts (openssl rand -hex 32)"
        if [[ "${DB_DRIVER}" == "sqlite" ]]; then
            log "[dry-run]   - [database] driver=sqlite path=${SQLITE_PATH} (prefix=${DB_PREFIX})"
        elif [[ "${DB_DRIVER}" == "postgres" ]]; then
            log "[dry-run]   - [database] driver=postgres url=<redacted> (prefix=${DB_PREFIX})"
        else
            log "[dry-run]   - [database] ${DB_USER}@${DB_HOST}:${DB_PORT}/${DB_NAME} (prefix=${DB_PREFIX})"
        fi
        log "[dry-run]   - [wordpress] WP_HOME=${SITE_URL}, WP_SITEURL=${SITE_URL}, FORCE_SSL_ADMIN=$([[ "${SCHEME}" == "https" ]] && echo true || echo false)"
        if [[ "${MULTISITE}" -eq 1 ]]; then
            log "[dry-run]   - [wordpress] MULTISITE=true, SUBDOMAIN_INSTALL=$([[ "${SUBDOMAINS}" -eq 1 ]] && echo true || echo false), DOMAIN_CURRENT_SITE=${DOMAIN}"
        fi
        log "[dry-run]   - [cache] shared=true, page_cache=true"
        log "[dry-run]   - [server] compression=true"
        log "[dry-run]   - [mail] transport=log (${LOG_DIR}/mail.log)"
        return
    fi

    if [[ -f "${CONFIG_PATH}" ]]; then
        local backup="${CONFIG_PATH}.bak.$(date +%Y%m%d%H%M%S)"
        cp -p "${CONFIG_PATH}" "${backup}"
        log "Backed up previous config to ${backup}"
    fi

    local auth_key secure_auth_key logged_in_key nonce_key
    local auth_salt secure_auth_salt logged_in_salt nonce_salt
    auth_key="$(generate_secret)"
    secure_auth_key="$(generate_secret)"
    logged_in_key="$(generate_secret)"
    nonce_key="$(generate_secret)"
    auth_salt="$(generate_secret)"
    secure_auth_salt="$(generate_secret)"
    logged_in_salt="$(generate_secret)"
    nonce_salt="$(generate_secret)"

    local force_ssl="false"
    [[ "${SCHEME}" == "https" ]] && force_ssl="true"

    local multisite_block=""
    if [[ "${MULTISITE}" -eq 1 ]]; then
        local sub_bool="false"
        [[ "${SUBDOMAINS}" -eq 1 ]] && sub_bool="true"
        multisite_block=$(cat <<EOF
MULTISITE = true
SUBDOMAIN_INSTALL = ${sub_bool}
DOMAIN_CURRENT_SITE = "$(toml_escape "${DOMAIN}")"
PATH_CURRENT_SITE = "/"
SITE_ID_CURRENT_SITE = 1
BLOG_ID_CURRENT_SITE = 1
EOF
)
    fi

    local db_block=""
    if [[ "${DB_DRIVER}" == "sqlite" ]]; then
        db_block=$(cat <<EOF
driver = "sqlite"
path = "$(toml_escape "${SQLITE_PATH}")"
prefix = "$(toml_escape "${DB_PREFIX}")"
pool_max = 8
timeout_seconds = 10
EOF
)
    elif [[ "${DB_DRIVER}" == "postgres" ]]; then
        db_block=$(cat <<EOF
driver = "postgres"
url = "$(toml_escape "${DB_URL}")"
prefix = "$(toml_escape "${DB_PREFIX}")"
pool_max = 16
timeout_seconds = 10
EOF
)
    else
        db_block=$(cat <<EOF
host = "$(toml_escape "${DB_HOST}")"
port = ${DB_PORT}
name = "$(toml_escape "${DB_NAME}")"
user = "$(toml_escape "${DB_USER}")"
password = "$(toml_escape "${DB_PASS}")"
charset = "utf8mb4"
collate = ""
prefix = "$(toml_escape "${DB_PREFIX}")"
pool_max = 16
timeout_seconds = 10
EOF
)
    fi

    umask 077
    cat > "${CONFIG_PATH}" <<EOF
# WPRS (wprs) production configuration — generated by deploy/install.sh.
# Keep mode 0600; this file contains database credentials and authentication salts.

[database]
${db_block}

[wordpress]
AUTH_KEY = "${auth_key}"
SECURE_AUTH_KEY = "${secure_auth_key}"
LOGGED_IN_KEY = "${logged_in_key}"
NONCE_KEY = "${nonce_key}"
AUTH_SALT = "${auth_salt}"
SECURE_AUTH_SALT = "${secure_auth_salt}"
LOGGED_IN_SALT = "${logged_in_salt}"
NONCE_SALT = "${nonce_salt}"
WP_HOME = "$(toml_escape "${SITE_URL}")"
WP_SITEURL = "$(toml_escape "${SITE_URL}")"
FORCE_SSL_ADMIN = ${force_ssl}
DISALLOW_FILE_EDIT = true
DISALLOW_FILE_MODS = true
WP_DEBUG = false
WP_DEBUG_LOG = false
WP_DEBUG_DISPLAY = false
SCRIPT_DEBUG = false
WP_POST_REVISIONS = 10
EMPTY_TRASH_DAYS = 30
${multisite_block}

[cache]
shared = true
max_entries = 10000
ttl_secs = 60
page_cache = true
page_cache_max_entries = 1000
page_cache_ttl_secs = 60

[server]
max_body_bytes = 16777216
request_timeout_secs = 120
compression = true
bundle_admin_scripts = true

[themes]
installed = ["twentytwentyone"]

[mail]
transport = "log"
log_path = "$(toml_escape "${LOG_DIR}/mail.log")"
EOF

    chown "${SERVICE_USER}:${SERVICE_GROUP}" "${CONFIG_PATH}"
    chmod 0600 "${CONFIG_PATH}"
    log "Wrote hardened configuration to ${CONFIG_PATH} (mode 0600)"
}

run_wprs_install() {
    if [[ "${SKIP_DB_INSTALL}" -eq 1 ]]; then
        log "Skipping database initialization (--skip-db-install)"
        return
    fi

    local cmd=(
        "${BIN_DIR}/wprs" install
        --config "${CONFIG_PATH}"
        --url "${SITE_URL}"
        --title "${SITE_TITLE}"
        --admin-user "${ADMIN_USER}"
        --admin-email "${ADMIN_EMAIL}"
    )
    if [[ "${MULTISITE}" -eq 1 ]]; then
        cmd+=(--multisite)
        if [[ "${SUBDOMAINS}" -eq 1 ]]; then
            cmd+=(--subdomains)
        fi
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        if [[ -n "${ADMIN_PASS}" ]]; then
            log "[dry-run] Would run: ${cmd[*]} --admin-password-stdin <<< '<redacted>'"
        else
            log "[dry-run] Would run: ${cmd[*]}"
        fi
        return
    fi

    log "Initializing WPRS database via wprs install..."
    if [[ -n "${ADMIN_PASS}" ]]; then
        cmd+=(--admin-password-stdin)
        printf '%s\n' "${ADMIN_PASS}" | "${cmd[@]}"
    else
        "${cmd[@]}"
    fi
}

install_systemd_service() {
    if [[ "${SKIP_SYSTEMD}" -eq 1 ]]; then
        log "Skipping systemd setup (--skip-systemd)"
        return
    fi

    if [[ "${OS_NAME}" != "linux" ]] || ! command -v systemctl >/dev/null 2>&1; then
        log "systemd not available on this host; skipping service installation"
        return
    fi

    local unit_path="${SYSTEMD_DIR}/wprs.service"

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would install hardened systemd unit to ${unit_path}"
        log "[dry-run] Would run: systemctl daemon-reload && systemctl enable --now wprs"
        log "[dry-run] Would verify health at http://${LISTEN_ADDR}/__wprs/health"
        return
    fi

    local exec_bin="${WPRS_EXEC_BIN:-${BIN_DIR}/wprs}"
    local rw_paths="${INSTALL_DIR}/wp-content/uploads ${INSTALL_DIR}/wp-content/database ${INSTALL_DIR}/wp-content/languages ${INSTALL_DIR}/wp-content/cache ${INSTALL_DIR}/wp-content/upgrade ${INSTALL_DIR}/wp-content/plugins ${INSTALL_DIR}/wp-content/themes ${LOG_DIR} /run/wprs"
    if [[ "${MANAGED_UPDATES}" -eq 0 ]]; then
        rw_paths="${INSTALL_DIR} ${LOG_DIR} /run/wprs"
    fi

    log "Installing systemd unit to ${unit_path}..."
    cat > "${unit_path}" <<EOF
[Unit]
Description=WPRS (wprs) HTTP Server
Documentation=https://github.com/${REPO}
After=network-online.target mysql.service mariadb.service
Wants=network-online.target

[Service]
Type=simple
User=${SERVICE_USER}
Group=${SERVICE_GROUP}
WorkingDirectory=${INSTALL_DIR}
RuntimeDirectory=wprs
RuntimeDirectoryMode=0750
Environment=RUST_LOG=wprs=info

ExecStart=${exec_bin} serve \\
    --config ${CONFIG_PATH} \\
    --listen ${LISTEN_ADDR} \\
    --root ${INSTALL_DIR} \\
    --pid-file /run/wprs/wprs.pid

ExecReload=${exec_bin} restart \\
    --pid-file /run/wprs/wprs.pid \\
    --config ${CONFIG_PATH} \\
    --root ${INSTALL_DIR} \\
    --listen ${LISTEN_ADDR}

KillSignal=SIGTERM
TimeoutStopSec=30
Restart=on-failure
RestartSec=3

NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
LockPersonality=yes
CapabilityBoundingSet=
AmbientCapabilities=
UMask=0027

ReadWritePaths=${rw_paths}

LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
EOF

    chmod 0644 "${unit_path}"
    systemctl daemon-reload
    systemctl enable --now wprs

    if command -v curl >/dev/null 2>&1; then
        local ok=0
        for _ in $(seq 1 20); do
            if curl -fsS "http://${LISTEN_ADDR}/__wprs/health" >/dev/null 2>&1; then
                ok=1
                break
            fi
            sleep 0.5
        done
        if [[ "${ok}" -eq 1 ]]; then
            log "Health check passed: http://${LISTEN_ADDR}/__wprs/health"
        else
            warn "wprs started but health check did not respond yet; inspect with: journalctl -u wprs -n 50"
        fi
    fi
}

configure_caddy() {
    if [[ "${ENABLE_CADDY}" -eq 0 ]]; then
        return
    fi

    local caddyfile="/etc/caddy/Caddyfile"
    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would configure Caddy HTTPS reverse proxy for ${DOMAIN} -> ${LISTEN_ADDR} in ${caddyfile}"
        log "[dry-run] Would validate with 'caddy validate' and enable/reload caddy service"
        return
    fi

    if ! command -v caddy >/dev/null 2>&1; then
        warn "Caddy is not installed yet. Install Caddy first (https://caddyserver.com/docs/install), then re-run with --enable-caddy or copy deploy/Caddyfile."
        return
    fi

    mkdir -p /etc/caddy
    if [[ -f "${caddyfile}" ]]; then
        cp -p "${caddyfile}" "${caddyfile}.bak.$(date +%Y%m%d%H%M%S)"
    fi

    cat > "${caddyfile}" <<EOF
# Managed by wprs deploy/install.sh
${DOMAIN} {
	encode zstd gzip

	@internal_health path /__wprs/health
	respond @internal_health 404

	@static path /wp-includes/* /wp-admin/css/* /wp-admin/js/* /wp-admin/images/* /wp-content/themes/* /wp-content/plugins/*
	header @static Cache-Control "public, max-age=31536000, immutable"

	header {
		X-Content-Type-Options "nosniff"
		Referrer-Policy "strict-origin-when-cross-origin"
		-Server
	}

	reverse_proxy ${LISTEN_ADDR} {
		header_up Host {http.request.host}
		header_up X-Real-IP {http.request.remote.host}
		header_up X-Forwarded-For {http.request.remote.host}
		header_up X-Forwarded-Proto {http.request.scheme}

		health_uri /__wprs/health
		health_interval 15s
		health_timeout 3s
	}
}
EOF

    caddy validate --config "${caddyfile}" --adapter caddyfile
    if command -v systemctl >/dev/null 2>&1; then
        systemctl enable --now caddy
        systemctl reload caddy || systemctl restart caddy
    fi
    log "Caddy configured for automatic HTTPS on ${DOMAIN}"
}

install_and_provision_mariadb() {
    if [[ "${INSTALL_MARIADB}" -eq 0 ]]; then
        return
    fi

    if [[ ! "${DB_NAME}" =~ ^[A-Za-z0-9_]+$ ]]; then
        die "--install-mariadb requires --db-name to contain only letters, digits, and underscores (got: ${DB_NAME})"
    fi
    if [[ ! "${DB_USER}" =~ ^[A-Za-z0-9_]+$ ]]; then
        die "--install-mariadb requires --db-user to contain only letters, digits, and underscores (got: ${DB_USER})"
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
        log "[dry-run] Would install mariadb-server via system package manager (${DISTRO}) and enable mariadb service"
        log "[dry-run] Would provision database '${DB_NAME}' (utf8mb4_unicode_520_ci) and user '${DB_USER}'@'127.0.0.1' / 'localhost'"
        return
    fi

    if [[ "${OS_NAME}" != "linux" ]]; then
        die "--install-mariadb is supported on Linux servers; on macOS run: brew install mariadb && brew services start mariadb"
    fi

    if ! command -v mariadbd >/dev/null 2>&1 && ! command -v mysqld >/dev/null 2>&1; then
        log "Installing MariaDB server (${DISTRO})..."
        if command -v apt-get >/dev/null 2>&1; then
            DEBIAN_FRONTEND=noninteractive apt-get update -qq
            DEBIAN_FRONTEND=noninteractive apt-get install -y -qq mariadb-server mariadb-client
        elif command -v dnf >/dev/null 2>&1; then
            dnf install -y -q mariadb-server mariadb
        elif command -v apk >/dev/null 2>&1; then
            apk add --no-cache mariadb mariadb-client
            /etc/init.d/mariadb setup || true
        else
            die "Unsupported package manager for --install-mariadb; install MariaDB/MySQL manually first."
        fi
    fi

    if command -v systemctl >/dev/null 2>&1; then
        systemctl enable --now mariadb || systemctl enable --now mysql
    elif command -v rc-service >/dev/null 2>&1; then
        rc-service mariadb start || true
    fi

    local sql_cli=""
    if command -v mariadb >/dev/null 2>&1; then
        sql_cli="mariadb"
    elif command -v mysql >/dev/null 2>&1; then
        sql_cli="mysql"
    else
        die "MariaDB client not found after installation"
    fi

    local escaped_pass="${DB_PASS//\\/\\\\}"
    escaped_pass="${escaped_pass//\'/\'\'}"
    log "Provisioning MariaDB database '${DB_NAME}' and user '${DB_USER}'..."
    "${sql_cli}" <<SQL
CREATE DATABASE IF NOT EXISTS \`${DB_NAME}\` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_520_ci;
CREATE USER IF NOT EXISTS '${DB_USER}'@'127.0.0.1' IDENTIFIED BY '${escaped_pass}';
ALTER USER '${DB_USER}'@'127.0.0.1' IDENTIFIED BY '${escaped_pass}';
GRANT ALL PRIVILEGES ON \`${DB_NAME}\`.* TO '${DB_USER}'@'127.0.0.1';
CREATE USER IF NOT EXISTS '${DB_USER}'@'localhost' IDENTIFIED BY '${escaped_pass}';
ALTER USER '${DB_USER}'@'localhost' IDENTIFIED BY '${escaped_pass}';
GRANT ALL PRIVILEGES ON \`${DB_NAME}\`.* TO '${DB_USER}'@'localhost';
FLUSH PRIVILEGES;
SQL
    log "MariaDB database '${DB_NAME}' ready."
}

resolve_and_fetch_tarball
install_and_provision_mariadb
create_system_user
install_bundle_files
write_production_config
run_wprs_install
install_systemd_service
configure_caddy

log ""
log "WPRS (wprs) installation complete!"
log "  Site URL:   ${SITE_URL}"
log "  Admin URL:  ${SITE_URL}/wp-admin/"
log "  Config:     ${CONFIG_PATH}"
log "  Health:     http://${LISTEN_ADDR}/__wprs/health"
if [[ "${OS_NAME}" == "darwin" || "${SKIP_SYSTEMD}" -eq 1 ]]; then
    log "  Start now:  ${BIN_DIR}/wprs serve --config ${CONFIG_PATH} --root ${INSTALL_DIR} --listen ${LISTEN_ADDR}"
else
    log "  Service:    systemctl status wprs"
    log "  Logs:       journalctl -u wprs -f"
fi
log "  Doctor:     ${BIN_DIR}/wprs doctor --config ${CONFIG_PATH} --root ${INSTALL_DIR}"
