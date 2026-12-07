#!/usr/bin/env bash
# Regression tests for installer/uninstall.sh in an isolated scratch directory.
# Never touches host paths or real systemd; uses fake systemctl/userdel/id.

set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
UNINSTALLER="$ROOT/installer/uninstall.sh"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/astermon-uninstall-test.XXXXXX")
cleanup() { rm -rf -- "$WORK"; }
trap cleanup EXIT

FAKE_BIN="$WORK/bin"
mkdir -p "$FAKE_BIN"

cat >"$FAKE_BIN/systemctl" <<'EOF'
#!/bin/sh
printf 'systemctl %s\n' "$*" >>"${FAKE_LOG:?}"
exit 0
EOF
chmod +x "$FAKE_BIN/systemctl"

cat >"$FAKE_BIN/userdel" <<'EOF'
#!/bin/sh
printf 'userdel %s\n' "$*" >>"${FAKE_LOG:?}"
exit 0
EOF
chmod +x "$FAKE_BIN/userdel"

cat >"$FAKE_BIN/id" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "-u" ] && [ "$#" -eq 1 ]; then
    echo 0
    exit 0
fi
if [ "${1:-}" = "-u" ] && [ -n "${2:-}" ]; then
    echo 999
    exit 0
fi
if [ "$#" -eq 1 ]; then
    case "$1" in
        astermon|astermon-hub|astermon-agent|astermon-anchor|astermon-node)
            exit 0
            ;;
    esac
fi
exit 1
EOF
chmod +x "$FAKE_BIN/id"

setup_fixture() {
    local case_dir="$1"
    rm -rf -- "$case_dir"
    mkdir -p \
        "$case_dir/etc/astermon-hub" \
        "$case_dir/etc/astermon-node" \
        "$case_dir/etc/sudoers.d" \
        "$case_dir/var/lib/astermon-hub" \
        "$case_dir/var/lib/astermon-node" \
        "$case_dir/var/lib/astermon-agent" \
        "$case_dir/var/log/astermon-anchor" \
        "$case_dir/opt/astermon-node" \
        "$case_dir/usr/local/bin" \
        "$case_dir/usr/local/lib/astermon-hub" \
        "$case_dir/etc/systemd/system/astermon-hub.service.d" \
        "$case_dir/run/astermon-hub" \
        "$case_dir/run/systemd/system"

    touch \
        "$case_dir/etc/astermon-hub/astermon-hub.toml" \
        "$case_dir/etc/astermon-hub/astermon-hub.env" \
        "$case_dir/etc/astermon-node/policy.toml" \
        "$case_dir/etc/sudoers.d/astermon-node" \
        "$case_dir/etc/unrelated.conf" \
        "$case_dir/var/lib/astermon-hub/astermon-hub.db" \
        "$case_dir/var/lib/astermon-node/identity.json" \
        "$case_dir/var/lib/astermon-agent/auth.json" \
        "$case_dir/var/log/astermon-anchor/anchors.jsonl" \
        "$case_dir/opt/astermon-node/astermon-node" \
        "$case_dir/opt/astermon-node/astermon-node.prev" \
        "$case_dir/opt/astermon-node/apply-node-update.sh" \
        "$case_dir/usr/local/bin/astermon-hub" \
        "$case_dir/usr/local/bin/astermon-hub.new" \
        "$case_dir/usr/local/bin/astermon-hub.bak" \
        "$case_dir/usr/local/bin/astermon-hub.prev" \
        "$case_dir/usr/local/bin/astermon-hub.bak.123" \
        "$case_dir/usr/local/bin/astermon-node" \
        "$case_dir/usr/local/bin/opencode" \
        "$case_dir/usr/local/lib/astermon-hub/astermon-hub-0.10.3" \
        "$case_dir/etc/systemd/system/astermon-hub.service" \
        "$case_dir/etc/systemd/system/astermon-hub-backup.service" \
        "$case_dir/etc/systemd/system/astermon-hub-backup.timer" \
        "$case_dir/etc/systemd/system/astermon-opencode-sidecar.service" \
        "$case_dir/etc/systemd/system/astermon-node.service" \
        "$case_dir/etc/systemd/system/astermon-node-update.path" \
        "$case_dir/etc/systemd/system/astermon-node-update.service" \
        "$case_dir/etc/systemd/system/astermon-hub.service.d/10-astermon-hub-paths.conf" \
        "$case_dir/run/astermon-hub/worker.sock"
    : >"$case_dir/fake.log"
}

run_uninstaller() {
    local case_dir="$1"
    shift
    env \
        PATH="$FAKE_BIN:$PATH" \
        FAKE_LOG="$case_dir/fake.log" \
        ASTERMON_DEFAULT_DATA_DIR="$case_dir/var/lib/astermon-hub" \
        ASTERMON_CONFIG_DIR="$case_dir/etc/astermon-hub" \
        ASTERMON_ENV_FILE="$case_dir/etc/astermon-hub/astermon-hub.env" \
        ASTERMON_BIN_PATH="$case_dir/usr/local/bin/astermon-hub" \
        ASTERMON_LIB_DIR="$case_dir/usr/local/lib/astermon-hub" \
        ASTERMON_UNIT_DIR="$case_dir/etc/systemd/system" \
        ASTERMON_RUNTIME_DIR="$case_dir/run/astermon-hub" \
        ASTERMON_MAIN_DROPIN_DIR="$case_dir/etc/systemd/system/astermon-hub.service.d" \
        ASTERMON_SYSTEMD_RUN_DIR="$case_dir/run/systemd/system" \
        ASTERMON_NODE_OPT_DIR="$case_dir/opt/astermon-node" \
        ASTERMON_NODE_BIN_PATH="$case_dir/usr/local/bin/astermon-node" \
        ASTERMON_NODE_CONFIG_DIR="$case_dir/etc/astermon-node" \
        ASTERMON_NODE_DATA_DIR="$case_dir/var/lib/astermon-node" \
        ASTERMON_NODE_SUDOERS_FILE="$case_dir/etc/sudoers.d/astermon-node" \
        ASTERMON_AGENT_DATA_DIR="$case_dir/var/lib/astermon-agent" \
        ASTERMON_ANCHOR_LOG_DIR="$case_dir/var/log/astermon-anchor" \
        sh "$UNINSTALLER" "$@"
}

assert_exists() {
    if [ ! -e "$1" ]; then
        echo "FAIL: expected path to exist: $1" >&2
        exit 1
    fi
}

assert_missing() {
    if [ -e "$1" ] || [ -L "$1" ]; then
        echo "FAIL: expected path to be removed: $1" >&2
        exit 1
    fi
}

# 1. --dry-run leaves everything intact
c1="$WORK/dry-run"
setup_fixture "$c1"
run_uninstaller "$c1" --dry-run >/dev/null
assert_exists "$c1/usr/local/bin/astermon-hub"
assert_exists "$c1/etc/astermon-hub/astermon-hub.toml"
assert_exists "$c1/var/lib/astermon-hub/astermon-hub.db"
assert_exists "$c1/etc/systemd/system/astermon-hub.service"
assert_exists "$c1/etc/systemd/system/astermon-opencode-sidecar.service"
assert_exists "$c1/opt/astermon-node/astermon-node"
assert_exists "$c1/usr/local/bin/opencode"
if [ -s "$c1/fake.log" ]; then
    echo "FAIL: --dry-run invoked systemctl or userdel" >&2
    exit 1
fi
echo "PASS: --dry-run"

# 2. Default (non-destructive) removes units, binaries, .bak/.prev, /opt/astermon-node, sudoers, runtime; keeps data & opencode
c_def="$WORK/default"
setup_fixture "$c_def"
run_uninstaller "$c_def" >/dev/null 2>&1
for f in \
    "$c_def/usr/local/bin/astermon-hub" \
    "$c_def/usr/local/bin/astermon-hub.new" \
    "$c_def/usr/local/bin/astermon-hub.bak" \
    "$c_def/usr/local/bin/astermon-hub.prev" \
    "$c_def/usr/local/bin/astermon-hub.bak.123" \
    "$c_def/usr/local/lib/astermon-hub" \
    "$c_def/opt/astermon-node" \
    "$c_def/usr/local/bin/astermon-node" \
    "$c_def/etc/sudoers.d/astermon-node" \
    "$c_def/run/astermon-hub" \
    "$c_def/etc/systemd/system/astermon-hub.service" \
    "$c_def/etc/systemd/system/astermon-hub-backup.service" \
    "$c_def/etc/systemd/system/astermon-hub-backup.timer" \
    "$c_def/etc/systemd/system/astermon-opencode-sidecar.service" \
    "$c_def/etc/systemd/system/astermon-node.service" \
    "$c_def/etc/systemd/system/astermon-node-update.path" \
    "$c_def/etc/systemd/system/astermon-node-update.service"
do
    assert_missing "$f"
done
for d in \
    "$c_def/etc/astermon-hub/astermon-hub.toml" \
    "$c_def/etc/astermon-node/policy.toml" \
    "$c_def/var/lib/astermon-hub/astermon-hub.db" \
    "$c_def/var/lib/astermon-node/identity.json" \
    "$c_def/var/lib/astermon-agent/auth.json" \
    "$c_def/var/log/astermon-anchor/anchors.jsonl" \
    "$c_def/usr/local/bin/opencode" \
    "$c_def/etc/unrelated.conf"
do
    assert_exists "$d"
done
if grep -q "^userdel " "$c_def/fake.log"; then
    echo "FAIL: default uninstall should not delete service accounts" >&2
    exit 1
fi
echo "PASS: default non-destructive uninstall"

# 3. --purge with interactive PURGE confirmation (regression for STORAGE_DIR unbound variable)
c2="$WORK/purge-confirm"
setup_fixture "$c2"
if ! printf 'PURGE\n' | run_uninstaller "$c2" --purge >"$c2/out.log" 2>&1; then
    echo "FAIL: --purge with PURGE confirmation failed:" >&2
    cat "$c2/out.log" >&2
    exit 1
fi
for p in \
    "$c2/usr/local/bin/astermon-hub" \
    "$c2/etc/astermon-hub" \
    "$c2/etc/astermon-node" \
    "$c2/var/lib/astermon-hub" \
    "$c2/var/lib/astermon-node" \
    "$c2/var/lib/astermon-agent" \
    "$c2/var/log/astermon-anchor" \
    "$c2/etc/systemd/system/astermon-hub.service" \
    "$c2/etc/systemd/system/astermon-opencode-sidecar.service" \
    "$c2/etc/systemd/system/astermon-node.service"
do
    assert_missing "$p"
done
assert_exists "$c2/usr/local/bin/opencode"
assert_exists "$c2/etc/unrelated.conf"
grep -q "systemctl disable --now astermon-hub.service" "$c2/fake.log"
grep -q "systemctl disable --now astermon-opencode-sidecar.service" "$c2/fake.log"
grep -q "systemctl disable --now astermon-node.service" "$c2/fake.log"
echo "PASS: --purge (interactive confirmation)"

# 4. --purge with wrong confirmation aborts without deleting
c3="$WORK/purge-abort"
setup_fixture "$c3"
if printf 'nope\n' | run_uninstaller "$c3" --purge >"$c3/out.log" 2>&1; then
    echo "FAIL: --purge should have aborted on wrong confirmation" >&2
    exit 1
fi
assert_exists "$c3/usr/local/bin/astermon-hub"
assert_exists "$c3/etc/astermon-hub/astermon-hub.toml"
assert_exists "$c3/var/lib/astermon-hub/astermon-hub.db"
echo "PASS: --purge (abort on mismatch)"

# 5. --purge --yes --remove-user removes everything including all 4 service accounts, keeps opencode
c4="$WORK/purge-yes-users"
setup_fixture "$c4"
run_uninstaller "$c4" --purge --yes --remove-user >/dev/null 2>&1
assert_missing "$c4/usr/local/bin/astermon-hub"
assert_missing "$c4/etc/astermon-hub"
assert_missing "$c4/var/lib/astermon-hub"
assert_missing "$c4/var/lib/astermon-agent"
assert_missing "$c4/var/log/astermon-anchor"
assert_missing "$c4/var/lib/astermon-node"
assert_exists "$c4/usr/local/bin/opencode"
assert_exists "$c4/etc/unrelated.conf"
for acct in astermon-hub astermon-agent astermon-anchor astermon-node; do
    grep -q "^userdel $acct$" "$c4/fake.log" || {
        echo "FAIL: expected userdel $acct" >&2
        exit 1
    }
done
echo "PASS: --purge --yes --remove-user"
