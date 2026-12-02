#!/usr/bin/env bash
set -euo pipefail

HUB_URL=""
TOKEN="${ASTERMON_ENROLL_TOKEN:-}"
TOKEN_FILE=""
TARBALL=""
SKIP_SERVICE=0

usage() {
  cat <<'EOF'
Usage: install-node.sh --hub-url <URL> --tarball <PATH> [--token <TOKEN> | --token-file <PATH>] [--skip-service]

Installs astermon-node as an unprivileged user (astermon-node), writes default
/etc/astermon-node/policy.toml if absent, enrolls with the hub, and enables
astermon-node.service. Never prints the enrollment token.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --hub-url)
      HUB_URL="${2:?missing value for --hub-url}"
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
    --tarball)
      TARBALL="${2:?missing value for --tarball}"
      shift 2
      ;;
    --skip-service)
      SKIP_SERVICE=1
      shift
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

if [[ $EUID -ne 0 ]]; then
  echo "install-node.sh must run as root" >&2
  exit 1
fi

if [[ -z "$HUB_URL" || -z "$TARBALL" ]]; then
  echo "--hub-url and --tarball are required" >&2
  usage >&2
  exit 2
fi

if [[ ! -f "$TARBALL" ]]; then
  echo "Tarball not found: $TARBALL" >&2
  exit 1
fi

if [[ -z "$TOKEN" && -z "$TOKEN_FILE" ]]; then
  echo "Provide --token, --token-file, or ASTERMON_ENROLL_TOKEN" >&2
  exit 2
fi

if ! id -u astermon-node >/dev/null 2>&1; then
  useradd --system --no-create-home --home-dir /var/lib/astermon-node --shell /usr/sbin/nologin astermon-node
fi

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

tar -xzf "$TARBALL" -C "$TMP_DIR"
SRC_DIR="$(find "$TMP_DIR" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
if [[ -z "$SRC_DIR" ]]; then
  SRC_DIR="$TMP_DIR"
fi

install -d -m 0755 /opt/astermon-node
install -m 0755 "$SRC_DIR/astermon-node" /opt/astermon-node/astermon-node

install -d -m 0755 /etc/astermon-node
if [[ ! -f /etc/astermon-node/policy.toml ]]; then
  install -m 0644 "$SRC_DIR/policy.toml.example" /etc/astermon-node/policy.toml
fi

install -d -m 0700 -o astermon-node -g astermon-node /var/lib/astermon-node

if [[ ! -f /var/lib/astermon-node/identity.json ]]; then
  TOK_TMP="/var/lib/astermon-node/.enroll.tok"
  umask 077
  if [[ -n "$TOKEN_FILE" ]]; then
    cp "$TOKEN_FILE" "$TOK_TMP"
  else
    printf '%s' "$TOKEN" >"$TOK_TMP"
  fi
  chown astermon-node:astermon-node "$TOK_TMP"
  chmod 0600 "$TOK_TMP"
  su -s /bin/sh astermon-node -c "/opt/astermon-node/astermon-node enroll --hub-url $(printf '%q' "$HUB_URL") --token-file $(printf '%q' "$TOK_TMP") --state-dir /var/lib/astermon-node"
  shred -u "$TOK_TMP" 2>/dev/null || rm -f "$TOK_TMP"
else
  echo "Existing identity found at /var/lib/astermon-node/identity.json; skipping re-enrollment"
fi

install -m 0644 "$SRC_DIR/astermon-node.service" /etc/systemd/system/astermon-node.service
if [[ $SKIP_SERVICE -eq 0 ]]; then
  systemctl daemon-reload
  systemctl enable --now astermon-node.service
  systemctl restart astermon-node.service
fi

echo "astermon-node installed successfully"
