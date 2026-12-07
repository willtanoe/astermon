#!/bin/sh
# Astermon uninstaller — Self-hosted AI ops hub and fleet console
#
# Removes the Astermon systemd unit and the installed binary. Configuration
# (/etc/astermon-hub) and the database (/var/lib/astermon-hub) are PRESERVED by default;
# only --purge deletes them, and --purge asks for a typed confirmation.
#
# Usage:
#   curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/uninstall.sh | sudo sh
#   sh uninstall.sh --purge
#   sh uninstall.sh --dry-run
#
# Run with --help for all options.
#
# Source: https://github.com/willtanoe/astermon  License: MIT

set -eu

REPO_SLUG="willtanoe/astermon"
DEFAULT_DATA_DIR="${ASTERMON_DEFAULT_DATA_DIR:-/var/lib/astermon-hub}"
CONFIG_DIR="${ASTERMON_CONFIG_DIR:-/etc/astermon-hub}"
ENV_FILE="${ASTERMON_ENV_FILE:-$CONFIG_DIR/astermon-hub.env}"
BIN_PATH="${ASTERMON_BIN_PATH:-/usr/local/bin/astermon-hub}"
LIB_DIR="${ASTERMON_LIB_DIR:-/usr/local/lib/astermon-hub}"
UNIT_DIR="${ASTERMON_UNIT_DIR:-/etc/systemd/system}"
RUNTIME_DIR="${ASTERMON_RUNTIME_DIR:-/run/astermon-hub}"
MAIN_DROPIN_DIR="${ASTERMON_MAIN_DROPIN_DIR:-$UNIT_DIR/astermon-hub.service.d}"
SYSTEMD_RUN_DIR="${ASTERMON_SYSTEMD_RUN_DIR:-/run/systemd/system}"
NODE_OPT_DIR="${ASTERMON_NODE_OPT_DIR:-/opt/astermon-node}"
NODE_BIN_PATH="${ASTERMON_NODE_BIN_PATH:-/usr/local/bin/astermon-node}"
NODE_CONFIG_DIR="${ASTERMON_NODE_CONFIG_DIR:-/etc/astermon-node}"
NODE_DATA_DIR="${ASTERMON_NODE_DATA_DIR:-/var/lib/astermon-node}"
NODE_SUDOERS_FILE="${ASTERMON_NODE_SUDOERS_FILE:-/etc/sudoers.d/astermon-node}"
AGENT_DATA_DIR="${ASTERMON_AGENT_DATA_DIR:-/var/lib/astermon-agent}"
ANCHOR_LOG_DIR="${ASTERMON_ANCHOR_LOG_DIR:-/var/log/astermon-anchor}"
PASSWD_FILE="${ASTERMON_PASSWD_FILE:-/etc/passwd}"
GROUP_FILE="${ASTERMON_GROUP_FILE:-/etc/group}"
UNITS="astermon-hub.service astermon-hub-backup.timer astermon-hub-backup.service astermon-opencode-sidecar.service astermon-node.service astermon-node-update.path astermon-node-update.service"
SERVICE_ACCOUNTS="astermon-hub astermon-agent astermon-anchor astermon-node"
FAILURES=""
FAILURE_COUNT=0

ASTERMON_PURGE=${ASTERMON_PURGE:-0}
ASTERMON_ASSUME_YES=${ASTERMON_ASSUME_YES:-0}
ASTERMON_REMOVE_USER=${ASTERMON_REMOVE_USER:-0}
ASTERMON_KEEP_USER=${ASTERMON_KEEP_USER:-0}
ASTERMON_DRY_RUN=${ASTERMON_DRY_RUN:-0}
ASTERMON_SUDO=${ASTERMON_SUDO:-}

SUDO=""
PARSED_BOOL=""

umask 0022

log() { printf '[astermon] %s\n' "$*"; }
warn() { printf '[astermon] WARNING: %s\n' "$*" >&2; }
die() {
    printf '[astermon] ERROR: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'ASTERMON_USAGE'
Astermon uninstaller

Usage:
  uninstall.sh [options]

Options:
  --purge          ALSO delete /etc/astermon-hub and the data directory (default
                   /var/lib/astermon-hub). Requires an interactive typed confirmation.
  --yes, -y        Skip the typed confirmation for --purge (unattended use).
  --keep-user      Keep the astermon-hub service account (default).
  --remove-user    Delete the service account after removing the service.
                   Preserved files keep their numeric UID.
  --dry-run        Show what would be removed without changing anything.
  -h, --help       Show this help and exit.

Environment variables:
  ASTERMON_PURGE=1          Same as --purge.
  ASTERMON_ASSUME_YES=1     Same as --yes.
  ASTERMON_REMOVE_USER=1    Same as --remove-user.
  ASTERMON_DRY_RUN=1        Same as --dry-run.
  ASTERMON_SUDO             Command used to elevate privileges (default: sudo).

By default the following is preserved:
  /etc/astermon-hub/ (configuration) and /var/lib/astermon-hub/ (database, secrets).
  Re-installing Astermon will pick them up again.
ASTERMON_USAGE
}

astermon_cleanup() {
    _rc=$?
    if [ "$_rc" -ne 0 ]; then
        printf '\n[astermon] Uninstall did not complete (exit %s).\n' "$_rc" >&2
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
        --purge) ASTERMON_PURGE=1 ;;
        --yes | -y) ASTERMON_ASSUME_YES=1 ;;
        --keep-user) ASTERMON_KEEP_USER=1 ;;
        --remove-user) ASTERMON_REMOVE_USER=1 ;;
        --dry-run) ASTERMON_DRY_RUN=1 ;;
        *) die "unknown option: $1 (run with --help for usage)" ;;
    esac
    shift
done

parse_bool() {
    # $1 label, $2 raw value; sets PARSED_BOOL.
    case "$2" in
        1 | true | TRUE | True | yes | YES | Yes | on | ON) PARSED_BOOL=1 ;;
        0 | false | FALSE | False | no | NO | No | off | OFF | "") PARSED_BOOL=0 ;;
        *) die "invalid $1=$2 (expected 1/true/yes/on or 0/false/no/off)" ;;
    esac
}

parse_bool "ASTERMON_PURGE" "$ASTERMON_PURGE"
PURGE=$PARSED_BOOL
parse_bool "ASTERMON_ASSUME_YES" "$ASTERMON_ASSUME_YES"
ASSUME_YES=$PARSED_BOOL
parse_bool "ASTERMON_REMOVE_USER" "$ASTERMON_REMOVE_USER"
REMOVE_USER=$PARSED_BOOL
parse_bool "ASTERMON_KEEP_USER" "$ASTERMON_KEEP_USER"
KEEP_USER=$PARSED_BOOL
parse_bool "ASTERMON_DRY_RUN" "$ASTERMON_DRY_RUN"
DRY_RUN=$PARSED_BOOL

if [ "$KEEP_USER" -eq 1 ] && [ "$REMOVE_USER" -eq 1 ]; then
    die "--keep-user and --remove-user are mutually exclusive"
fi
if [ "$KEEP_USER" -eq 1 ]; then
    REMOVE_USER=0
fi

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------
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

have_systemd() {
    command -v systemctl >/dev/null 2>&1 && [ -d "$SYSTEMD_RUN_DIR" ]
}

config_value() {
    # Read `key = "value"` from astermon-hub.toml without a TOML parser.
    [ -f "$CONFIG_DIR/astermon-hub.toml" ] || return 0
    awk -v key="$1" '
        $1 == key && $2 == "=" {
            line = $0
            sub(/^[^"]*"/, "", line)
            sub(/".*$/, "", line)
            print line
            exit
        }
    ' "$CONFIG_DIR/astermon-hub.toml"
}

env_value() {
    # Read `KEY=value` from astermon-hub.env (last assignment wins).
    [ -f "$ENV_FILE" ] || return 0
    sed -n "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*//p" "$ENV_FILE" |
        tail -n 1 |
        sed -e 's/[[:space:]]*$//' -e 's/^"//' -e 's/"$//'
}

strip_slash() {
    _p=${1%/}
    printf '%s\n' "${_p:-/}"
}

is_purgeable_path() {
    case "$1" in
        "" | / | /etc | /etc/sudoers.d | /opt | /var | /var/lib | /var/log | /srv | /usr | /usr/local) return 1 ;;
        /*) return 0 ;;
        *) return 1 ;;
    esac
}

record_failure() {
    FAILURE_COUNT=$((FAILURE_COUNT + 1))
    FAILURES="${FAILURES}
  - $1"
    warn "$1"
}

remove_file() {
    if [ -e "$1" ] || [ -L "$1" ]; then
        if [ "$DRY_RUN" -eq 1 ]; then
            log "dry run: would remove file $1"
        else
            if run rm -f -- "$1"; then
                log "removed file: $1"
            else
                record_failure "failed to remove file: $1"
            fi
        fi
    fi
}

remove_tree() {
    if [ -e "$1" ] || [ -L "$1" ]; then
        if [ "$DRY_RUN" -eq 1 ]; then
            log "dry run: would remove directory $1"
        else
            if run rm -rf -- "$1"; then
                log "removed directory: $1"
            else
                record_failure "failed to remove directory: $1"
            fi
        fi
    fi
}

clear_anchor_attrs() {
    if [ ! -e "$ANCHOR_LOG_DIR" ] || [ -L "$ANCHOR_LOG_DIR" ]; then
        return 0
    fi
    if ! is_purgeable_path "$ANCHOR_LOG_DIR"; then
        return 0
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        log "dry run: would clear append-only/immutable attributes on $ANCHOR_LOG_DIR (chattr -R -a -i)"
        return 0
    fi
    if ! command -v chattr >/dev/null 2>&1; then
        warn "chattr not found; cannot clear append-only/immutable attributes on $ANCHOR_LOG_DIR"
        return 0
    fi
    # chattr -R does not follow symlinks; only operate on ANCHOR_LOG_DIR.
    if _chattr_err=$(run chattr -R -a -i -- "$ANCHOR_LOG_DIR" 2>&1); then
        log "cleared append-only/immutable attributes on $ANCHOR_LOG_DIR"
    else
        warn "chattr -R -a -i on $ANCHOR_LOG_DIR failed: ${_chattr_err:-unknown error}"
    fi
}

passwd_has_user() {
    [ -f "$PASSWD_FILE" ] && grep -q "^$1:" "$PASSWD_FILE" 2>/dev/null
}

group_has_name() {
    [ -f "$GROUP_FILE" ] && grep -q "^$1:" "$GROUP_FILE" 2>/dev/null
}

systemctl_maybe() {
    if have_systemd; then
        run systemctl "$@" >/dev/null 2>&1 || true
    fi
}

# ---------------------------------------------------------------------------
# Inspection (read-only, also used by --dry-run)
# ---------------------------------------------------------------------------
DATA_DIR=$(config_value data_dir)
[ -n "$DATA_DIR" ] || DATA_DIR=$(env_value ASTERMON_DATA_DIR)
DATA_DIR=$(strip_slash "${DATA_DIR:-$DEFAULT_DATA_DIR}")

CUSTOM_CONFIG=$(env_value ASTERMON_CONFIG)
if [ -n "$CUSTOM_CONFIG" ] && [ "${CUSTOM_CONFIG%/}" != "$CONFIG_DIR/astermon-hub.toml" ]; then
    warn "astermon-hub.env points ASTERMON_CONFIG at $CUSTOM_CONFIG; this uninstaller only manages $CONFIG_DIR/astermon-hub.toml"
fi

if [ "$PURGE" -eq 1 ] && [ "$DRY_RUN" -eq 0 ] && [ "$ASSUME_YES" -eq 0 ]; then
    printf '\n[astermon] WARNING: --purge permanently deletes configuration and user data:\n' >&2
    printf '         %s\n' "$CONFIG_DIR" >&2
    printf '         %s\n' "$DATA_DIR" >&2
    printf '         %s\n' "$NODE_CONFIG_DIR" >&2
    printf '         %s\n' "$NODE_DATA_DIR" >&2
    printf '         %s\n' "$AGENT_DATA_DIR" >&2
    printf '         %s\n' "$ANCHOR_LOG_DIR" >&2
    printf '         There is no undo unless you have a backup.\n\n' >&2
    printf 'Type PURGE to continue: ' >&2
    _confirm=""
    read -r _confirm || _confirm=""
    if [ "$_confirm" != "PURGE" ]; then
        die "purge aborted (confirmation did not match 'PURGE')"
    fi
fi

if [ "$DRY_RUN" -eq 0 ]; then
    setup_privilege
else
    if [ "$(id -u)" -ne 0 ]; then
        log "dry run: would use sudo/root privileges for system changes"
    fi
fi

log "Astermon uninstaller$([ "$DRY_RUN" -eq 1 ] && printf ' (dry run)')"
log "data directory:    $DATA_DIR"
log "purge data:        $([ "$PURGE" -eq 1 ] && printf yes || printf no)"
log "service accounts:  $([ "$REMOVE_USER" -eq 1 ] && printf 'remove' || printf 'keep')"

# ---------------------------------------------------------------------------
# Stop and remove services
# ---------------------------------------------------------------------------
for _unit in $UNITS; do
    if have_systemd; then
        if [ "$DRY_RUN" -eq 1 ]; then
            log "dry run: would stop and disable $_unit"
        else
            systemctl_maybe disable --now "$_unit"
            log "stopped and disabled $_unit (if present)"
        fi
    fi
done

if have_systemd; then
    for _unit in $UNITS; do
        remove_file "$UNIT_DIR/$_unit"
    done
    if [ "$DRY_RUN" -eq 0 ]; then
        run systemctl daemon-reload >/dev/null 2>&1 || true
        for _unit in $UNITS; do
            run systemctl reset-failed "$_unit" >/dev/null 2>&1 || true
        done
        log "reloaded the systemd manager configuration"
    fi
fi

remove_file "$MAIN_DROPIN_DIR/10-astermon-hub-paths.conf"
if [ -d "$MAIN_DROPIN_DIR" ] && [ "$DRY_RUN" -eq 0 ]; then
    run rmdir "$MAIN_DROPIN_DIR" 2>/dev/null || true
fi
remove_tree "$RUNTIME_DIR"

# ---------------------------------------------------------------------------
# Remove the binaries and runtime files (never touch /usr/local/bin/opencode)
# ---------------------------------------------------------------------------
remove_file "$BIN_PATH"
remove_file "$BIN_PATH.new"
remove_file "$BIN_PATH.bak"
remove_file "$BIN_PATH.prev"
for _bak in "$BIN_PATH".bak.* "$BIN_PATH".prev.*; do
    if [ -e "$_bak" ] || [ -L "$_bak" ]; then
        remove_file "$_bak"
    fi
done
remove_tree "$LIB_DIR"
remove_tree "$NODE_OPT_DIR"
remove_file "$NODE_BIN_PATH"
remove_file "$NODE_BIN_PATH.new"
remove_file "$NODE_BIN_PATH.bak"
remove_file "$NODE_BIN_PATH.prev"
remove_file "$NODE_SUDOERS_FILE"

# ---------------------------------------------------------------------------
# Optional: delete configuration and data
# ---------------------------------------------------------------------------
if [ "$PURGE" -eq 1 ]; then
    clear_anchor_attrs
    for _path in "$CONFIG_DIR" "$DATA_DIR" "$NODE_CONFIG_DIR" "$NODE_DATA_DIR" "$AGENT_DATA_DIR" "$ANCHOR_LOG_DIR"; do
        if is_purgeable_path "$_path"; then
            remove_tree "$_path"
        else
            warn "refusing to purge unsafe path '$_path' -- remove it manually if intended"
        fi
    done
fi

# ---------------------------------------------------------------------------
# Optional: remove service accounts
# ---------------------------------------------------------------------------
if [ "$REMOVE_USER" -eq 1 ]; then
    for _user in $SERVICE_ACCOUNTS; do
        _has_user=0
        _has_group=0
        if id "$_user" >/dev/null 2>&1 || passwd_has_user "$_user"; then
            _has_user=1
        fi
        if group_has_name "$_user"; then
            _has_group=1
        fi
        if [ "$_has_user" -eq 0 ] && [ "$_has_group" -eq 0 ]; then
            continue
        fi

        _uid=$(id -u "$_user" 2>/dev/null || true)
        if [ "$DRY_RUN" -eq 1 ]; then
            log "dry run: would delete service account $_user (uid ${_uid:-unknown})"
            continue
        fi

        _acct_err=""
        if [ "$_has_user" -eq 1 ]; then
            if ! _u_err=$(run userdel "$_user" 2>&1); then
                _acct_err="userdel: ${_u_err:-exit non-zero}"
            fi
        fi
        if group_has_name "$_user"; then
            if ! _g_err=$(run groupdel "$_user" 2>&1); then
                if [ -n "$_acct_err" ]; then
                    _acct_err="$_acct_err; groupdel: ${_g_err:-exit non-zero}"
                else
                    _acct_err="groupdel: ${_g_err:-exit non-zero}"
                fi
            fi
        fi

        if passwd_has_user "$_user" || group_has_name "$_user"; then
            record_failure "FAILED to delete service account $_user${_acct_err:+ ($_acct_err)}"
        else
            log "deleted service account: $_user (was uid ${_uid:-unknown})"
        fi
    done
    if [ "$PURGE" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
        warn "data directories were preserved but their files keep the deleted numeric UID"
        warn "chown them to a recreated account (or a new owner) before re-installing"
    fi
fi

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------
printf '\n'
if [ "$DRY_RUN" -eq 1 ]; then
    log "dry run complete -- nothing was changed"
else
    log "Astermon uninstall complete"
fi
printf '  removed:  units (%s)\n' "$UNITS"
printf '            %s, %s, %s\n' "$BIN_PATH" "$LIB_DIR" "$NODE_OPT_DIR"
printf '  removed:  %s (runtime socket directory)\n' "$RUNTIME_DIR"
if [ "$PURGE" -eq 1 ]; then
    printf '  deleted:  %s\n' "$CONFIG_DIR" "$DATA_DIR" "$NODE_CONFIG_DIR" "$NODE_DATA_DIR" "$AGENT_DATA_DIR" "$ANCHOR_LOG_DIR"
else
    printf '  kept:     %s (configuration)\n' "$CONFIG_DIR"
    printf '            %s (database, secrets)\n' "$DATA_DIR"
    printf '            %s, %s, %s, %s (node/agent/anchor state)\n' "$NODE_CONFIG_DIR" "$NODE_DATA_DIR" "$AGENT_DATA_DIR" "$ANCHOR_LOG_DIR"
    if [ -n "$CUSTOM_CONFIG" ] && [ "${CUSTOM_CONFIG%/}" != "$CONFIG_DIR/astermon-hub.toml" ]; then
        printf '            %s (custom configuration referenced by astermon-hub.env)\n' "$CUSTOM_CONFIG"
    fi
    printf '\n  Re-install with the installer to reuse this data, or delete it\n'
    printf '  permanently by re-running this script with --purge.\n'
fi
if [ "$REMOVE_USER" -eq 1 ]; then
    if [ "$FAILURE_COUNT" -gt 0 ]; then
        printf '  service accounts: see failures below\n'
    else
        printf '  service accounts (%s) were deleted\n' "$SERVICE_ACCOUNTS"
    fi
else
    printf '  service accounts: kept (use --remove-user to delete them)\n'
fi
printf '\nDocumentation: https://github.com/%s/tree/main/docs\n' "$REPO_SLUG"
if [ "$FAILURE_COUNT" -gt 0 ]; then
    printf '\n[astermon] ERROR: uninstall completed with %s failure(s):%s\n' "$FAILURE_COUNT" "$FAILURES" >&2
    exit 1
fi
