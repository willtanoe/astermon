#!/usr/bin/env bash
set -euo pipefail

HUB_URL=""
HUB_FINGERPRINT=""
TOKEN="${ASTERMON_ENROLL_TOKEN:-}"
TOKEN_FILE=""
TOKEN_STDIN=0
TARBALL=""
EXPECTED_SHA256=""
SKIP_CHECKSUM=0
SKIP_SERVICE=0
ENABLE_SELF_UPDATE=0
ENABLE_SELF_UPDATE_ONLY=0
UPGRADE_ONLY=0
NODE_USER="astermon-node"
INSTALL_DIR="/opt/astermon-node"
CONFIG_DIR="/etc/astermon-node"
STATE_DIR="/var/lib/astermon-node"
UNIT_DIR="/etc/systemd/system"
SERVICE_NAME="astermon-node"

usage() {
  cat <<'EOF'
Usage: install-node.sh --hub-url <URL> --tarball <PATH> [--token-stdin | --token-file <PATH> | --token <TOKEN>] [--sha256 <HEX>] [--hub-fingerprint <SHA256>] [--enable-self-update] [--skip-checksum] [--skip-service]
                       [--user <USER>] [--install-dir <DIR>] [--config-dir <DIR>] [--state-dir <DIR>]
                       [--unit-dir <DIR>] [--service-name <NAME>]
       install-node.sh --enable-self-update-only --tarball <PATH> [--sha256 <HEX>] [--skip-checksum] [--skip-service]
                       [--user <USER>] [--install-dir <DIR>] [--config-dir <DIR>] [--state-dir <DIR>]
                       [--unit-dir <DIR>] [--service-name <NAME>]
       install-node.sh --upgrade-only --tarball <PATH> [--sha256 <HEX>] [--enable-self-update] [--skip-checksum] [--skip-service]
                       [--user <USER>] [--install-dir <DIR>] [--config-dir <DIR>] [--state-dir <DIR>]
                       [--unit-dir <DIR>] [--service-name <NAME>]

Installs astermon-node as an unprivileged user (default: astermon-node), writes default
policy.toml if absent, enrolls with the hub, and enables the systemd service.
With --enable-self-update-only on an already-enrolled node, preserves identity.json,
installs only the root update helper and systemd update units, sets allow_self_update = true,
and restarts the node service without requiring a new enrollment token.
With --upgrade-only on an already-enrolled node, preserves identity.json and policy.toml,
atomically upgrades the binary with a .prev backup, restarts the service, and rolls back on failure.
Prefer --token-stdin or --token-file over --token (which exposes the token in ps/history).
Never prints the enrollment token.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --hub-url)
      HUB_URL="${2:?missing value for --hub-url}"
      shift 2
      ;;
    --hub-fingerprint)
      HUB_FINGERPRINT="${2:?missing value for --hub-fingerprint}"
      shift 2
      ;;
    --token)
      TOKEN="${2:?missing value for --token}"
      shift 2
      ;;
    --token-file)
      TOKEN_FILE="${2:?missing value for --token-file}"
      shift 2
      ;;
    --token-stdin)
      TOKEN_STDIN=1
      shift
      ;;
    --tarball)
      TARBALL="${2:?missing value for --tarball}"
      shift 2
      ;;
    --sha256)
      EXPECTED_SHA256="${2:?missing value for --sha256}"
      shift 2
      ;;
    --skip-checksum)
      SKIP_CHECKSUM=1
      shift
      ;;
    --skip-service)
      SKIP_SERVICE=1
      shift
      ;;
    --enable-self-update)
      ENABLE_SELF_UPDATE=1
      shift
      ;;
    --enable-self-update-only)
      ENABLE_SELF_UPDATE=1
      ENABLE_SELF_UPDATE_ONLY=1
      shift
      ;;
    --upgrade-only)
      UPGRADE_ONLY=1
      shift
      ;;
    --user)
      NODE_USER="${2:?missing value for --user}"
      shift 2
      ;;
    --install-dir)
      INSTALL_DIR="${2:?missing value for --install-dir}"
      shift 2
      ;;
    --config-dir)
      CONFIG_DIR="${2:?missing value for --config-dir}"
      shift 2
      ;;
    --state-dir)
      STATE_DIR="${2:?missing value for --state-dir}"
      shift 2
      ;;
    --unit-dir)
      UNIT_DIR="${2:?missing value for --unit-dir}"
      shift 2
      ;;
    --service-name)
      SERVICE_NAME="${2:?missing value for --service-name}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ -z "$TARBALL" ]]; then
  echo "--tarball is required" >&2
  usage >&2
  exit 2
fi

if [[ ! -f "$TARBALL" ]]; then
  echo "Tarball not found: $TARBALL" >&2
  exit 1
fi

if [[ "$TOKEN_STDIN" -eq 1 ]]; then
  IFS= read -r TOKEN || true
  TOKEN="${TOKEN%$'\r'}"
fi

if [[ "$ENABLE_SELF_UPDATE_ONLY" -eq 0 && "$UPGRADE_ONLY" -eq 0 && ! -f "$STATE_DIR/identity.json" ]]; then
  if [[ -z "$HUB_URL" ]]; then
    echo "--hub-url is required for initial enrollment" >&2
    usage >&2
    exit 2
  fi
  if [[ -z "$TOKEN" && -z "$TOKEN_FILE" ]]; then
    echo "Provide --token-stdin, --token-file, --token, or ASTERMON_ENROLL_TOKEN" >&2
    exit 2
  fi
fi

if [[ "$SKIP_CHECKSUM" -eq 0 ]]; then
  ACTUAL_SHA256="$(sha256sum "$TARBALL" | awk '{print tolower($1)}')"
  TARBALL_BASE="$(basename -- "$TARBALL")"
  TARBALL_DIR="$(dirname -- "$TARBALL")"
  if [[ -n "$EXPECTED_SHA256" ]]; then
    WANT_SHA256="$(printf '%s' "$EXPECTED_SHA256" | tr '[:upper:]' '[:lower:]')"
  elif [[ -f "${TARBALL}.sha256" ]]; then
    WANT_SHA256="$(awk '{print tolower($1); exit}' "${TARBALL}.sha256")"
  elif [[ -f "${TARBALL_DIR}/SHA256SUMS" ]] && grep -Eq "[[:space:]]\*?${TARBALL_BASE//./\\.}$" "${TARBALL_DIR}/SHA256SUMS"; then
    WANT_SHA256="$(grep -E "[[:space:]]\*?${TARBALL_BASE//./\\.}$" "${TARBALL_DIR}/SHA256SUMS" | awk '{print tolower($1); exit}')"
  else
    echo "Checksum verification failed: missing ${TARBALL}.sha256 or SHA256SUMS (or pass --sha256 <HEX>)" >&2
    exit 1
  fi
  if [[ -z "$WANT_SHA256" || "$ACTUAL_SHA256" != "$WANT_SHA256" ]]; then
    echo "Checksum verification failed for $TARBALL (expected ${WANT_SHA256:-empty}, got $ACTUAL_SHA256)" >&2
    exit 1
  fi
  echo "Verified SHA-256 checksum for $TARBALL_BASE"
fi

if [[ $EUID -ne 0 ]]; then
  echo "install-node.sh must run as root" >&2
  exit 1
fi

if ! id -u "$NODE_USER" >/dev/null 2>&1; then
  useradd --system --no-create-home --home-dir "$STATE_DIR" --shell /usr/sbin/nologin "$NODE_USER"
fi

TMP_DIR="$(mktemp -d)"
chmod 0755 "$TMP_DIR"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

tar -xzf "$TARBALL" -C "$TMP_DIR"
SRC_DIR="$(find "$TMP_DIR" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [[ -z "$SRC_DIR" ]]; then
  SRC_DIR="$TMP_DIR"
fi

if [[ $ENABLE_SELF_UPDATE -eq 1 ]]; then
  for req_file in apply-node-update.sh astermon-node-update.path astermon-node-update.service; do
    if [[ ! -f "$SRC_DIR/$req_file" ]]; then
      echo "ERROR: self-update requested (--enable-self-update / --enable-self-update-only) but required file '$req_file' is missing from tarball ($TARBALL)" >&2
      exit 1
    fi
  done
fi

if [[ -z "$HUB_FINGERPRINT" && "$HUB_URL" == http://* ]]; then
  echo "WARNING: enrolling over plaintext http:// without --hub-fingerprint; hub public key will be trusted on first use (TOFU)." >&2
fi

STATE_DIR_CREATED=0
if [[ ! -d "$STATE_DIR" ]]; then
  STATE_DIR_CREATED=1
fi
install -d -m 0700 -o "$NODE_USER" -g "$NODE_USER" "$STATE_DIR"

if [[ $UPGRADE_ONLY -eq 1 ]]; then
  if [[ ! -f "$STATE_DIR/identity.json" ]]; then
    echo "--upgrade-only requires an already-enrolled node at $STATE_DIR/identity.json" >&2
    exit 1
  fi
  echo "Existing identity found at $STATE_DIR/identity.json; upgrading binary without re-enrollment"
elif [[ $ENABLE_SELF_UPDATE_ONLY -eq 1 ]]; then
  if [[ ! -f "$STATE_DIR/identity.json" ]]; then
    echo "--enable-self-update-only requires an already-enrolled node at $STATE_DIR/identity.json" >&2
    exit 1
  fi
  echo "Existing identity found at $STATE_DIR/identity.json; enabling self-update without re-enrollment"
elif [[ ! -f "$STATE_DIR/identity.json" ]]; then
  TOK_TMP="$STATE_DIR/.enroll.tok"
  umask 077
  if [[ -n "$TOKEN_FILE" ]]; then
    cp "$TOKEN_FILE" "$TOK_TMP"
  else
    printf '%s' "$TOKEN" >"$TOK_TMP"
  fi
  chown "$NODE_USER:$NODE_USER" "$TOK_TMP"
  chmod 0600 "$TOK_TMP"
  enroll_cmd="$(printf '%q' "$SRC_DIR/astermon-node") enroll --hub-url $(printf '%q' "$HUB_URL") --token-file $(printf '%q' "$TOK_TMP") --state-dir $(printf '%q' "$STATE_DIR")"
  if [[ -n "$HUB_FINGERPRINT" ]]; then
    enroll_cmd+=" --hub-fingerprint $(printf '%q' "$HUB_FINGERPRINT")"
  fi
  if ! su -s /bin/sh "$NODE_USER" -c "$enroll_cmd"; then
    shred -u "$TOK_TMP" 2>/dev/null || rm -f "$TOK_TMP"
    if [[ $STATE_DIR_CREATED -eq 1 ]]; then
      rm -rf "$STATE_DIR"
    fi
    exit 1
  fi
  shred -u "$TOK_TMP" 2>/dev/null || rm -f "$TOK_TMP"
else
  echo "Existing identity found at $STATE_DIR/identity.json; skipping re-enrollment"
fi

if [[ $UPGRADE_ONLY -eq 1 ]]; then
  install -d -m 0755 "$INSTALL_DIR"
  if [[ -f "$INSTALL_DIR/astermon-node" ]]; then
    cp -p "$INSTALL_DIR/astermon-node" "$INSTALL_DIR/astermon-node.prev"
  fi
  BIN_TMP="$INSTALL_DIR/.astermon-node.new.$$"
  install -m 0755 "$SRC_DIR/astermon-node" "$BIN_TMP"
  mv -f "$BIN_TMP" "$INSTALL_DIR/astermon-node"
elif [[ $ENABLE_SELF_UPDATE_ONLY -eq 0 ]]; then
  install -d -m 0755 "$INSTALL_DIR"
  install -m 0755 "$SRC_DIR/astermon-node" "$INSTALL_DIR/astermon-node"
else
  install -d -m 0755 "$INSTALL_DIR"
fi

install -d -m 0755 "$CONFIG_DIR"
if [[ ! -f "$CONFIG_DIR/policy.toml" ]]; then
  install -m 0644 "$SRC_DIR/policy.toml.example" "$CONFIG_DIR/policy.toml"
fi
if [[ $ENABLE_SELF_UPDATE -eq 1 ]]; then
  if grep -qE '^[[:space:]]*allow_self_update[[:space:]]*=' "$CONFIG_DIR/policy.toml"; then
    sed -i -E 's|^[[:space:]]*allow_self_update[[:space:]]*=.*|allow_self_update = true|' "$CONFIG_DIR/policy.toml"
  else
    printf '\nallow_self_update = true\n' >>"$CONFIG_DIR/policy.toml"
  fi
fi

install -d -m 0755 "$UNIT_DIR"
UNIT_DST="$UNIT_DIR/${SERVICE_NAME}.service"
if [[ $ENABLE_SELF_UPDATE_ONLY -eq 0 && $UPGRADE_ONLY -eq 0 ]]; then
  if [[ "$NODE_USER" == "astermon-node" && "$INSTALL_DIR" == "/opt/astermon-node" && "$CONFIG_DIR" == "/etc/astermon-node" && "$STATE_DIR" == "/var/lib/astermon-node" && "$SERVICE_NAME" == "astermon-node" ]]; then
    install -m 0644 "$SRC_DIR/astermon-node.service" "$UNIT_DST"
  else
    sed \
      -e "s|^User=astermon-node$|User=${NODE_USER}|" \
      -e "s|^Group=astermon-node$|Group=${NODE_USER}|" \
      -e "s|/opt/astermon-node|${INSTALL_DIR}|g" \
      -e "s|/etc/astermon-node|${CONFIG_DIR}|g" \
      -e "s|/var/lib/astermon-node|${STATE_DIR}|g" \
      -e "s|^StateDirectory=astermon-node$|StateDirectory=${SERVICE_NAME}|" \
      -e "s|^SyslogIdentifier=astermon-node$|SyslogIdentifier=${SERVICE_NAME}|" \
      "$SRC_DIR/astermon-node.service" >"$UNIT_DST"
    chmod 0644 "$UNIT_DST"
  fi
fi

if [[ $ENABLE_SELF_UPDATE -eq 1 ]]; then
  if [[ -f "$SRC_DIR/apply-node-update.sh" ]]; then
    install -m 0755 "$SRC_DIR/apply-node-update.sh" "$INSTALL_DIR/apply-node-update.sh"
  fi
  if [[ -f "$SRC_DIR/astermon-node-update.path" && -f "$SRC_DIR/astermon-node-update.service" ]]; then
    sed -e "s|/var/lib/astermon-node|${STATE_DIR}|g" \
      "$SRC_DIR/astermon-node-update.path" >"$UNIT_DIR/${SERVICE_NAME}-update.path"
    chmod 0644 "$UNIT_DIR/${SERVICE_NAME}-update.path"
    sed \
      -e "s|/opt/astermon-node|${INSTALL_DIR}|g" \
      -e "s|/var/lib/astermon-node|${STATE_DIR}|g" \
      -e "s|/etc/astermon-node|${CONFIG_DIR}|g" \
      -e "s|--service-name astermon-node|--service-name ${SERVICE_NAME}|g" \
      -e "s|--node-user astermon-node|--node-user ${NODE_USER}|g" \
      -e "s|astermon-node.service|${SERVICE_NAME}.service|g" \
      "$SRC_DIR/astermon-node-update.service" >"$UNIT_DIR/${SERVICE_NAME}-update.service"
    chmod 0644 "$UNIT_DIR/${SERVICE_NAME}-update.service"
  fi
fi

if [[ $SKIP_SERVICE -eq 0 ]]; then
  systemctl daemon-reload
  if [[ $UPGRADE_ONLY -eq 0 ]]; then
    systemctl enable --now "${SERVICE_NAME}.service"
  fi
  rollback_upgrade() {
    if [[ $UPGRADE_ONLY -eq 1 && -f "$INSTALL_DIR/astermon-node.prev" ]]; then
      echo "Upgrade health check failed; rolling back to $INSTALL_DIR/astermon-node.prev" >&2
      mv -f "$INSTALL_DIR/astermon-node.prev" "$INSTALL_DIR/astermon-node"
      systemctl restart "${SERVICE_NAME}.service" || true
    fi
  }
  if ! systemctl restart "${SERVICE_NAME}.service"; then
    rollback_upgrade
    exit 1
  fi
  if [[ $UPGRADE_ONLY -eq 1 ]]; then
    if ! systemctl is-active --quiet "${SERVICE_NAME}.service" || ! "$INSTALL_DIR/astermon-node" --version >/dev/null 2>&1; then
      rollback_upgrade
      exit 1
    fi
  fi
  if [[ $ENABLE_SELF_UPDATE -eq 1 && -f "$UNIT_DIR/${SERVICE_NAME}-update.path" ]]; then
    systemctl enable --now "${SERVICE_NAME}-update.path"
  fi
fi

echo "${SERVICE_NAME} installed successfully"
