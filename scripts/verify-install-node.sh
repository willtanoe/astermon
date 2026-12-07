#!/usr/bin/env bash
set -euo pipefail

HUB_BIN="./target/release/astermon"
TARBALL=""
SHA256SUMS=""
PORT="18799"

usage() {
  cat <<'EOF'
Usage: verify-install-node.sh --tarball <PATH> [--hub-bin <PATH>] [--sha256sums <PATH>] [--port <PORT>]

Exercises deploy/install-node.sh end-to-end against a local hub binary:
  1. Valid tarball + SHA256SUMS + custom non-existent --unit-dir
  2. Tampered tarball (1 byte modified) against original SHA256SUMS: asserts
     non-zero exit, exact checksum mismatch message, and zero installed files.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --hub-bin)
      HUB_BIN="${2:?missing value for --hub-bin}"
      shift 2
      ;;
    --tarball)
      TARBALL="${2:?missing value for --tarball}"
      shift 2
      ;;
    --sha256sums)
      SHA256SUMS="${2:?missing value for --sha256sums}"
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

if [[ -z "$TARBALL" || ! -f "$TARBALL" ]]; then
  echo "ERROR: --tarball is required and must exist" >&2
  exit 2
fi
test -x "$HUB_BIN"

run_as_root() {
  if [[ $EUID -eq 0 ]]; then
    "$@"
  else
    sudo -n "$@"
  fi
}

TMP_BASE="${TMPDIR:-/tmp}"
TMP_BASE="${TMP_BASE%/}"
work=$(mktemp -d "${TMP_BASE}/astermon-verify-install-node.XXXXXX")
SENTINEL="${work}/.astermon-verify-install-node"
: > "$SENTINEL"

is_safe_work_dir() {
  local dir="${1:-}"
  [[ -n "$dir" ]] || return 1
  [[ "$dir" == /* ]] || return 1
  [[ "$dir" == "$TMP_BASE/"* ]] || return 1
  [[ "$(basename -- "$dir")" == astermon-verify-install-node.* ]] || return 1
  [[ -f "$dir/.astermon-verify-install-node" ]] || return 1
  return 0
}

hub_pid=""
cleanup() {
  local orig_rc=$?
  set +e
  if [[ -n "$hub_pid" ]]; then
    kill "$hub_pid" 2>/dev/null || true
    wait "$hub_pid" 2>/dev/null || true
  fi
  if [[ -n "${work:-}" && -d "$work" ]]; then
    if ! is_safe_work_dir "$work"; then
      echo "ERROR: refusing to remove unsafe work dir: '$work'" >&2
      exit 1
    fi
    if ! run_as_root rm -rf "$work"; then
      echo "WARN: cleanup failed to remove $work (original exit=$orig_rc)" >&2
      if [[ "$orig_rc" -eq 0 ]]; then
        exit 1
      fi
    fi
  fi
  exit "$orig_rc"
}
trap cleanup EXIT

mkdir -p "$work/hub-data"
cat > "$work/astermon.toml" <<EOF
bind = "127.0.0.1:${PORT}"
data_dir = "$work/hub-data"
log_level = "warn"
EOF

ASTERMON_CONFIG="$work/astermon.toml" "$HUB_BIN" serve >"$work/hub.log" 2>&1 &
hub_pid=$!

healthy=no
for _ in $(seq 1 40); do
  if curl -fsS --max-time 2 "http://127.0.0.1:${PORT}/healthz" >/dev/null 2>&1; then
    healthy=yes
    break
  fi
  sleep 0.25
done
if [[ "$healthy" != yes ]]; then
  echo "ERROR: hub failed to become healthy on port ${PORT}" >&2
  cat "$work/hub.log" >&2
  exit 1
fi

printf '%s\n' 'DryRun-Smoke-Passw0rd-1!' | \
  ASTERMON_CONFIG="$work/astermon.toml" "$HUB_BIN" user create-admin dryadmin --password-stdin >/dev/null
curl -fsS -c "$work/ck" -H 'Content-Type: application/json' \
  -d '{"username":"dryadmin","password":"DryRun-Smoke-Passw0rd-1!"}' \
  "http://127.0.0.1:${PORT}/api/auth/login" > "$work/login.json"
csrf=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["csrfToken"])' < "$work/login.json")
tok=$(curl -fsS -b "$work/ck" -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' \
  -d '{"label":"ci-install-node"}' "http://127.0.0.1:${PORT}/api/ops/enrollment-tokens" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')

tb_base=$(basename -- "$TARBALL")
if [[ -z "$SHA256SUMS" ]]; then
  SHA256SUMS="$work/SHA256SUMS"
  (cd "$(dirname -- "$TARBALL")" && sha256sum "$tb_base") > "$SHA256SUMS"
fi
want_sha=$(grep -E "[[:space:]]\*?${tb_base//./\\.}$" "$SHA256SUMS" | awk '{print $1; exit}')
test -n "$want_sha"

printf '%s\n' "$tok" | run_as_root bash deploy/install-node.sh \
  --hub-url "http://127.0.0.1:${PORT}" \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --token-stdin \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"

"$work/opt/astermon-node" --version
test -f "$work/etc/policy.toml"
test -f "$work/var/identity.json"
test -f "$work/unit/astermon-node.service"
test ! -f "$work/opt/apply-node-update.sh"
test ! -f "$work/unit/astermon-node-update.path"
test ! -f "$work/unit/astermon-node-update.service"

# Enable self-update on the already-enrolled node without --token or --hub-url
id_sha_before=$(sha256sum "$work/var/identity.json" | awk '{print $1}')
run_as_root bash deploy/install-node.sh \
  --enable-self-update-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"
id_sha_after=$(sha256sum "$work/var/identity.json" | awk '{print $1}')
test "$id_sha_before" = "$id_sha_after"
test -x "$work/opt/apply-node-update.sh"
test -f "$work/unit/astermon-node-update.path"
test -f "$work/unit/astermon-node-update.service"
grep -qE '^[[:space:]]*allow_self_update[[:space:]]*=[[:space:]]*true$' "$work/etc/policy.toml"
grep -q 'NoNewPrivileges=yes' "$work/unit/astermon-node-update.service"
grep -q 'ProtectSystem=strict' "$work/unit/astermon-node-update.service"
grep -q 'IPAddressDeny=any' "$work/unit/astermon-node-update.service"

# Idempotent second run on an already-enabled node
run_as_root bash deploy/install-node.sh \
  --enable-self-update-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"
id_sha_third=$(sha256sum "$work/var/identity.json" | awk '{print $1}')
test "$id_sha_before" = "$id_sha_third"
test "$(grep -cE '^[[:space:]]*allow_self_update[[:space:]]*=' "$work/etc/policy.toml")" -eq 1

# Upgrade mode (--upgrade-only) with fake systemctl harness
mkdir -p "$work/fake-bin"
cat > "$work/fake-bin/systemctl" <<'FAKECTL'
#!/usr/bin/env bash
set -euo pipefail
log_file="${FAKE_SYSTEMCTL_LOG:?}"
printf '%s\n' "$*" >> "$log_file"
if [[ "${1:-}" == "is-active" && "${FAKE_SYSTEMCTL_FAIL_ACTIVE:-0}" == "1" ]]; then
  exit 3
fi
exit 0
FAKECTL
chmod 0755 "$work/fake-bin/systemctl"
: > "$work/fake-systemctl.log"

policy_sha_before=$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')
bin_sha_before=$(sha256sum "$work/opt/astermon-node" | awk '{print $1}')

# First --upgrade-only run (must preserve identity.json and policy.toml, create .prev, restart and check active)
run_as_root env PATH="$work/fake-bin:$PATH" FAKE_SYSTEMCTL_LOG="$work/fake-systemctl.log" \
  bash deploy/install-node.sh \
  --upgrade-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"

test "$(sha256sum "$work/var/identity.json" | awk '{print $1}')" = "$id_sha_before"
test "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')" = "$policy_sha_before"
test -x "$work/opt/astermon-node.prev"
test "$(sha256sum "$work/opt/astermon-node.prev" | awk '{print $1}')" = "$bin_sha_before"
grep -q 'restart astermon-node.service' "$work/fake-systemctl.log"
grep -q 'is-active --quiet astermon-node.service' "$work/fake-systemctl.log"

# Second --upgrade-only run (idempotent)
run_as_root env PATH="$work/fake-bin:$PATH" FAKE_SYSTEMCTL_LOG="$work/fake-systemctl.log" \
  bash deploy/install-node.sh \
  --upgrade-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"
test "$(sha256sum "$work/var/identity.json" | awk '{print $1}')" = "$id_sha_before"
test "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')" = "$policy_sha_before"

# Simulated failure in --upgrade-only -> automatic rollback from .prev
printf '#!/bin/sh\necho "previous-fake-node"\n' > "$work/prev-marker"
run_as_root cp "$work/prev-marker" "$work/opt/astermon-node"
run_as_root chmod 0755 "$work/opt/astermon-node"
prev_marker_sha=$(sha256sum "$work/opt/astermon-node" | awk '{print $1}')
: > "$work/fake-systemctl.log"
set +e
rb_err=$(run_as_root env PATH="$work/fake-bin:$PATH" FAKE_SYSTEMCTL_LOG="$work/fake-systemctl.log" FAKE_SYSTEMCTL_FAIL_ACTIVE=1 \
  bash deploy/install-node.sh \
  --upgrade-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit" 2>&1)
rb_rc=$?
set -e
test "$rb_rc" -ne 0
printf '%s\n' "$rb_err" | grep -q 'rolling back'
test "$(sha256sum "$work/opt/astermon-node" | awk '{print $1}')" = "$prev_marker_sha"
# Restore real binary for remaining checks
run_as_root cp "$work/opt/astermon-node.prev" "$work/opt/astermon-node" 2>/dev/null || true
test "$(sha256sum "$work/var/identity.json" | awk '{print $1}')" = "$id_sha_before"
test "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')" = "$policy_sha_before"

# Negative control: flip one byte of the tarball, verify against original SHA256SUMS
nodes_before=$(curl -fsS -b "$work/ck" "http://127.0.0.1:${PORT}/api/ops/nodes" | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("items", [])))')
mkdir -p "$work/tampered"
cp "$TARBALL" "$work/tampered/$tb_base"
cp "$SHA256SUMS" "$work/tampered/SHA256SUMS"
python3 - "$work/tampered/$tb_base" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
data = bytearray(p.read_bytes())
idx = len(data) // 2
data[idx] ^= 0x01
p.write_bytes(bytes(data))
PY

set +e
bad_err=$(printf '%s\n' "$tok" | run_as_root bash deploy/install-node.sh \
  --hub-url "http://127.0.0.1:${PORT}" \
  --tarball "$work/tampered/$tb_base" \
  --token-stdin \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/bad-opt" \
  --config-dir "$work/bad-etc" \
  --state-dir "$work/bad-var" \
  --unit-dir "$work/bad-unit" 2>&1)
bad_rc=$?
set -e

echo "tampered_exit_code=$bad_rc"
echo "tampered_output: $bad_err"
if [[ "$bad_rc" -eq 0 ]]; then
  echo "ERROR: install-node.sh must fail on tampered tarball" >&2
  exit 1
fi
if ! printf '%s\n' "$bad_err" | grep -Eq 'Checksum verification failed for .* \(expected .*, got .*\)'; then
  echo "ERROR: unexpected tampered tarball error message: $bad_err" >&2
  exit 1
fi
test ! -e "$work/bad-opt"
test ! -e "$work/bad-etc"
test ! -e "$work/bad-var"
test ! -e "$work/bad-unit"
nodes_after=$(curl -fsS -b "$work/ck" "http://127.0.0.1:${PORT}/api/ops/nodes" | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("items", [])))')
test "$nodes_before" = "$nodes_after"
echo "hub_nodes_unchanged: before=$nodes_before after=$nodes_after"

tok_fp=$(curl -fsS -b "$work/ck" -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' \
  -d '{"label":"ci-bad-fp"}' "http://127.0.0.1:${PORT}/api/ops/enrollment-tokens" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
wrong_fp="sha256:0000000000000000000000000000000000000000000000000000000000000000"
set +e
fp_err=$(printf '%s\n' "$tok_fp" | run_as_root bash deploy/install-node.sh \
  --hub-url "http://127.0.0.1:${PORT}" \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --hub-fingerprint "$wrong_fp" \
  --token-stdin \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/fp-opt" \
  --config-dir "$work/fp-etc" \
  --state-dir "$work/fp-var" \
  --unit-dir "$work/fp-unit" 2>&1)
fp_rc=$?
set -e
echo "bad_fingerprint_exit_code=$fp_rc"
if [[ "$fp_rc" -eq 0 ]]; then
  echo "ERROR: install-node.sh must fail on mismatched --hub-fingerprint" >&2
  exit 1
fi
if ! printf '%s\n' "$fp_err" | grep -q 'fingerprint mismatch'; then
  echo "ERROR: unexpected fingerprint mismatch output: $fp_err" >&2
  exit 1
fi
test ! -e "$work/fp-opt"
test ! -e "$work/fp-etc"
test ! -e "$work/fp-var"
test ! -e "$work/fp-unit"

# Negative control: tampered tarball in --upgrade-only must fail with exact checksum message
set +e
up_tamper=$(run_as_root bash deploy/install-node.sh \
  --upgrade-only \
  --tarball "$work/tampered/$tb_base" \
  --skip-service \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit" 2>&1)
up_tamper_rc=$?
set -e
test "$up_tamper_rc" -ne 0
printf '%s\n' "$up_tamper" | grep -Eq 'Checksum verification failed for .* \(expected .*, got .*\)'

echo "install-node.sh verified on $tb_base + --enable-self-update-only + --upgrade-only + tampered 1-byte + mismatched fingerprint failure paths"
