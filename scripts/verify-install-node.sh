#!/usr/bin/env bash
set -Eeuo pipefail

on_err() {
  local rc=$?
  if [[ $- == *e* ]]; then
    echo "ERROR: verify-install-node.sh failed at line $LINENO (exit=$rc): $BASH_COMMAND" >&2
  fi
}
trap on_err ERR

HUB_BIN="./target/release/astermon-hub"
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
  echo "ERROR: --tarball is required and must exist (got '$TARBALL')" >&2
  exit 2
fi
if [[ ! -x "$HUB_BIN" ]]; then
  echo "ERROR: --hub-bin is not executable: '$HUB_BIN'" >&2
  exit 2
fi

fail_assert() {
  echo "ASSERTION FAILED: $1 (expected: $2, observed: $3)" >&2
  exit 1
}

assert_eq() {
  local desc="$1" expected="$2" actual="$3"
  if [[ "$actual" != "$expected" ]]; then
    fail_assert "$desc" "'$expected'" "'$actual'"
  fi
}

assert_ne() {
  local desc="$1" not_expected="$2" actual="$3"
  if [[ "$actual" == "$not_expected" ]]; then
    fail_assert "$desc" "not '$not_expected'" "'$actual'"
  fi
}

assert_file() {
  local desc="$1" path="$2"
  if [[ ! -f "$path" ]]; then
    local listing=""
    listing=$(ls -la "$(dirname -- "$path")" 2>&1 || true)
    fail_assert "$desc" "regular file at $path" "missing (dir listing: $listing)"
  fi
}

assert_exec() {
  local desc="$1" path="$2"
  if [[ ! -x "$path" ]]; then
    local listing=""
    listing=$(ls -la "$(dirname -- "$path")" 2>&1 || true)
    fail_assert "$desc" "executable file at $path" "missing or not executable (dir listing: $listing)"
  fi
}

assert_not_exists() {
  local desc="$1" path="$2"
  if [[ -e "$path" ]]; then
    fail_assert "$desc" "path not to exist ($path)" "exists ($(ls -ld "$path" 2>&1 || true))"
  fi
}

assert_grep() {
  local desc="$1" pattern="$2" file="$3"
  if ! grep -qE -- "$pattern" "$file"; then
    fail_assert "$desc" "match /$pattern/ in $file" "$(cat "$file" 2>&1 || echo '<unreadable>')"
  fi
}

assert_str_grep() {
  local desc="$1" pattern="$2" text="$3"
  if ! printf '%s\n' "$text" | grep -qE -- "$pattern"; then
    fail_assert "$desc" "output matching /$pattern/" "$text"
  fi
}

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
cat > "$work/astermon-hub.toml" <<EOF
bind = "127.0.0.1:${PORT}"
data_dir = "$work/hub-data"
log_level = "warn"
EOF

ASTERMON_CONFIG="$work/astermon-hub.toml" "$HUB_BIN" serve >"$work/hub.log" 2>&1 &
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
  ASTERMON_CONFIG="$work/astermon-hub.toml" "$HUB_BIN" user create-admin dryadmin --password-stdin >/dev/null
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
assert_ne "checksum entry for $tb_base in $SHA256SUMS" "" "$want_sha"

INSTALL_SCRIPT="$work/install-node.sh"
if ! tar -xzf "$TARBALL" -O --wildcards '*/install-node.sh' > "$INSTALL_SCRIPT" || [[ ! -s "$INSTALL_SCRIPT" ]]; then
  fail_assert "extract install-node.sh from tarball $TARBALL" "non-empty */install-node.sh" "$(tar -tzf "$TARBALL" 2>&1 || true)"
fi
chmod 0755 "$INSTALL_SCRIPT"

printf '%s\n' "$tok" | run_as_root bash "$INSTALL_SCRIPT" \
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
assert_file "policy.toml created on initial install" "$work/etc/policy.toml"
assert_file "identity.json created on initial install" "$work/var/identity.json"
assert_file "astermon-node.service created on initial install" "$work/unit/astermon-node.service"
assert_not_exists "apply-node-update.sh absent without --enable-self-update" "$work/opt/apply-node-update.sh"
assert_not_exists "astermon-node-update.path absent without --enable-self-update" "$work/unit/astermon-node-update.path"
assert_not_exists "astermon-node-update.service absent without --enable-self-update" "$work/unit/astermon-node-update.service"

# Enable self-update on the already-enrolled node without --token or --hub-url
id_sha_before=$(sha256sum "$work/var/identity.json" | awk '{print $1}')
run_as_root bash "$INSTALL_SCRIPT" \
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
assert_eq "identity.json preserved after --enable-self-update-only" "$id_sha_before" "$id_sha_after"
assert_exec "apply-node-update.sh installed and executable" "$work/opt/apply-node-update.sh"
assert_file "astermon-node-update.path installed" "$work/unit/astermon-node-update.path"
assert_file "astermon-node-update.service installed" "$work/unit/astermon-node-update.service"
assert_grep "allow_self_update = true in policy.toml" '^[[:space:]]*allow_self_update[[:space:]]*=[[:space:]]*true$' "$work/etc/policy.toml"
assert_grep "NoNewPrivileges=yes in update service" 'NoNewPrivileges=yes' "$work/unit/astermon-node-update.service"
assert_grep "ProtectSystem=strict in update service" 'ProtectSystem=strict' "$work/unit/astermon-node-update.service"
assert_grep "IPAddressDeny=any in update service" 'IPAddressDeny=any' "$work/unit/astermon-node-update.service"

# Idempotent second run on an already-enabled node
run_as_root bash "$INSTALL_SCRIPT" \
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
assert_eq "identity.json preserved on idempotent --enable-self-update-only" "$id_sha_before" "$id_sha_third"
allow_self_update_count=$(grep -cE '^[[:space:]]*allow_self_update[[:space:]]*=' "$work/etc/policy.toml")
assert_eq "single allow_self_update entry in policy.toml" "1" "$allow_self_update_count"

# Upgrade mode (--upgrade-only) with fake systemctl harness
mkdir -p "$work/fake-bin"
cat > "$work/fake-bin/systemctl" <<'FAKECTL'
#!/usr/bin/env bash
set -Eeuo pipefail

on_err() {
  local rc=$?
  if [[ $- == *e* ]]; then
    echo "ERROR: verify-install-node.sh failed at line $LINENO (exit=$rc): $BASH_COMMAND" >&2
  fi
}
trap on_err ERR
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
  bash "$INSTALL_SCRIPT" \
  --upgrade-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"

assert_eq "identity.json preserved after --upgrade-only" "$id_sha_before" "$(sha256sum "$work/var/identity.json" | awk '{print $1}')"
assert_eq "policy.toml preserved after --upgrade-only" "$policy_sha_before" "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')"
assert_exec "astermon-node.prev backup created" "$work/opt/astermon-node.prev"
assert_eq "astermon-node.prev matches previous binary" "$bin_sha_before" "$(sha256sum "$work/opt/astermon-node.prev" | awk '{print $1}')"
assert_grep "systemctl restarted astermon-node.service" 'restart astermon-node.service' "$work/fake-systemctl.log"
assert_grep "systemctl checked is-active astermon-node.service" 'is-active --quiet astermon-node.service' "$work/fake-systemctl.log"

# Second --upgrade-only run (idempotent)
run_as_root env PATH="$work/fake-bin:$PATH" FAKE_SYSTEMCTL_LOG="$work/fake-systemctl.log" \
  bash "$INSTALL_SCRIPT" \
  --upgrade-only \
  --tarball "$TARBALL" \
  --sha256 "$want_sha" \
  --user "$(id -un)" \
  --install-dir "$work/opt" \
  --config-dir "$work/etc" \
  --state-dir "$work/var" \
  --unit-dir "$work/unit"
assert_eq "identity.json preserved on idempotent --upgrade-only" "$id_sha_before" "$(sha256sum "$work/var/identity.json" | awk '{print $1}')"
assert_eq "policy.toml preserved on idempotent --upgrade-only" "$policy_sha_before" "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')"

# Simulated failure in --upgrade-only -> automatic rollback from .prev
printf '#!/bin/sh\necho "previous-fake-node"\n' > "$work/prev-marker"
run_as_root cp "$work/prev-marker" "$work/opt/astermon-node"
run_as_root chmod 0755 "$work/opt/astermon-node"
prev_marker_sha=$(sha256sum "$work/opt/astermon-node" | awk '{print $1}')
: > "$work/fake-systemctl.log"
set +e
rb_err=$(run_as_root env PATH="$work/fake-bin:$PATH" FAKE_SYSTEMCTL_LOG="$work/fake-systemctl.log" FAKE_SYSTEMCTL_FAIL_ACTIVE=1 \
  bash "$INSTALL_SCRIPT" \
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
assert_ne "--upgrade-only must fail when systemctl is-active fails" "0" "$rb_rc"
assert_str_grep "--upgrade-only rollback message" 'rolling back' "$rb_err"
assert_eq "astermon-node rolled back to previous binary" "$prev_marker_sha" "$(sha256sum "$work/opt/astermon-node" | awk '{print $1}')"
# Restore real binary for remaining checks
run_as_root cp "$work/opt/astermon-node.prev" "$work/opt/astermon-node" 2>/dev/null || true
assert_eq "identity.json preserved after rollback" "$id_sha_before" "$(sha256sum "$work/var/identity.json" | awk '{print $1}')"
assert_eq "policy.toml preserved after rollback" "$policy_sha_before" "$(sha256sum "$work/etc/policy.toml" | awk '{print $1}')"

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
bad_err=$(printf '%s\n' "$tok" | run_as_root bash "$INSTALL_SCRIPT" \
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
assert_ne "tampered tarball exit code" "0" "$bad_rc"
assert_str_grep "tampered tarball checksum message" 'Checksum verification failed for .* \(expected .*, got .*\)' "$bad_err"
assert_not_exists "bad-opt not created on tampered tarball" "$work/bad-opt"
assert_not_exists "bad-etc not created on tampered tarball" "$work/bad-etc"
assert_not_exists "bad-var not created on tampered tarball" "$work/bad-var"
assert_not_exists "bad-unit not created on tampered tarball" "$work/bad-unit"
nodes_after=$(curl -fsS -b "$work/ck" "http://127.0.0.1:${PORT}/api/ops/nodes" | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("items", [])))')
assert_eq "hub nodes count unchanged after tampered tarball" "$nodes_before" "$nodes_after"
echo "hub_nodes_unchanged: before=$nodes_before after=$nodes_after"

tok_fp=$(curl -fsS -b "$work/ck" -H "X-CSRF-Token: $csrf" -H 'Content-Type: application/json' \
  -d '{"label":"ci-bad-fp"}' "http://127.0.0.1:${PORT}/api/ops/enrollment-tokens" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
wrong_fp="sha256:0000000000000000000000000000000000000000000000000000000000000000"
set +e
fp_err=$(printf '%s\n' "$tok_fp" | run_as_root bash "$INSTALL_SCRIPT" \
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
assert_ne "mismatched --hub-fingerprint exit code" "0" "$fp_rc"
assert_str_grep "mismatched --hub-fingerprint message" 'fingerprint mismatch' "$fp_err"
assert_not_exists "fp-opt not created on mismatched fingerprint" "$work/fp-opt"
assert_not_exists "fp-etc not created on mismatched fingerprint" "$work/fp-etc"
assert_not_exists "fp-var not created on mismatched fingerprint" "$work/fp-var"
assert_not_exists "fp-unit not created on mismatched fingerprint" "$work/fp-unit"

# Negative control: tampered tarball in --upgrade-only must fail with exact checksum message
set +e
up_tamper=$(run_as_root bash "$INSTALL_SCRIPT" \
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
assert_ne "--upgrade-only tampered tarball exit code" "0" "$up_tamper_rc"
assert_str_grep "--upgrade-only tampered tarball checksum message" 'Checksum verification failed for .* \(expected .*, got .*\)' "$up_tamper"

echo "install-node.sh verified on $tb_base + --enable-self-update-only + --upgrade-only + tampered 1-byte + mismatched fingerprint failure paths"
