#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="/opt/astermon-node"
STATE_DIR="/var/lib/astermon-node"
SERVICE_NAME="astermon-node"
NODE_USER="astermon-node"
SKIP_SYSTEMD=0
START_CMD=""
STOP_CMD=""
STATUS_CMD=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install-dir)
      INSTALL_DIR="${2:?missing value for --install-dir}"
      shift 2
      ;;
    --state-dir)
      STATE_DIR="${2:?missing value for --state-dir}"
      shift 2
      ;;
    --service-name)
      SERVICE_NAME="${2:?missing value for --service-name}"
      shift 2
      ;;
    --node-user)
      NODE_USER="${2:?missing value for --node-user}"
      shift 2
      ;;
    --skip-systemd)
      SKIP_SYSTEMD=1
      shift
      ;;
    --start-cmd)
      START_CMD="${2:?missing value for --start-cmd}"
      shift 2
      ;;
    --stop-cmd)
      STOP_CMD="${2:?missing value for --stop-cmd}"
      shift 2
      ;;
    --status-cmd)
      STATUS_CMD="${2:?missing value for --status-cmd}"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

PENDING_FILE="$STATE_DIR/pending-update.json"
if [[ ! -e "$PENDING_FILE" && ! -L "$PENDING_FILE" ]]; then
  echo "No pending update at $PENDING_FILE"
  exit 0
fi

EXPECTED_UID="$(id -u "$NODE_USER" 2>/dev/null || true)"
if [[ -z "$EXPECTED_UID" ]]; then
  echo "ERROR: node user '$NODE_USER' does not exist" >&2
  exit 1
fi

check_untrusted_file() {
  local path="$1"
  local label="$2"
  if [[ -L "$path" ]]; then
    echo "ERROR: $label ($path) must not be a symlink" >&2
    return 1
  fi
  if [[ ! -f "$path" ]]; then
    echo "ERROR: $label ($path) must be a regular file" >&2
    return 1
  fi
  local uid mode
  uid="$(stat -c '%u' "$path")"
  mode="$(stat -c '%a' "$path")"
  if [[ "$uid" != "$EXPECTED_UID" ]]; then
    echo "ERROR: $label ($path) owner uid $uid != expected $EXPECTED_UID ($NODE_USER)" >&2
    return 1
  fi
  # Refuse group-writable or world-writable permissions (bits 022)
  if (( (8#$mode & 8#022) != 0 )); then
    echo "ERROR: $label ($path) has unsafe writable mode $mode" >&2
    return 1
  fi
}

cleanup_pending_and_fail() {
  local msg="$1"
  echo "ERROR: $msg" >&2
  rm -f "$PENDING_FILE" 2>/dev/null || true
  exit 1
}

check_untrusted_file "$PENDING_FILE" "pending-update.json" || cleanup_pending_and_fail "untrusted pending-update.json"

PENDING_COPY="$(mktemp "/tmp/astermon-pending.XXXXXX")"
trap 'rm -f "$PENDING_COPY"' EXIT
cp -P --remove-destination "$PENDING_FILE" "$PENDING_COPY"
if [[ -L "$PENDING_COPY" || ! -f "$PENDING_COPY" ]]; then
  cleanup_pending_and_fail "pending-update.json copy check failed"
fi

json_str_field() {
  local key="$1"
  grep -oE "\"${key}\"[[:space:]]*:[[:space:]]*\"[^\"]+\"" "$PENDING_COPY" | head -n1 | sed -E 's/.*"([^"]+)"$/\1/'
}

json_num_field() {
  local key="$1"
  grep -oE "\"${key}\"[[:space:]]*:[[:space:]]*[0-9]+" "$PENDING_COPY" | head -n1 | grep -oE '[0-9]+$'
}

TARGET_VERSION="$(json_str_field version || true)"
STAGED_BIN="$(json_str_field staged_binary || true)"
BINARY_SHA256="$(json_str_field binary_sha256 || true)"
ROLLBACK_SECS="$(json_num_field rollback_timeout_secs || true)"
if [[ -z "$ROLLBACK_SECS" ]]; then
  ROLLBACK_SECS=60
fi

if [[ ! "$TARGET_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc[0-9]+)?$ ]]; then
  cleanup_pending_and_fail "invalid version in pending-update.json: '$TARGET_VERSION'"
fi
if [[ ! "$BINARY_SHA256" =~ ^[a-f0-9]{64}$ ]]; then
  cleanup_pending_and_fail "invalid binary_sha256 in pending-update.json"
fi
if [[ ! "$ROLLBACK_SECS" =~ ^[0-9]+$ ]] || (( ROLLBACK_SECS < 1 || ROLLBACK_SECS > 600 )); then
  cleanup_pending_and_fail "invalid rollback_timeout_secs: '$ROLLBACK_SECS'"
fi

EXPECTED_STAGED_DIR="$STATE_DIR/staged"
EXPECTED_STAGED_BIN="$EXPECTED_STAGED_DIR/astermon-node"
if [[ "$STAGED_BIN" != "$EXPECTED_STAGED_BIN" ]]; then
  cleanup_pending_and_fail "staged_binary '$STAGED_BIN' does not match expected '$EXPECTED_STAGED_BIN'"
fi
if [[ -L "$EXPECTED_STAGED_DIR" || ! -d "$EXPECTED_STAGED_DIR" ]]; then
  cleanup_pending_and_fail "staged directory $EXPECTED_STAGED_DIR must be a real directory"
fi
check_untrusted_file "$STAGED_BIN" "staged binary" || cleanup_pending_and_fail "untrusted staged binary"

# Copy without dereferencing into a root-owned private temporary path before any further checks
# or execution, eliminating TOCTOU races between validation and use.
WORK_DIR="$INSTALL_DIR/.update-work.$$"
rm -rf "$WORK_DIR"
install -d -m 0755 "$WORK_DIR"
if [[ $EUID -eq 0 ]]; then
  chown root:root "$WORK_DIR"
fi
COPIED_BIN="$WORK_DIR/astermon-node"
trap 'rm -f "$PENDING_COPY"; rm -rf "$WORK_DIR"' EXIT

cp -P "$STAGED_BIN" "$COPIED_BIN"
if [[ -L "$COPIED_BIN" || ! -f "$COPIED_BIN" ]]; then
  cleanup_pending_and_fail "staged binary became a symlink or non-regular file during copy"
fi
if [[ $EUID -eq 0 ]]; then
  chown root:root "$COPIED_BIN"
fi
chmod 0755 "$COPIED_BIN"

ACTUAL_BIN_SHA256="$(sha256sum "$COPIED_BIN" | awk '{print $1}')"
if [[ "$ACTUAL_BIN_SHA256" != "$BINARY_SHA256" ]]; then
  cleanup_pending_and_fail "copied binary sha256 mismatch (expected $BINARY_SHA256, got $ACTUAL_BIN_SHA256)"
fi

# Verify ELF magic bytes without executing anything as root
ELF_MAGIC="$(head -c 4 "$COPIED_BIN" | od -An -tx1 | tr -d ' \n')"
if [[ "$ELF_MAGIC" != "7f454c46" ]]; then
  cleanup_pending_and_fail "copied binary is not an ELF executable (magic=$ELF_MAGIC)"
fi

# Never execute the staged/copied binary as root; drop privileges to NODE_USER for --version.
if [[ "$(id -un)" == "$NODE_USER" ]]; then
  VER_OUT="$("$COPIED_BIN" --version 2>/dev/null || true)"
elif command -v runuser >/dev/null 2>&1; then
  VER_OUT="$(runuser -u "$NODE_USER" -- "$COPIED_BIN" --version 2>/dev/null || true)"
else
  VER_OUT="$(su -s /bin/sh "$NODE_USER" -c "$(printf '%q' "$COPIED_BIN") --version" 2>/dev/null || true)"
fi
REPORTED_VER="$(printf '%s\n' "$VER_OUT" | awk '{print $NF}' | sed 's/^v//')"
if [[ "$REPORTED_VER" != "$TARGET_VERSION" ]]; then
  cleanup_pending_and_fail "copied binary version '$REPORTED_VER' != expected '$TARGET_VERSION'"
fi

TARGET_BIN="$INSTALL_DIR/astermon-node"
PREV_BIN="$INSTALL_DIR/astermon-node.prev"
NEW_TMP="$INSTALL_DIR/astermon-node.new.$$"
PREV_TMP="$INSTALL_DIR/astermon-node.prev.tmp.$$"
HEALTHY_FILE="$STATE_DIR/healthy-version"

stop_service() {
  if [[ -n "$STOP_CMD" ]]; then
    bash -c "$STOP_CMD"
  elif [[ $SKIP_SYSTEMD -eq 0 ]]; then
    systemctl stop "${SERVICE_NAME}.service" || true
  fi
}

start_service() {
  if [[ -n "$START_CMD" ]]; then
    bash -c "$START_CMD"
  elif [[ $SKIP_SYSTEMD -eq 0 ]]; then
    systemctl start "${SERVICE_NAME}.service"
  fi
}

service_is_active() {
  if [[ -n "$STATUS_CMD" ]]; then
    bash -c "$STATUS_CMD" >/dev/null 2>&1
  elif [[ $SKIP_SYSTEMD -eq 0 ]]; then
    systemctl is-active --quiet "${SERVICE_NAME}.service"
  else
    return 0
  fi
}

rollback_to_prev() {
  local reason="$1"
  echo "ERROR: self-update to $TARGET_VERSION failed ($reason); rolling back to $PREV_BIN" >&2
  stop_service
  if [[ -f "$PREV_BIN" ]]; then
    cp -f "$PREV_BIN" "$NEW_TMP"
    if [[ $EUID -eq 0 ]]; then
      chown root:root "$NEW_TMP"
    fi
    chmod 0755 "$NEW_TMP"
    mv -f "$NEW_TMP" "$TARGET_BIN"
  fi
  rm -f "$PENDING_FILE"
  start_service || true
  echo "ROLLBACK_COMPLETE restored=$TARGET_BIN" >&2
  exit 1
}

rm -f "$HEALTHY_FILE"
stop_service

if [[ -f "$TARGET_BIN" ]]; then
  cp -f "$TARGET_BIN" "$PREV_TMP"
  if [[ $EUID -eq 0 ]]; then
    chown root:root "$PREV_TMP"
  fi
  chmod 0755 "$PREV_TMP"
  mv -f "$PREV_TMP" "$PREV_BIN"
fi

# Swap strictly from the verified root-owned COPIED_BIN (never from $STAGED_BIN).
cp -f "$COPIED_BIN" "$NEW_TMP"
if [[ $EUID -eq 0 ]]; then
  chown root:root "$NEW_TMP"
fi
chmod 0755 "$NEW_TMP"
mv -f "$NEW_TMP" "$TARGET_BIN"

rm -f "$PENDING_FILE" "$STAGED_BIN"

if ! start_service; then
  rollback_to_prev "service failed to start"
fi

deadline=$(( $(date +%s) + ROLLBACK_SECS ))
while [[ $(date +%s) -le $deadline ]]; do
  if ! service_is_active; then
    rollback_to_prev "service exited before becoming healthy"
  fi
  if [[ -f "$HEALTHY_FILE" ]]; then
    cur_healthy="$(tr -d '[:space:]' < "$HEALTHY_FILE" || true)"
    if [[ "$cur_healthy" == "$TARGET_VERSION" ]]; then
      echo "Self-update to $TARGET_VERSION succeeded and node authenticated healthy."
      exit 0
    fi
  fi
  sleep 1
done

rollback_to_prev "node did not reconnect and authenticate within ${ROLLBACK_SECS}s"
