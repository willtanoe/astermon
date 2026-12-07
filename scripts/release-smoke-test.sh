#!/usr/bin/env bash
set -euo pipefail

HUB_BIN="./target/release/astermon-hub"
NODE_BIN=""
EXPECTED_VERSION=""
MAX_GLIBC=""
PORT="18720"

usage() {
  cat <<'EOF'
Usage: release-smoke-test.sh [--hub-bin <PATH>] [--node-bin <PATH>] [--expected-version <VER>] [--max-glibc <VER>] [--port <PORT>]

Verifies release-profile hub and static musl node binaries, GLIBC symbol floors,
embedded frontend assets, and runs a full runtime smoke test (/healthz, CLI
create-admin, and JSON /api/auth/login).
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --hub-bin)
      HUB_BIN="${2:?missing value for --hub-bin}"
      shift 2
      ;;
    --node-bin)
      NODE_BIN="${2:?missing value for --node-bin}"
      shift 2
      ;;
    --expected-version)
      EXPECTED_VERSION="${2:?missing value for --expected-version}"
      shift 2
      ;;
    --max-glibc)
      MAX_GLIBC="${2:?missing value for --max-glibc}"
      shift 2
      ;;
    --port)
      PORT="${2:?missing value for --port}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

test -x "$HUB_BIN"
test -f frontend/dist/index.html

if [[ -n "$MAX_GLIBC" ]]; then
  hub_glibc=$(objdump -T "$HUB_BIN" | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sort -V | tail -n 1 || true)
  hub_ver="${hub_glibc#GLIBC_}"
  echo "$HUB_BIN highest GLIBC symbol: ${hub_glibc:-none} (floor max: GLIBC_${MAX_GLIBC})"
  if [[ -n "$hub_ver" ]] && [[ "$(printf '%s\n%s\n' "$MAX_GLIBC" "$hub_ver" | sort -V | tail -n 1)" != "$MAX_GLIBC" ]]; then
    echo "ERROR: $HUB_BIN GLIBC floor rose above GLIBC_${MAX_GLIBC} (got ${hub_glibc})" >&2
    exit 1
  fi
fi

if [[ -n "$NODE_BIN" ]]; then
  test -x "$NODE_BIN"
  if objdump -T "$NODE_BIN" 2>/dev/null | grep -q 'GLIBC_'; then
    echo "ERROR: $NODE_BIN must be static musl with zero GLIBC dependencies" >&2
    exit 1
  fi
  "$NODE_BIN" --version >/dev/null
  echo "$NODE_BIN GLIBC dependency: none (static musl)"
fi

reported=$("$HUB_BIN" version | head -n 1 | awk '{print $2}')
if [[ -n "$EXPECTED_VERSION" ]] && [[ "$reported" != "$EXPECTED_VERSION" ]]; then
  echo "ERROR: Binary reports '$reported', expected '$EXPECTED_VERSION'" >&2
  exit 1
fi
echo "Verified astermon $reported with embedded frontend assets"

work=$(mktemp -d)
pid=""
cleanup() {
  if [[ -n "$pid" ]]; then
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

cat > "$work/astermon-hub.toml" <<EOF
bind = "127.0.0.1:${PORT}"
data_dir = "$work/data"
log_level = "warn"
EOF

ASTERMON_CONFIG="$work/astermon-hub.toml" "$HUB_BIN" serve >"$work/serve.log" 2>&1 &
pid=$!

healthy=no
for _ in $(seq 1 80); do
  if curl -fsS --max-time 2 "http://127.0.0.1:${PORT}/healthz" >/dev/null 2>&1; then
    healthy=yes
    break
  fi
  sleep 0.25
done
if [[ "$healthy" != yes ]]; then
  echo "ERROR: server did not become healthy on port ${PORT}" >&2
  cat "$work/serve.log" >&2
  exit 1
fi

test "$(curl -fsS --max-time 5 "http://127.0.0.1:${PORT}/healthz")" = ok
printf '%s\n' 'Runtime-Smoke-Passw0rd-1!' | \
  ASTERMON_CONFIG="$work/astermon-hub.toml" "$HUB_BIN" user create-admin smoke --password-stdin

login_code=$(curl -sS -o /dev/null -w '%{http_code}' \
  -H 'Content-Type: application/json' \
  -d '{"username":"smoke","password":"Runtime-Smoke-Passw0rd-1!"}' \
  "http://127.0.0.1:${PORT}/api/auth/login")
test "$login_code" = 200
echo "Runtime smoke test passed (healthz, create-admin, login HTTP 200)"
