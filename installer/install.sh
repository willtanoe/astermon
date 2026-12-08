#!/bin/sh
# Astermon installer — Self-hosted AI ops hub and fleet console
#
# POSIX sh script designed for:
#   curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh | sudo sh
#
# It installs a prebuilt, checksum-verified `astermon-hub` binary, creates the service
# account and directories, installs the systemd unit and starts the service.
# Re-running it upgrades in place and preserves /etc/astermon-hub and /var/lib/astermon-hub.
# It never touches firewalls, DNS or reverse-proxy configuration.
#
# Run with --help for all options and environment variables, or --dry-run to
# see exactly what would change without modifying the system.
#
# Source: https://github.com/willtanoe/astermon  License: MIT

set -eu

REPO_SLUG="willtanoe/astermon"
GITHUB_LATEST_URL="https://github.com/${REPO_SLUG}/releases/latest"
API_LATEST_URL="https://api.github.com/repos/${REPO_SLUG}/releases/latest"
DEFAULT_RELEASE_BASE="https://github.com/${REPO_SLUG}/releases/download"
# Overwritten with the exact tag when this file is attached to a GitHub release,
# so the install.sh asset of a release always installs that same release.
ASTERMON_DEFAULT_VERSION="latest"

DEFAULT_BIND="127.0.0.1:8720"
DEFAULT_DATA_DIR="${ASTERMON_DEFAULT_DATA_DIR:-/var/lib/astermon-hub}"
BIN_PATH="${ASTERMON_BIN_PATH:-/usr/local/bin/astermon-hub}"
LIB_DIR="${ASTERMON_LIB_DIR:-/usr/local/lib/astermon-hub}"
CONFIG_DIR="${ASTERMON_CONFIG_DIR:-/etc/astermon-hub}"
CONFIG_FILE="${ASTERMON_CONFIG_FILE:-$CONFIG_DIR/astermon-hub.toml}"
UNIT_DIR="${ASTERMON_UNIT_DIR:-/etc/systemd/system}"
MAIN_DROPIN_DIR="${ASTERMON_MAIN_DROPIN_DIR:-$UNIT_DIR/astermon-hub.service.d}"
SYSTEMD_RUN_DIR="${ASTERMON_SYSTEMD_RUN_DIR:-/run/systemd/system}"

# ---------------------------------------------------------------------------
# Environment defaults (documented in --help and docs/INSTALL.md)
# ---------------------------------------------------------------------------
ASTERMON_VERSION=${ASTERMON_VERSION:-$ASTERMON_DEFAULT_VERSION}
ASTERMON_BIND=${ASTERMON_BIND:-$DEFAULT_BIND}
ASTERMON_PUBLIC_URL=${ASTERMON_PUBLIC_URL:-}
ASTERMON_DATA_DIR=${ASTERMON_DATA_DIR:-$DEFAULT_DATA_DIR}
ASTERMON_TRUSTED_PROXIES=${ASTERMON_TRUSTED_PROXIES:-}
ASTERMON_NO_START=${ASTERMON_NO_START:-0}
WITH_LOCAL_NODE=${ASTERMON_WITH_LOCAL_NODE:-1}
ASTERMON_DRY_RUN=${ASTERMON_DRY_RUN:-0}
ASTERMON_REQUIRE_SIGNATURE=${ASTERMON_REQUIRE_SIGNATURE:-}
ASTERMON_VERIFY_ATTESTATION=${ASTERMON_VERIFY_ATTESTATION:-}
ASTERMON_MINISIGN_PUBKEY=${ASTERMON_MINISIGN_PUBKEY:-}
ASTERMON_COSIGN_PUBKEY=${ASTERMON_COSIGN_PUBKEY:-}
ASTERMON_RELEASE_BASE_URL=${ASTERMON_RELEASE_BASE_URL:-$DEFAULT_RELEASE_BASE}
ASTERMON_SUDO=${ASTERMON_SUDO:-}

ASTERMON_TMP=""
ASTERMON_LOCAL_TOK_FILE=""
SUDO=""
NOLOGIN=""
PARSED_BOOL=""

# System administration binaries live in sbin directories that are not on the
# PATH of unprivileged or non-login shells; the installer must find useradd,
# install, systemctl, ... regardless of how it was invoked.
PATH="${ASTERMON_TEST_BIN:+${ASTERMON_TEST_BIN}:}/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:${PATH:-}"
export PATH

umask 0022

# ---------------------------------------------------------------------------
# Output helpers
# ---------------------------------------------------------------------------
log() { printf '[astermon] %s\n' "$*"; }
warn() { printf '[astermon] WARNING: %s\n' "$*" >&2; }
die() {
    printf '[astermon] ERROR: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'ASTERMON_USAGE'
Astermon installer

Usage:
  install.sh [options]
  curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh | sudo sh
  curl -fsSL .../install.sh | sh -s -- --version 0.1.0 --public-url https://astermon.example.com

Options:
  --version X.Y.Z        Install a specific release instead of the latest one.
  --bind ADDR            Listen address (default 127.0.0.1:8720).
  --public-url URL       Canonical HTTPS URL, e.g. https://astermon.example.com.
  --data-dir DIR         Data/database directory (default /var/lib/astermon-hub).
  --trusted-proxies LIST Comma-separated proxy CIDRs, e.g. 127.0.0.1/32,::1/128.
  --no-start             Install files only; do not enable or start services.
  --with-local-node      Provision & enroll the local host as "This server" (default).
  --without-local-node   Skip provisioning the local astermon-node service.
  --dry-run              Detect, download and verify, but change nothing.
  --verify-attestation   Also verify the binary's GitHub build-provenance
                         attestation with `gh attestation verify` (fail closed;
                         needs gh 2.49+ and GitHub auth: `gh auth login` or
                         GH_TOKEN, even for public releases).
  -h, --help             Show this help and exit.

Environment variables (flags take precedence):
  ASTERMON_VERSION            Release tag or version, e.g. v0.1.0 (default: latest).
  ASTERMON_BIND               Listen address.
  ASTERMON_PUBLIC_URL         Canonical public URL (must be http:// or https://).
  ASTERMON_DATA_DIR           Data directory (absolute path).
  ASTERMON_TRUSTED_PROXIES    Comma-separated CIDRs of trusted reverse proxies.
  ASTERMON_NO_START           1 to skip enabling/starting services.
  ASTERMON_DRY_RUN            1 to run in dry-run mode.
  ASTERMON_RELEASE_BASE_URL   Base URL containing v<version>/ directories, used for
                          mirrors/air-gap installs. Default:
                          https://github.com/willtanoe/astermon/releases/download
                          (with a custom base, pass an explicit ASTERMON_VERSION).
  ASTERMON_VERIFY_ATTESTATION 1 to verify GitHub build-provenance attestations
                          (Sigstore keyless) with `gh attestation verify`.
  ASTERMON_REQUIRE_SIGNATURE  minisign|cosign — fail unless a signature verifies.
  ASTERMON_MINISIGN_PUBKEY    Path to a local minisign public key file.
  ASTERMON_COSIGN_PUBKEY      Path to a local cosign public key file.
  ASTERMON_SUDO               Command used to elevate privileges (default: sudo).

The installer requires: systemd, an x86_64 or aarch64 CPU, glibc, and curl or
wget. It runs only the documented steps, always verifies the SHA-256 checksum of
the downloaded binary and refuses to continue on a mismatch. With
--verify-attestation it additionally verifies the GitHub/Sigstore
build-provenance attestation (requires the `gh` CLI 2.49+). It never configures
the firewall, DNS, TLS certificates or a reverse proxy — see docs/INSTALL.md.

Documentation: https://github.com/willtanoe/astermon/blob/main/docs/INSTALL.md
ASTERMON_USAGE
}

astermon_cleanup() {
    _rc=$?
    if [ -n "${ASTERMON_LOCAL_TOK_FILE:-}" ] && [ -e "$ASTERMON_LOCAL_TOK_FILE" ]; then
        rm -f -- "$ASTERMON_LOCAL_TOK_FILE"
    fi
    if [ -n "$ASTERMON_TMP" ] && [ -d "$ASTERMON_TMP" ]; then
        case "$ASTERMON_TMP" in
            "${TMPDIR:-/tmp}"/astermon-install.*) rm -rf -- "$ASTERMON_TMP" ;;
            *) warn "refusing to remove unexpected temporary path: $ASTERMON_TMP" ;;
        esac
    fi
    if [ "$_rc" -ne 0 ]; then
        printf '\n[astermon] Installation failed (exit %s).\n' "$_rc" >&2
        printf '[astermon] Existing configuration and user data were not deleted.\n' >&2
        printf '[astermon] Check the error above, then re-run the installer. Help: docs/INSTALL.md\n' >&2
    fi
    exit "$_rc"
}

trap 'astermon_cleanup' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# ---------------------------------------------------------------------------
# Argument parsing
# ---------------------------------------------------------------------------
while [ "$#" -gt 0 ]; do
    case "$1" in
        -h | --help)
            usage
            exit 0
            ;;
        --version)
            shift
            [ "$#" -gt 0 ] || die "--version requires a value"
            ASTERMON_VERSION=$1
            ;;
        --version=*) ASTERMON_VERSION=${1#*=} ;;
        --bind)
            shift
            [ "$#" -gt 0 ] || die "--bind requires a value"
            ASTERMON_BIND=$1
            ;;
        --bind=*) ASTERMON_BIND=${1#*=} ;;
        --public-url)
            shift
            [ "$#" -gt 0 ] || die "--public-url requires a value"
            ASTERMON_PUBLIC_URL=$1
            ;;
        --public-url=*) ASTERMON_PUBLIC_URL=${1#*=} ;;
        --data-dir)
            shift
            [ "$#" -gt 0 ] || die "--data-dir requires a value"
            ASTERMON_DATA_DIR=$1
            ;;
        --data-dir=*) ASTERMON_DATA_DIR=${1#*=} ;;
        --trusted-proxies)
            shift
            [ "$#" -gt 0 ] || die "--trusted-proxies requires a value"
            ASTERMON_TRUSTED_PROXIES=$1
            ;;
        --trusted-proxies=*) ASTERMON_TRUSTED_PROXIES=${1#*=} ;;
        --no-start) ASTERMON_NO_START=1 ;;
        --dry-run) ASTERMON_DRY_RUN=1 ;;
        --verify-attestation) ASTERMON_VERIFY_ATTESTATION=1 ;;
        --with-local-node) WITH_LOCAL_NODE=1 ;;
        --without-local-node) WITH_LOCAL_NODE=0 ;;
        *) die "unknown option: $1 (run with --help for usage)" ;;
    esac
    shift
done

# ---------------------------------------------------------------------------
# Small utilities
# ---------------------------------------------------------------------------
parse_bool() {
    # $1 label, $2 raw value, $3 default for empty value; sets PARSED_BOOL.
    case "$2" in
        1 | true | TRUE | True | yes | YES | Yes | on | ON) PARSED_BOOL=1 ;;
        0 | false | FALSE | False | no | NO | No | off | OFF) PARSED_BOOL=0 ;;
        "")
            case "$3" in
                auto) die "internal error: auto default passed to parse_bool for $1" ;;
                *) PARSED_BOOL=$3 ;;
            esac
            ;;
        *) die "invalid $1=$2 (expected 1/true/yes/on or 0/false/no/off)" ;;
    esac
}

sed_escape() {
    printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/[|&]/\\&/g'
}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -- "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 -- "$1" | awk '{print $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$1" | awk '{print $NF}'
    else
        die "no SHA-256 tool found (need sha256sum, shasum or openssl)"
    fi
}

# ---------------------------------------------------------------------------
# Detection
# ---------------------------------------------------------------------------
detect_arch() {
    _machine=$(uname -m 2>/dev/null || true)
    case "$_machine" in
        x86_64 | amd64) printf 'x86_64\n' ;;
        aarch64 | arm64) printf 'aarch64\n' ;;
        *)
            die "unsupported CPU architecture '${_machine:-unknown}' (supported: x86_64, aarch64)"
            ;;
    esac
}

detect_os() {
    _pretty="Linux (unknown distribution)"
    _id="unknown"
    _family="unknown"
    if [ -r /etc/os-release ]; then
        # shellcheck disable=SC1091
        . /etc/os-release
        if [ -n "${PRETTY_NAME:-}" ]; then _pretty=$PRETTY_NAME; fi
        _id=${ID:-unknown}
        case "${ID:-} ${ID_LIKE:-}" in
            *debian* | *ubuntu*) _family=debian ;;
            *) _family=other ;;
        esac
    fi
    printf '%s|%s|%s\n' "$_pretty" "$_family" "$_id"
}

require_systemd() {
    if [ ! -d "$SYSTEMD_RUN_DIR" ] || ! command -v systemctl >/dev/null 2>&1; then
        die "systemd is required but was not detected (no $SYSTEMD_RUN_DIR or systemctl).
Astermon uses a systemd unit for its server process. For non-systemd
systems install manually — see docs/INSTALL.md, section 'Manual installation'."
    fi
}

setup_privilege() {
    if [ "$(id -u)" -eq 0 ]; then
        SUDO=""
        return 0
    fi
    if [ -n "$ASTERMON_SUDO" ]; then
        SUDO=$ASTERMON_SUDO
    elif command -v sudo >/dev/null 2>&1; then
        SUDO=sudo
    else
        die "root privileges are required (run as root, or install sudo or set ASTERMON_SUDO)"
    fi
    log "root privileges required for system changes; using '$SUDO'"
}

run() {
    if [ -n "$SUDO" ]; then
        "$SUDO" "$@"
    else
        "$@"
    fi
}

require_commands() {
    for _cmd in useradd groupadd usermod getent install; do
        command -v "$_cmd" >/dev/null 2>&1 ||
            die "required command '$_cmd' not found (install the shadow/passwd and coreutils packages)"
    done
    for _candidate in /usr/sbin/nologin /sbin/nologin /bin/false; do
        if [ -x "$_candidate" ]; then
            NOLOGIN=$_candidate
            break
        fi
    done
    [ -n "$NOLOGIN" ] || die "no nologin/false shell found in /usr/sbin, /sbin or /bin"
}

# ---------------------------------------------------------------------------
# Version resolution and download
# ---------------------------------------------------------------------------
normalize_version() {
    _v=$1
    case "$_v" in v*) _v=${_v#v} ;; esac
    if ! printf '%s' "$_v" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$'; then
        die "invalid version '$1' (expected X.Y.Z, optionally with a pre-release suffix)"
    fi
    printf '%s\n' "$_v"
}

resolve_latest_tag() {
    _tag=""
    if command -v curl >/dev/null 2>&1; then
        _effective=$(curl -fsSL --retry 2 --connect-timeout 15 --max-time 60 \
            -o /dev/null -w '%{url_effective}' "$GITHUB_LATEST_URL" 2>/dev/null || true)
        case "$_effective" in
            */tag/*) _tag=${_effective##*/tag/} ;;
        esac
        if [ -z "$_tag" ]; then
            _json=$(curl -fsSL --retry 2 --connect-timeout 15 --max-time 60 \
                -H 'Accept: application/vnd.github+json' "$API_LATEST_URL" 2>/dev/null || true)
            _tag=$(printf '%s\n' "$_json" |
                sed -n 's/^[[:space:]]*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' |
                head -n 1)
        fi
    elif command -v wget >/dev/null 2>&1; then
        _json=$(wget -q -T 30 -O - "$API_LATEST_URL" 2>/dev/null || true)
        _tag=$(printf '%s\n' "$_json" |
            sed -n 's/^[[:space:]]*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' |
            head -n 1)
    else
        die "curl or wget is required to download Astermon"
    fi
    if [ -z "$_tag" ]; then
        die "cannot determine the latest Astermon release (no releases published yet or no network).
Re-run with an explicit version, for example: ASTERMON_VERSION=0.1.0 sh install.sh"
    fi
    printf '%s\n' "$_tag"
}

download() {
    # $1 URL, $2 destination, $3 human description
    _url=$1
    _dest=$2
    _what=${3:-file}
    rm -f -- "$_dest"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 --retry-delay 1 --connect-timeout 20 --max-time 900 \
            -o "$_dest" "$_url" || die "failed to download $_what from $_url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$_dest" "$_url" || die "failed to download $_what from $_url"
    else
        die "curl or wget is required to download Astermon"
    fi
    [ -s "$_dest" ] || die "downloaded $_what is empty: $_url"
}

verify_checksum() {
    # $1 SHA256SUMS path, $2 file, $3 asset name
    _sums=$1
    _file=$2
    _name=$3
    _expected=$(awk -v f="$_name" '$2 == f || $2 == "*" f { print $1; exit }' "$_sums")
    [ -n "$_expected" ] || die "the release SHA256SUMS file has no entry for $_name — refusing to install"
    _actual=$(sha256_file "$_file")
    if [ "$_expected" != "$_actual" ]; then
        die "SHA-256 checksum mismatch for $_name
  expected: $_expected
  actual:   $_actual
The download is corrupt or has been tampered with. Nothing was installed."
    fi
    log "SHA-256 verified for $_name"
}

verify_signature() {
    # $1 release base URL, $2 downloaded file, $3 asset name
    [ -n "$ASTERMON_REQUIRE_SIGNATURE" ] || return 0
    _base=$1
    _file=$2
    _name=$3
    case "$ASTERMON_REQUIRE_SIGNATURE" in
        minisign)
            command -v minisign >/dev/null 2>&1 ||
                die "ASTERMON_REQUIRE_SIGNATURE=minisign but the minisign tool is not installed"
            if [ -z "$ASTERMON_MINISIGN_PUBKEY" ] || [ ! -f "$ASTERMON_MINISIGN_PUBKEY" ]; then
                die "ASTERMON_REQUIRE_SIGNATURE=minisign requires ASTERMON_MINISIGN_PUBKEY to point at a local public key file"
            fi
            download "$_base/$_name.minisig" "$ASTERMON_TMP/$_name.minisig" "minisign signature"
            if ! minisign -Vm "$_file" -p "$ASTERMON_MINISIGN_PUBKEY" -x "$ASTERMON_TMP/$_name.minisig" >/dev/null; then
                die "minisign signature verification failed for $_name — refusing to install"
            fi
            log "minisign signature verified for $_name"
            ;;
        cosign)
            command -v cosign >/dev/null 2>&1 ||
                die "ASTERMON_REQUIRE_SIGNATURE=cosign but the cosign tool is not installed"
            if [ -z "$ASTERMON_COSIGN_PUBKEY" ] || [ ! -f "$ASTERMON_COSIGN_PUBKEY" ]; then
                die "ASTERMON_REQUIRE_SIGNATURE=cosign requires ASTERMON_COSIGN_PUBKEY to point at a local public key file"
            fi
            download "$_base/$_name.sig" "$ASTERMON_TMP/$_name.sig" "cosign signature"
            if ! cosign verify-blob --key "$ASTERMON_COSIGN_PUBKEY" \
                --signature "$ASTERMON_TMP/$_name.sig" "$_file" >/dev/null 2>&1; then
                die "cosign signature verification failed for $_name — refusing to install"
            fi
            log "cosign signature verified for $_name"
            ;;
        *)
            die "unsupported ASTERMON_REQUIRE_SIGNATURE=$ASTERMON_REQUIRE_SIGNATURE (expected 'minisign' or 'cosign')"
            ;;
    esac
}

verify_attestation() {
    # $1 downloaded file, $2 asset name. Optional fail-closed provenance check.
    [ "$ATTESTATION_VERIFY" -eq 1 ] || return 0
    _file=$1
    _name=$2
    command -v gh >/dev/null 2>&1 ||
        die "ASTERMON_VERIFY_ATTESTATION is enabled but the GitHub CLI 'gh' is not installed.
Install it from https://cli.github.com/ or re-run without --verify-attestation."
    if ! gh attestation verify --help >/dev/null 2>&1; then
        die "the installed 'gh' CLI does not support 'gh attestation verify' (requires GitHub CLI 2.49 or newer).
Upgrade gh or re-run without --verify-attestation."
    fi
    _att_out=$ASTERMON_TMP/attestation-check.out
    if ! gh attestation verify "$_file" --repo "$REPO_SLUG" >"$_att_out" 2>&1; then
        _att_detail=$(tail -n 3 "$_att_out" 2>/dev/null | tr '\n' ' ')
        die "build-provenance attestation verification failed for $_name — refusing to install.
Possible causes: the binary is not attested by the $REPO_SLUG release workflow,
GitHub could not be reached, or the GitHub CLI is not authenticated
(run 'gh auth login' or set GH_TOKEN). gh output: ${_att_detail:-<none>}"
    fi
    log "build-provenance attestation verified for $_name"
}

# ---------------------------------------------------------------------------
# User, directory and file management
# ---------------------------------------------------------------------------
ensure_group() {
    _group=$1
    if getent group "$_group" >/dev/null 2>&1; then
        return 0
    fi
    run groupadd --system "$_group"
    log "created system group $_group"
}

ensure_user() {
    # $1 user, $2 primary group, $3 home dir, $4 comment
    _user=$1
    _pgroup=$2
    _home=$3
    _comment=$4
    if id "$_user" >/dev/null 2>&1; then
        return 0
    fi
    run useradd --system --gid "$_pgroup" --home-dir "$_home" --no-create-home \
        --shell "$NOLOGIN" --comment "$_comment" "$_user"
    log "created system user $_user (group $_pgroup, shell $NOLOGIN)"
}

install_managed_file() {
    # $1 source, $2 destination, $3 mode, $4 owner, $5 group
    _src=$1
    _dst=$2
    _mode=$3
    _owner=$4
    _grp=$5
    if [ -f "$_dst" ] && cmp -s -- "$_src" "$_dst"; then
        log "unchanged: $_dst"
        return 0
    fi
    run install -m "$_mode" -o "$_owner" -g "$_grp" "$_src" "$_dst"
    log "installed: $_dst"
}

# >>> BEGIN embedded deploy/astermon-hub.toml.example
# Generated by scripts/sync-installer-assets.sh from deploy/astermon-hub.toml.example — do not edit.
write_config_template() {
    cat > "$1" <<'ASTERMON_EMBED_CONFIG_TEMPLATE'
# Astermon configuration file — /etc/astermon-hub/astermon-hub.toml
#
# Every setting is optional; the built-in defaults are shown below. Values are
# loaded once at startup: run `systemctl restart astermon-hub.service` after editing.
#
# Precedence (lowest to highest):
#   built-in defaults  <  this file  <  ASTERMON_* environment variables  <  CLI flags
#
# Environment variables may also be placed in /etc/astermon-hub/astermon-hub.env (mode 0600
# root:astermon-hub), which astermon-hub.service loads when present. See docs/CONFIGURATION.md
# for the full reference, validation ranges and examples.
#
# Unknown keys are rejected at startup so that typos never go unnoticed; run
# `astermon-hub doctor` to validate the resulting configuration.

# ---------------------------------------------------------------------------
# Network
# ---------------------------------------------------------------------------

# Listen address. Keep it on loopback when a reverse proxy terminates TLS.
# env: ASTERMON_BIND
bind = "127.0.0.1:8720"

# Canonical public URL (no trailing slash needed). Required in production:
# it drives the Secure cookie flag, login redirects and links.
# Must start with http:// or https://.
# env: ASTERMON_PUBLIC_URL
# public_url = "https://astermon.example.com"

# Reverse proxies whose X-Forwarded-For / CF-Connecting-IP headers are trusted.
# CIDR notation is required; bare IP addresses are rejected. Only list proxies
# you control — otherwise clients could spoof their address.
# env: ASTERMON_TRUSTED_PROXIES (comma separated)
trusted_proxies = []
# trusted_proxies = ["127.0.0.1/32", "::1/128"]

# Honour forwarding headers at all. Default: automatic — enabled when
# trusted_proxies is non-empty. Set explicitly only if you know why.
# env: ASTERMON_TRUST_FORWARDED_HEADERS
# trust_forwarded_headers = true

# ---------------------------------------------------------------------------
# Paths
# ---------------------------------------------------------------------------

# Database, backups, managed applications and key material. Must be on a local
# filesystem with working SQLite locking (no NFS/SMB/CIFS).
# env: ASTERMON_DATA_DIR
data_dir = "/var/lib/astermon-hub"

# ---------------------------------------------------------------------------
# Sessions and authentication
# ---------------------------------------------------------------------------

# Sliding session lifetime in hours (1–8760). The absolute cap is 30 days.
# env: ASTERMON_SESSION_TTL_HOURS
session_ttl_hours = 168

# Force the Secure cookie attribute. Default: automatic — true when public_url
# is https://. Leave unset unless you terminate TLS in an unusual way.
# env: ASTERMON_SECURE_COOKIES
# secure_cookies = true

# Require `astermon-hub setup-token` before the web-based first-run setup is allowed.
# CLI account creation (`astermon-hub user create-admin`) always works. Recommended for
# any internet-reachable instance.
# env: ASTERMON_SETUP_TOKEN_REQUIRED
setup_token_required = false

# ---------------------------------------------------------------------------
# Database and background jobs
# ---------------------------------------------------------------------------

# SQLite connection pool size (1–64). 8 is plenty for a home server.
# env: ASTERMON_DB_MAX_CONNECTIONS
db_max_connections = 8

# Concurrent background jobs (1–8): copies, moves, deletes, backups, deploys.
# env: ASTERMON_JOB_CONCURRENCY
job_concurrency = 2

# ---------------------------------------------------------------------------
# Monitoring and logging
# ---------------------------------------------------------------------------

# Resource monitor sampling interval in seconds (1–300).
# env: ASTERMON_MONITOR_INTERVAL_SECS
monitor_interval_secs = 5

# Log level written to stderr/journald: error, warn, info, debug, trace.
# RUST_LOG, when set, overrides this at runtime.
# env: ASTERMON_LOG_LEVEL
log_level = "info"

# ---------------------------------------------------------------------------
ASTERMON_EMBED_CONFIG_TEMPLATE
}
# <<< END embedded deploy/astermon-hub.toml.example

# >>> BEGIN embedded deploy/astermon-hub.service
# Generated by scripts/sync-installer-assets.sh from deploy/astermon-hub.service — do not edit.
write_unit_astermon_hub_service() {
    cat > "$1" <<'ASTERMON_EMBED_ASTERMON_HUB_SERVICE'
[Unit]
Description=Astermon — Self-hosted AI ops hub and fleet console
Documentation=https://github.com/willtanoe/astermon/blob/main/docs/DEPLOY-HUB.md
Documentation=https://github.com/willtanoe/astermon/blob/main/docs/OPERATIONS.md
After=network-online.target
Wants=network-online.target

[Service]
# `astermon-hub serve` runs in the foreground, logs to stderr (journald) and shuts down
# gracefully on SIGTERM (in-flight requests finish, then WAL checkpoint).
Type=simple
ExecStart=/usr/local/bin/astermon-hub serve
Restart=on-failure
RestartSec=2
TimeoutStopSec=30
KillSignal=SIGTERM

# Unprivileged service account created by the installer.
User=astermon-hub
Group=astermon-hub
WorkingDirectory=/var/lib/astermon-hub
Environment=ASTERMON_CONFIG=/etc/astermon-hub/astermon-hub.toml
# Optional operator overrides (ASTERMON_* variables, mode 0600 root:astermon-hub).
EnvironmentFile=-/etc/astermon-hub/astermon-hub.env
# Root-only LLM provider key file (read by systemd as root before privilege drop).
EnvironmentFile=-/etc/astermon-hub/llm.env

# The configuration file must exist before the service starts. The installer
# creates it; if you delete it, systemd will report a failed unit instead of
# silently starting with defaults.
# Config is read once at startup: `systemctl restart astermon-hub.service` after edits.

# Files written by the server are 0600/0700: no access for group or other users.
UMask=0077
Environment=HOME=/var/lib/astermon-hub
Environment=XDG_DATA_HOME=/var/lib/astermon-hub/.local/share
Environment=XDG_CONFIG_HOME=/var/lib/astermon-hub/.config
Environment=XDG_CACHE_HOME=/var/lib/astermon-hub/.cache
Environment=XDG_STATE_HOME=/var/lib/astermon-hub/.local/state

# CPU/memory guardrails (includes spawned OpenCode sidecar runs). Tune with a drop-in, e.g.
#   /etc/systemd/system/astermon-hub.service.d/20-memory.conf
#   [Service]
#   MemoryHigh=2G
#   MemoryMax=4G
MemoryHigh=1G
MemoryMax=2G
LimitNOFILE=65536

# ---- Sandboxing -----------------------------------------------------------
# The server itself never needs privileges: it listens on an unprivileged port
# and reads/writes only its own data directory.
NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=/var/lib/astermon-hub
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
# Verified with OpenCode v2.4.3 (`p5_r1`-`p5_r3` 24/24 pass under MDWE=yes; Bun/JSC falls back cleanly without W^X).
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @mount @swap @reboot @obsolete @raw-io @cpu-emulation

# Optional network egress/ingress firewalling via systemd (uncomment and add
# your VPN/management subnet and reverse-proxy IP if desired):
# IPAddressDeny=any
# IPAddressAllow=localhost 100.64.0.0/10

[Install]
WantedBy=multi-user.target
ASTERMON_EMBED_ASTERMON_HUB_SERVICE
}
# <<< END embedded deploy/astermon-hub.service

# >>> BEGIN embedded deploy/astermon-hub-backup.service
# Generated by scripts/sync-installer-assets.sh from deploy/astermon-hub-backup.service — do not edit.
write_unit_astermon_hub_backup_service() {
    cat > "$1" <<'ASTERMON_EMBED_ASTERMON_HUB_BACKUP_SERVICE'
[Unit]
Description=Astermon — Daily SQLite database backup
Documentation=https://github.com/willtanoe/astermon/blob/main/docs/OPERATIONS.md
After=local-fs.target

[Service]
Type=oneshot
ExecStart=/bin/sh -eu -c 'out=$(/usr/local/bin/astermon-hub backup-db --keep 14); if [ -n "${ASTERMON_BACKUP_AGE_RECIPIENT:-}" ]; then if ! command -v age >/dev/null 2>&1; then echo "astermon-hub-backup: ASTERMON_BACKUP_AGE_RECIPIENT is set, but age binary was not found in PATH; keeping plaintext backup at $out" >&2; exit 1; fi; if ! age -r "$ASTERMON_BACKUP_AGE_RECIPIENT" -o "${out}.age.tmp" "$out"; then rm -f -- "${out}.age.tmp"; echo "astermon-hub-backup: age encryption failed; keeping plaintext backup at $out" >&2; exit 1; fi; chmod 0600 "${out}.age.tmp"; mv -f -- "${out}.age.tmp" "${out}.age"; rm -f -- "$out"; ls -1t "$(dirname "$out")"/astermon-hub-db-*.sqlite.age 2>/dev/null | tail -n +15 | xargs -r rm -f --; fi'

User=astermon-hub
Group=astermon-hub
WorkingDirectory=/var/lib/astermon-hub
Environment=ASTERMON_CONFIG=/etc/astermon-hub/astermon-hub.toml
EnvironmentFile=-/etc/astermon-hub/astermon-hub.env

UMask=0077
MemoryHigh=256M
MemoryMax=512M

NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=/var/lib/astermon-hub
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
ProtectProc=invisible
ProcSubset=pid
RestrictAddressFamilies=AF_UNIX
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @mount @swap @reboot @obsolete @raw-io @cpu-emulation
ASTERMON_EMBED_ASTERMON_HUB_BACKUP_SERVICE
}
# <<< END embedded deploy/astermon-hub-backup.service

# >>> BEGIN embedded deploy/astermon-hub-backup.timer
# Generated by scripts/sync-installer-assets.sh from deploy/astermon-hub-backup.timer — do not edit.
write_unit_astermon_hub_backup_timer() {
    cat > "$1" <<'ASTERMON_EMBED_ASTERMON_HUB_BACKUP_TIMER'
[Unit]
Description=Astermon — Daily SQLite database backup timer
Documentation=https://github.com/willtanoe/astermon/blob/main/docs/OPERATIONS.md

[Timer]
OnCalendar=daily
RandomizedDelaySec=15m
Persistent=true
Unit=astermon-hub-backup.service

[Install]
WantedBy=timers.target
ASTERMON_EMBED_ASTERMON_HUB_BACKUP_TIMER
}
# <<< END embedded deploy/astermon-hub-backup.timer

render_main_config() {
    # $1 destination path
    _dst=$1
    write_config_template "$ASTERMON_TMP/astermon-hub.toml.tpl"
    _e_bind=$(sed_escape "$BIND")
    _e_data=$(sed_escape "$DATA_DIR")
    sed \
        -e "s|^bind = .*|bind = \"$_e_bind\"|" \
        -e "s|^data_dir = .*|data_dir = \"$_e_data\"|" \
        "$ASTERMON_TMP/astermon-hub.toml.tpl" >"$ASTERMON_TMP/astermon-hub.toml.step1"

    if [ -n "$PUBLIC_URL" ]; then
        _e_url=$(sed_escape "$PUBLIC_URL")
        sed -e "s|^# public_url = .*|public_url = \"$_e_url\"|" \
            "$ASTERMON_TMP/astermon-hub.toml.step1" >"$ASTERMON_TMP/astermon-hub.toml.step2"
        mv -- "$ASTERMON_TMP/astermon-hub.toml.step2" "$ASTERMON_TMP/astermon-hub.toml.step1"
    fi

    if [ -n "$TRUSTED_PROXIES" ]; then
        _proxy_list=""
        _old_ifs=$IFS
        IFS=,
        # Intentional word splitting on commas; the value was validated above.
        # shellcheck disable=SC2086
        for _proxy in $TRUSTED_PROXIES; do
            _proxy_list="${_proxy_list}${_proxy_list:+, }\"${_proxy}\""
        done
        IFS=$_old_ifs
        sed -e "s|^trusted_proxies = .*|trusted_proxies = [$_proxy_list]|" \
            "$ASTERMON_TMP/astermon-hub.toml.step1" >"$ASTERMON_TMP/astermon-hub.toml.step2"
        mv -- "$ASTERMON_TMP/astermon-hub.toml.step2" "$ASTERMON_TMP/astermon-hub.toml.step1"
    fi

    cp -- "$ASTERMON_TMP/astermon-hub.toml.step1" "$_dst"
}

write_paths_dropin() {
    # $1 destination, rest: paths
    _dst=$1
    shift
    {
        printf '[Service]\n'
        printf '# Generated by the Astermon installer: custom data/storage directories.\n'
        printf 'ReadWritePaths=\n'
        printf 'ReadWritePaths='
        _first=1
        for _path in "$@"; do
            if [ "$_first" -eq 1 ]; then
                _first=0
            else
                printf ' '
            fi
            printf '%s' "$_path"
        done
        printf '\n'
    } >"$_dst"
}

wait_for_health() {
    _bind=$1
    _host=${_bind%:*}
    _port=${_bind##*:}
    case "$_host" in
        0.0.0.0 | "[::]" | "::" | "") _host=127.0.0.1 ;;
    esac
    _host=${_host#[}
    _host=${_host%]}
    case "$_host" in
        *:*) _url_host="[$_host]" ;;
        *) _url_host=$_host ;;
    esac
    _i=0
    while [ "$_i" -lt 30 ]; do
        if command -v curl >/dev/null 2>&1; then
            if curl -fsS --max-time 2 "http://$_url_host:$_port/healthz" >/dev/null 2>&1; then
                return 0
            fi
        elif command -v wget >/dev/null 2>&1; then
            if wget -q -T 2 -O /dev/null "http://$_url_host:$_port/healthz" 2>/dev/null; then
                return 0
            fi
        fi
        _i=$((_i + 1))
        sleep 1
    done
    return 1
}

# ---------------------------------------------------------------------------
# Parse boolean/mode settings and validate the requested configuration
# ---------------------------------------------------------------------------
parse_bool "ASTERMON_NO_START" "$ASTERMON_NO_START" 0
NO_START=$PARSED_BOOL
parse_bool "ASTERMON_DRY_RUN" "$ASTERMON_DRY_RUN" 0
DRY_RUN=$PARSED_BOOL
parse_bool "ASTERMON_VERIFY_ATTESTATION" "$ASTERMON_VERIFY_ATTESTATION" 0
ATTESTATION_VERIFY=$PARSED_BOOL

[ -n "$ASTERMON_BIND" ] || die "bind address must not be empty"
case "$ASTERMON_BIND" in
    *:*) ;;
    *) die "invalid bind address '$ASTERMON_BIND' (expected HOST:PORT, e.g. 127.0.0.1:8720)" ;;
esac
case "$ASTERMON_BIND" in
    *" "* | *"	"*) die "invalid bind address '$ASTERMON_BIND' (whitespace is not allowed)" ;;
esac
BIND=$ASTERMON_BIND
_bind_port=${BIND##*:}
case "$_bind_port" in
    0 | "" | *[!0-9]*) die "invalid port in bind address '$BIND' (expected 1-65535)" ;;
esac

PUBLIC_URL=""
if [ -n "$ASTERMON_PUBLIC_URL" ]; then
    case "$ASTERMON_PUBLIC_URL" in
        http://* | https://*) ;;
        *) die "invalid public URL '$ASTERMON_PUBLIC_URL' (must start with http:// or https://)" ;;
    esac
    case "$ASTERMON_PUBLIC_URL" in
        *[[:space:]]*) die "invalid public URL '$ASTERMON_PUBLIC_URL' (whitespace is not allowed)" ;;
    esac
    PUBLIC_URL=${ASTERMON_PUBLIC_URL%/}
fi

case "$ASTERMON_DATA_DIR" in
    /*) ;;
    *) die "data directory must be an absolute path: '$ASTERMON_DATA_DIR'" ;;
esac
[ "$ASTERMON_DATA_DIR" != "/" ] || die "data directory must not be /"
DATA_DIR=${ASTERMON_DATA_DIR%/}

TRUSTED_PROXIES=""
if [ -n "$ASTERMON_TRUSTED_PROXIES" ]; then
    if ! printf '%s' "$ASTERMON_TRUSTED_PROXIES" |
        grep -Eq '^[[:space:]]*[0-9A-Fa-f:.]+/[0-9]{1,3}([[:space:]]*,[[:space:]]*[0-9A-Fa-f:.]+/[0-9]{1,3})*[[:space:]]*$'; then
        die "invalid ASTERMON_TRUSTED_PROXIES='$ASTERMON_TRUSTED_PROXIES' (expected comma-separated CIDRs, e.g. 127.0.0.1/32,::1/128)"
    fi
    TRUSTED_PROXIES=$(printf '%s' "$ASTERMON_TRUSTED_PROXIES" | tr -d '[:space:]')
fi

case "$ASTERMON_RELEASE_BASE_URL" in
    *[[:space:]]*) die "ASTERMON_RELEASE_BASE_URL must not contain whitespace" ;;
esac
RELEASE_BASE=${ASTERMON_RELEASE_BASE_URL%/}

# ---------------------------------------------------------------------------
# Detection and release resolution
# ---------------------------------------------------------------------------
ARCH=$(detect_arch)
_os_info=$(detect_os)
OS_PRETTY=${_os_info%%|*}
_rest=${_os_info#*|}
OS_FAMILY=${_rest%%|*}
OS_ID=${_rest#*|}

require_systemd
require_commands

if [ "$ASTERMON_VERSION" = "latest" ] || [ -z "$ASTERMON_VERSION" ]; then
    log "resolving the latest Astermon release"
    _tag=$(resolve_latest_tag)
else
    _tag=$ASTERMON_VERSION
fi
VERSION=$(normalize_version "$_tag")
TAG="v$VERSION"
RELEASE_URL="$RELEASE_BASE/$TAG"
BINARY_ASSET="astermon-hub-linux-$ARCH"

log "Astermon $VERSION for linux/$ARCH"
log "platform: $OS_PRETTY"
if [ "$OS_FAMILY" != "debian" ]; then
    warn "distribution '$OS_ID' is not a tested Debian/Ubuntu derivative; systemd, useradd and install are required and the unit paths must match your distro (best-effort support)"
fi

if [ "$DRY_RUN" -eq 0 ]; then
    setup_privilege
else
    if [ "$(id -u)" -ne 0 ]; then
        log "dry run: would use sudo/root privileges for system changes"
    fi
fi

ASTERMON_TMP=$(mktemp -d "${TMPDIR:-/tmp}/astermon-install.XXXXXX") ||
    die "cannot create a temporary directory in ${TMPDIR:-/tmp}"

# ---------------------------------------------------------------------------
# Download and verify
# ---------------------------------------------------------------------------
log "downloading $BINARY_ASSET and SHA256SUMS from $RELEASE_URL"
download "$RELEASE_URL/$BINARY_ASSET" "$ASTERMON_TMP/$BINARY_ASSET" "Astermon binary"
download "$RELEASE_URL/SHA256SUMS" "$ASTERMON_TMP/SHA256SUMS" "SHA256SUMS"
verify_checksum "$ASTERMON_TMP/SHA256SUMS" "$ASTERMON_TMP/$BINARY_ASSET" "$BINARY_ASSET"
verify_signature "$RELEASE_URL" "$ASTERMON_TMP/$BINARY_ASSET" "$BINARY_ASSET"
verify_attestation "$ASTERMON_TMP/$BINARY_ASSET" "$BINARY_ASSET"

chmod 0755 "$ASTERMON_TMP/$BINARY_ASSET"
if ! _version_output=$("$ASTERMON_TMP/$BINARY_ASSET" version 2>&1); then
    die "the downloaded binary cannot run on this host:
$_version_output
This usually means a glibc version or CPU architecture mismatch. Build Astermon
from source instead — see docs/INSTALL.md, section 'Build from source'."
fi
_binary_version=$(printf '%s\n' "$_version_output" | head -n 1 | awk '{print $2}')
if [ "$_binary_version" != "$VERSION" ]; then
    die "release $TAG contains a binary reporting version '${_binary_version:-unknown}' — refusing to install"
fi
log "binary self-check passed (astermon-hub version $VERSION)"

_old_version=""
if [ -x "$BIN_PATH" ]; then
    _old_version=$("$BIN_PATH" version 2>/dev/null | head -n 1 | awk '{print $2}') || _old_version=""
    case "$_old_version" in
        "" | *[!0-9A-Za-z._-]*) _old_version="unknown" ;;
    esac
fi

# ---------------------------------------------------------------------------
# Plan
# ---------------------------------------------------------------------------
SERVICE_URL=${PUBLIC_URL:-http://$BIND}

# Human-readable strings used by the dry-run and final summaries.
if [ "$NO_START" -eq 1 ]; then START_STATE="no"; else START_STATE="yes"; fi
if [ "$ATTESTATION_VERIFY" -eq 1 ]; then
    ATTESTATION_STATE="verified via gh attestation"
else
    ATTESTATION_STATE="not verified (enable with --verify-attestation)"
fi
if [ -f "$CONFIG_FILE" ]; then CONFIG_STATE="preserved"; else CONFIG_STATE="created from template"; fi

if [ "$DRY_RUN" -eq 1 ]; then
    printf '\n'
    log "DRY RUN — no changes will be made. Planned actions:"
    printf '  version:          %s (tag %s)\n' "$VERSION" "$TAG"
    printf '  architecture:     linux/%s\n' "$ARCH"
    printf '  platform:         %s\n' "$OS_PRETTY"
    printf '  binary:           %s (0755 root:root)\n' "$BIN_PATH"
    printf '  previous binary:  %s\n' "${_old_version:-none}"
    printf '  service account:  astermon-hub\n'
    printf '  data directory:   %s (0750 astermon-hub:astermon-hub)\n' "$DATA_DIR"
    printf '  configuration:    %s (%s)\n' "$CONFIG_FILE" "$CONFIG_STATE"
    printf '  bind/public url:  %s / %s\n' "$BIND" "${PUBLIC_URL:-<not set>}"
    printf '  trusted proxies:  %s\n' "${TRUSTED_PROXIES:-<none>}"
    printf '  provenance:       %s\n' "$ATTESTATION_STATE"
    printf '  service:          astermon-hub.service (+ astermon-hub-backup.timer)\n'
    printf '  start service:    %s\n' "$START_STATE"
    printf '\nRe-run without --dry-run (or ASTERMON_DRY_RUN=0) to apply.\n'
    exit 0
fi

# ---------------------------------------------------------------------------
# Service account and directories
# ---------------------------------------------------------------------------
log "creating service account and directories"
ensure_group astermon-hub
ensure_user astermon-hub astermon-hub /nonexistent "Astermon Hub service account"

run install -d -m 0750 -o astermon-hub -g astermon-hub "$DATA_DIR"
run install -d -m 0750 -o root -g astermon-hub "$CONFIG_DIR"

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------
if [ -f "$CONFIG_FILE" ]; then
    log "preserving existing configuration: $CONFIG_FILE"
    if [ "$BIND" != "$DEFAULT_BIND" ] || [ -n "$PUBLIC_URL" ] || \
        [ "$DATA_DIR" != "$DEFAULT_DATA_DIR" ] || \
        [ -n "$TRUSTED_PROXIES" ]; then
        warn "configuration options were supplied but $CONFIG_FILE already exists; it was NOT modified"
        warn "edit it manually or remove it before re-running the installer to apply the new values"
    fi
else
    log "creating $CONFIG_FILE from the packaged template"
    render_main_config "$ASTERMON_TMP/astermon-hub.toml.rendered"
    install_managed_file "$ASTERMON_TMP/astermon-hub.toml.rendered" "$CONFIG_FILE" 0640 root astermon-hub
fi

# ---------------------------------------------------------------------------
# Binary
# ---------------------------------------------------------------------------
if [ -n "$_old_version" ] && [ "$_old_version" != "$VERSION" ]; then
    log "replacing Astermon $_old_version with $VERSION"
    run install -d -m 0755 -o root -g root "$LIB_DIR"
    run cp -p -- "$BIN_PATH" "$LIB_DIR/astermon-hub-$_old_version"
    log "kept previous binary as $LIB_DIR/astermon-hub-$_old_version (for rollback)"
else
    log "installing Astermon $VERSION"
fi
run install -m 0755 -o root -g root "$ASTERMON_TMP/$BINARY_ASSET" "$BIN_PATH.new"
run mv -f -- "$BIN_PATH.new" "$BIN_PATH"
log "installed: $BIN_PATH"

# ---------------------------------------------------------------------------
# systemd units
# ---------------------------------------------------------------------------
write_unit_astermon_hub_service "$ASTERMON_TMP/astermon-hub.service"
install_managed_file "$ASTERMON_TMP/astermon-hub.service" "$UNIT_DIR/astermon-hub.service" 0644 root root
write_unit_astermon_hub_backup_service "$ASTERMON_TMP/astermon-hub-backup.service"
install_managed_file "$ASTERMON_TMP/astermon-hub-backup.service" "$UNIT_DIR/astermon-hub-backup.service" 0644 root root
write_unit_astermon_hub_backup_timer "$ASTERMON_TMP/astermon-hub-backup.timer"
install_managed_file "$ASTERMON_TMP/astermon-hub-backup.timer" "$UNIT_DIR/astermon-hub-backup.timer" 0644 root root

# systemd's ProtectSystem=strict makes everything but /usr, /boot and /etc
# read-only; custom data locations therefore need ReadWritePaths.
if [ "$DATA_DIR" != "$DEFAULT_DATA_DIR" ]; then
    run install -d -m 0755 "$MAIN_DROPIN_DIR"
    write_paths_dropin "$ASTERMON_TMP/10-astermon-hub-paths.conf" "$DATA_DIR"
    install_managed_file "$ASTERMON_TMP/10-astermon-hub-paths.conf" "$MAIN_DROPIN_DIR/10-astermon-hub-paths.conf" 0644 root root
else
    if [ -f "$MAIN_DROPIN_DIR/10-astermon-hub-paths.conf" ]; then
        run rm -f -- "$MAIN_DROPIN_DIR/10-astermon-hub-paths.conf"
        log "removed stale custom-path drop-in for astermon-hub.service"
    fi
    if [ -d "$MAIN_DROPIN_DIR" ]; then
        run rmdir "$MAIN_DROPIN_DIR" 2>/dev/null || true
    fi
fi

run systemctl daemon-reload

provision_local_node() {
    _node_bin="/usr/local/bin/astermon-node"
    if [ -x /opt/astermon-node/astermon-node ] && [ ! -x /usr/local/bin/astermon-node ]; then
        _node_bin=/opt/astermon-node/astermon-node
    fi

    _node_tarball="astermon-node-$VERSION-linux-$ARCH.tar.gz"
    if grep -Eq "[[:space:]]\*?${_node_tarball}$" "$ASTERMON_TMP/SHA256SUMS" 2>/dev/null; then
        log "downloading $_node_tarball to install/upgrade local node agent"
        download "$RELEASE_URL/$_node_tarball" "$ASTERMON_TMP/$_node_tarball" "astermon-node tarball"
        verify_checksum "$ASTERMON_TMP/SHA256SUMS" "$ASTERMON_TMP/$_node_tarball" "$_node_tarball"
        if [ "$DRY_RUN" -eq 0 ]; then
            _node_extract="$ASTERMON_TMP/node-extract"
            mkdir -p "$_node_extract"
            tar -xzf "$ASTERMON_TMP/$_node_tarball" -C "$_node_extract"
            _new_node_bin=$(find "$_node_extract" -maxdepth 2 -type f -name astermon-node | head -n 1)
            if [ -n "$_new_node_bin" ] && [ -f "$_new_node_bin" ]; then
                install_managed_file "$_new_node_bin" "$_node_bin" 0755 root root
            fi
        else
            log "dry run: would install/upgrade $_node_bin to $VERSION"
        fi
    fi

    if [ ! -x "$_node_bin" ]; then
        warn "astermon-node binary not found; skipping automatic local-node enrollment"
        return 0
    fi

    if ! id astermon-node >/dev/null 2>&1; then
        run useradd --system --home-dir /var/lib/astermon-node --no-create-home --shell "$NOLOGIN" astermon-node
    fi
    run install -d -m 0750 -o root -g astermon-node /etc/astermon-node
    run install -d -m 0700 -o astermon-node -g astermon-node /var/lib/astermon-node

    if [ ! -f /etc/astermon-node/policy.toml ]; then
        cat > "$ASTERMON_TMP/local-policy.toml" <<'ASTERMON_LOCAL_POLICY'
# Default read-only policy for the hub's local "This server" node.
allowed_tools = [
  "node_overview",
  "service_status",
  "services_list",
  "failed_units",
  "journal_read",
  "disk_usage",
  "top_processes",
  "listening_ports",
  "firewall_summary",
  "fail2ban_status",
  "config_read",
  "pm2_status",
]
allowed_units = []
sudo_systemctl = false
sudo_firewall = false
ASTERMON_LOCAL_POLICY
        install_managed_file "$ASTERMON_TMP/local-policy.toml" /etc/astermon-node/policy.toml 0640 root astermon-node
    fi

    if [ ! -f /etc/sudoers.d/astermon-node ] && [ -d /etc/sudoers.d ]; then
        cat > "$ASTERMON_TMP/astermon-node.sudoers" <<'ASTERMON_LOCAL_SUDOERS'
Defaults:astermon-node !requiretty
astermon-node ALL=(root) NOPASSWD: /usr/bin/journalctl *, /usr/sbin/ss *, /usr/bin/ss *, /usr/bin/firewall-cmd --list-all, /usr/sbin/ufw status *, /usr/sbin/nft list ruleset, /usr/bin/fail2ban-client status*
ASTERMON_LOCAL_SUDOERS
        if ! command -v visudo >/dev/null 2>&1 || visudo -cf "$ASTERMON_TMP/astermon-node.sudoers" >/dev/null 2>&1; then
            install_managed_file "$ASTERMON_TMP/astermon-node.sudoers" /etc/sudoers.d/astermon-node 0440 root root
        fi
    fi

    if [ ! -f "$UNIT_DIR/astermon-node.service" ]; then
        cat > "$ASTERMON_TMP/astermon-node.service" <<ASTERMON_LOCAL_NODE_UNIT
[Unit]
Description=Astermon Typed-Tool Node Agent (Local Host)
After=network-online.target astermon-hub.service
Wants=network-online.target

[Service]
Type=simple
User=astermon-node
Group=astermon-node
ExecStart=$_node_bin run --state-dir /var/lib/astermon-node --policy /etc/astermon-node/policy.toml
Restart=on-failure
RestartSec=3
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=/var/lib/astermon-node
ReadOnlyPaths=/etc/astermon-node

[Install]
WantedBy=multi-user.target
ASTERMON_LOCAL_NODE_UNIT
        install_managed_file "$ASTERMON_TMP/astermon-node.service" "$UNIT_DIR/astermon-node.service" 0644 root root
        run systemctl daemon-reload
    fi

    if [ ! -f /var/lib/astermon-node/identity.json ]; then
        _tok_file="/var/lib/astermon-node/.local-node.tok"
        ASTERMON_LOCAL_TOK_FILE="$_tok_file"
        rm -f -- "$_tok_file"
        run "$BIN_PATH" --config "$CONFIG_FILE" local-node-token --out "$_tok_file"
        _enroll_rc=0
        if [ -s "$_tok_file" ]; then
            chown astermon-node:astermon-node "$_tok_file"
            chmod 0600 "$_tok_file"
            su -s /bin/sh astermon-node -c \
                "$_node_bin enroll --hub-url http://$BIND --token-file $_tok_file --state-dir /var/lib/astermon-node" || _enroll_rc=$?
        fi
        rm -f -- "$_tok_file"
        ASTERMON_LOCAL_TOK_FILE=""
        [ "$_enroll_rc" -eq 0 ] || return "$_enroll_rc"
    fi

    run systemctl enable astermon-node.service
    if run systemctl is-active --quiet astermon-node.service; then
        run systemctl restart astermon-node.service
    else
        run systemctl start astermon-node.service
    fi
    log "local node ('This server') provisioned and active"
}

# ---------------------------------------------------------------------------
# Enable and start
# ---------------------------------------------------------------------------
if [ "$NO_START" -eq 1 ]; then
    log "skipping service start (--no-start / ASTERMON_NO_START=1)"
    if run systemctl is-active --quiet astermon-hub.service; then
        warn "astermon-hub.service is still running the previously installed binary; restart it to apply the update: systemctl restart astermon-hub.service"
    fi
else
    run systemctl enable astermon-hub.service
    run systemctl enable --now astermon-hub-backup.timer
    if run systemctl is-active --quiet astermon-hub.service; then
        run systemctl restart astermon-hub.service
        log "restarted astermon-hub.service"
    else
        run systemctl start astermon-hub.service
        log "started astermon-hub.service"
    fi

    if wait_for_health "$BIND"; then
        log "health check passed: $SERVICE_URL (/healthz)"
    else
        die "astermon-hub.service was started but /healthz did not answer at $SERVICE_URL within 30 seconds.
Inspect the service logs with:
  journalctl -u astermon-hub.service -n 100 --no-pager
Common causes: invalid configuration (run 'astermon-hub doctor'), address already in use,
or a missing writable directory."
    fi

    if [ "$WITH_LOCAL_NODE" -eq 1 ]; then
        provision_local_node
    fi
fi

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------
if [ "$NO_START" -eq 1 ]; then
    SERVICE_STATE=" (installed, not started)"
else
    SERVICE_STATE=" (enabled, running)"
fi

printf '\n'
if [ -n "$_old_version" ] && [ "$_old_version" != "$VERSION" ]; then
    log "Astermon updated from $_old_version to $VERSION"
else
    log "Astermon $VERSION installed"
fi
printf '  binary:        %s\n' "$BIN_PATH"
printf '  configuration: %s\n' "$CONFIG_FILE"
printf '  data:          %s\n' "$DATA_DIR"
printf '  service:       astermon-hub.service%s\n' \
    "$SERVICE_STATE"
printf '  web UI:        %s\n' "$SERVICE_URL"
printf '\nNext steps:\n'
printf '  1. Create the first administrator (there is no default password):\n'
printf '       sudo -u astermon-hub /usr/local/bin/astermon-hub user create-admin admin --password-stdin\n'
printf '     Alternatively use the web setup page with a one-shot token:\n'
printf '       sudo -u astermon-hub /usr/local/bin/astermon-hub setup-token\n'
printf '  2. Put Astermon behind TLS: set public_url/trusted_proxies and use nginx,\n'
printf '     Caddy or Cloudflare Tunnel — see docs/INSTALL.md.\n'
printf '  3. Verify the installation at any time:\n'
printf '       sudo -u astermon-hub /usr/local/bin/astermon-hub doctor\n'
printf '       sudo /usr/local/bin/astermon-hub status\n'
printf '\nDocumentation: https://github.com/willtanoe/astermon/tree/main/docs\n'
printf 'Uninstall:     https://github.com/willtanoe/astermon/releases/latest/download/uninstall.sh\n'
