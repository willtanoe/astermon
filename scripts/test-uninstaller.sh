#!/usr/bin/env bash
# Regression tests for installer/uninstall.sh in an isolated scratch directory.
# Never touches host paths, real systemd, or real user/group databases.
# Usage: scripts/test-uninstaller.sh [--uninstaller PATH]

set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
UNINSTALLER="$ROOT/installer/uninstall.sh"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --uninstaller)
            shift
            UNINSTALLER="$1"
            ;;
        *)
            echo "unknown option: $1" >&2
            exit 2
            ;;
    esac
    shift
done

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

cat >"$FAKE_BIN/chattr" <<'EOF'
#!/bin/sh
set -eu
printf 'chattr %s\n' "$*" >>"${FAKE_LOG:?}"
target=""
for a in "$@"; do
    case "$a" in
        -*|+*) ;;
        *) target="$a" ;;
    esac
done
if [ -n "$target" ] && [ -f "$target/.append_only" ]; then
    /bin/rm -f -- "$target/.append_only"
fi
exit 0
EOF
chmod +x "$FAKE_BIN/chattr"

cat >"$FAKE_BIN/rm" <<'EOF'
#!/bin/sh
set -eu
for a in "$@"; do
    case "$a" in
        -*) continue ;;
    esac
    if [ -e "$a/.append_only" ] || [ -f "$(dirname -- "$a")/.append_only" ]; then
        echo "rm: cannot remove '$a/anchors.jsonl': Operation not permitted" >&2
        exit 1
    fi
done
exec /bin/rm "$@"
EOF
chmod +x "$FAKE_BIN/rm"

cat >"$FAKE_BIN/userdel" <<'EOF'
#!/bin/sh
set -eu
u="${1:-}"
printf 'userdel %s\n' "$*" >>"${FAKE_LOG:?}"
if [ "${FAKE_USERDEL_FAIL_USER:-}" = "$u" ]; then
    echo "userdel: user '$u' is currently used by process 99999" >&2
    exit 8
fi
if [ "${FAKE_USERDEL_STALE_USER:-}" = "$u" ]; then
    # Simulate userdel exiting 0 while entry remains in /etc/passwd.
    exit 0
fi
if [ -f "${FAKE_PASSWD:-}" ]; then
    grep -v "^${u}:" "$FAKE_PASSWD" >"${FAKE_PASSWD}.tmp" || true
    mv "${FAKE_PASSWD}.tmp" "$FAKE_PASSWD"
fi
exit 0
EOF
chmod +x "$FAKE_BIN/userdel"

cat >"$FAKE_BIN/groupdel" <<'EOF'
#!/bin/sh
set -eu
g="${1:-}"
printf 'groupdel %s\n' "$*" >>"${FAKE_LOG:?}"
if [ "${FAKE_GROUPDEL_STALE_GROUP:-}" = "$g" ]; then
    exit 0
fi
if [ -f "${FAKE_GROUP:-}" ]; then
    grep -v "^${g}:" "$FAKE_GROUP" >"${FAKE_GROUP}.tmp" || true
    mv "${FAKE_GROUP}.tmp" "$FAKE_GROUP"
fi
exit 0
EOF
chmod +x "$FAKE_BIN/groupdel"

cat >"$FAKE_BIN/id" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "-u" ] && [ "$#" -eq 1 ]; then
    echo 0
    exit 0
fi
if [ "${1:-}" = "-u" ] && [ -n "${2:-}" ]; then
    if [ -f "${FAKE_PASSWD:-}" ] && grep -q "^${2}:" "$FAKE_PASSWD"; then
        echo 999
        exit 0
    fi
    exit 1
fi
if [ "$#" -eq 1 ]; then
    if [ -f "${FAKE_PASSWD:-}" ] && grep -q "^${1}:" "$FAKE_PASSWD"; then
        exit 0
    fi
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
        "$case_dir/var/log/astermon-anchor/.append_only" \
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

    cat >"$case_dir/etc/passwd" <<'EOF'
root:x:0:0:root:/root:/bin/bash
astermon-hub:x:996:994::/nonexistent:/usr/sbin/nologin
astermon-agent:x:995:993::/nonexistent:/usr/sbin/nologin
astermon-anchor:x:994:992::/nonexistent:/usr/sbin/nologin
astermon-node:x:993:991::/nonexistent:/usr/sbin/nologin
EOF
    cat >"$case_dir/etc/group" <<'EOF'
root:x:0:
astermon-hub:x:994:
astermon-agent:x:993:
astermon-anchor:x:992:
astermon-node:x:991:
EOF
    : >"$case_dir/fake.log"
}

run_uninstaller() {
    local case_dir="$1"
    shift
    env \
        PATH="$FAKE_BIN:$PATH" \
        FAKE_LOG="$case_dir/fake.log" \
        FAKE_PASSWD="$case_dir/etc/passwd" \
        FAKE_GROUP="$case_dir/etc/group" \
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
        ASTERMON_PASSWD_FILE="$case_dir/etc/passwd" \
        ASTERMON_GROUP_FILE="$case_dir/etc/group" \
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

# 1. --purge --dry-run leaves everything intact and mentions chattr step
c1="$WORK/dry-run"
setup_fixture "$c1"
run_uninstaller "$c1" --purge --dry-run >"$c1/out.log" 2>&1
assert_exists "$c1/usr/local/bin/astermon-hub"
assert_exists "$c1/etc/astermon-hub/astermon-hub.toml"
assert_exists "$c1/var/lib/astermon-hub/astermon-hub.db"
assert_exists "$c1/var/log/astermon-anchor/anchors.jsonl"
grep -q "chattr -R -a -i" "$c1/out.log" || {
    echo "FAIL: --purge --dry-run did not mention chattr step" >&2
    exit 1
}
if [ -s "$c1/fake.log" ]; then
    echo "FAIL: --dry-run invoked systemctl, chattr, or userdel" >&2
    exit 1
fi
echo "PASS: --purge --dry-run"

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

# 3. --purge with interactive PURGE confirmation clears append-only anchor dir and removes everything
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
grep -q "chattr -R -a -i -- $c2/var/log/astermon-anchor" "$c2/fake.log"
echo "PASS: --purge (interactive confirmation + append-only anchor dir)"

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

# 5. --purge --yes --remove-user removes everything including all 4 service accounts and groups
c4="$WORK/purge-yes-users"
setup_fixture "$c4"
run_uninstaller "$c4" --purge --yes --remove-user >"$c4/out.log" 2>&1
assert_missing "$c4/var/log/astermon-anchor"
assert_exists "$c4/usr/local/bin/opencode"
assert_exists "$c4/etc/unrelated.conf"
for acct in astermon-hub astermon-agent astermon-anchor astermon-node; do
    grep -q "^userdel $acct$" "$c4/fake.log" || {
        echo "FAIL: expected userdel $acct" >&2
        exit 1
    }
    if grep -q "^${acct}:" "$c4/etc/passwd" || grep -q "^${acct}:" "$c4/etc/group"; then
        echo "FAIL: account $acct still present in passwd/group" >&2
        exit 1
    fi
done
echo "PASS: --purge --yes --remove-user"

# 6. Stale userdel (exits 0 but leaves entry in /etc/passwd) must be detected, reported as FAILED, continue, and exit non-zero
c5="$WORK/stale-userdel"
setup_fixture "$c5"
if FAKE_USERDEL_STALE_USER="astermon-hub" run_uninstaller "$c5" --purge --yes --remove-user >"$c5/out.log" 2>&1; then
    echo "FAIL: expected non-zero exit when astermon-hub remains in passwd" >&2
    cat "$c5/out.log" >&2
    exit 1
fi
if grep -q "deleted service account: astermon-hub" "$c5/out.log"; then
    echo "FAIL: falsely reported astermon-hub as deleted while still in passwd" >&2
    exit 1
fi
grep -q "FAILED to delete service account astermon-hub" "$c5/out.log" || {
    echo "FAIL: missing FAILED message for astermon-hub" >&2
    cat "$c5/out.log" >&2
    exit 1
}
# Remaining accounts must still have been processed (did not abort halfway)
grep -q "deleted service account: astermon-node" "$c5/out.log" || {
    echo "FAIL: aborted halfway instead of continuing to remaining accounts" >&2
    exit 1
}
echo "PASS: stale userdel detected and reported without false success"

# 7. Failing userdel (exits non-zero with stderr) must report stderr, continue, and exit non-zero
c6="$WORK/fail-userdel"
setup_fixture "$c6"
if FAKE_USERDEL_FAIL_USER="astermon-agent" run_uninstaller "$c6" --purge --yes --remove-user >"$c6/out.log" 2>&1; then
    echo "FAIL: expected non-zero exit when userdel fails" >&2
    exit 1
fi
grep -q "FAILED to delete service account astermon-agent" "$c6/out.log"
grep -q "currently used by process 99999" "$c6/out.log"
grep -q "deleted service account: astermon-node" "$c6/out.log"
echo "PASS: failing userdel stderr reported without aborting halfway"
