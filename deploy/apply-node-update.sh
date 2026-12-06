#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="/opt/astermon-node"
STATE_DIR="/var/lib/astermon-node"
SERVICE_NAME="astermon-node"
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
if [[ ! -f "$PENDING_FILE" ]]; then
  echo "No pending update at $PENDING_FILE"
  exit 0
fi

json_str_field() {
  local key="$1"
  grep -oE "\"${key}\"[[:space:]]*:[[:space:]]*\"[^\"]+\"" "$PENDING_FILE" | head -n1 | sed -E 's/.*"([^"]+)"$/\1/'
}

json_num_field() {
  local key="$1"
  grep -oE "\"${key}\"[[:space:]]*:[[:space:]]*[0-9]+" "$PENDING_FILE" | head -n1 | grep -oE '[0-9]+$'
}

TARGET_VERSION="$(json_str_field version)"
STAGED_BIN="$(json_str_field staged_binary)"
ROLLBACK_SECS="$(json_num_field rollback_timeout_secs || true)"
if [[ -z "$ROLLBACK_SECS" ]]; then
  ROLLBACK_SECS=60
fi

if [[ -z "$TARGET_VERSION" || -z "$STAGED_BIN" ]]; then
  echo "ERROR: malformed $PENDING_FILE" >&2
  rm -f "$PENDING_FILE"
  exit 1
fi

if [[ -L "$STAGED_BIN" || ! -f "$STAGED_BIN" ]]; then
  echo "ERROR: staged binary $STAGED_BIN is missing or a symlink" >&2
  rm -f "$PENDING_FILE"
  exit 1
fi

case "$STAGED_BIN" in
  "$STATE_DIR"/*) ;;
  *)
    echo "ERROR: staged binary $STAGED_BIN is outside $STATE_DIR" >&2
    rm -f "$PENDING_FILE"
    exit 1
    ;;
esac

REPORTED_VER="$("$STAGED_BIN" --version 2>/dev/null | awk '{print $NF}' | sed 's/^v//')"
if [[ "$REPORTED_VER" != "$TARGET_VERSION" ]]; then
  echo "ERROR: staged binary version '$REPORTED_VER' != expected '$TARGET_VERSION'" >&2
  rm -f "$PENDING_FILE"
  exit 1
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
  chmod 0755 "$PREV_TMP"
  mv -f "$PREV_TMP" "$PREV_BIN"
fi

cp -f "$STAGED_BIN" "$NEW_TMP"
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
