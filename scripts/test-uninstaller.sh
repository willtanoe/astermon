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
        "$case_dir/etc/astermon" \
        "$case_dir/var/lib/astermon" \
        "$case_dir/usr/local/bin" \
        "$case_dir/usr/local/lib/astermon" \
        "$case_dir/etc/systemd/system/astermon.service.d" \
        "$case_dir/run/astermon" \
        "$case_dir/run/systemd/system"

    touch \
        "$case_dir/etc/astermon/astermon.toml" \
        "$case_dir/etc/astermon/astermon.env" \
        "$case_dir/var/lib/astermon/astermon.db" \
        "$case_dir/usr/local/bin/astermon" \
        "$case_dir/usr/local/bin/astermon.new" \
        "$case_dir/usr/local/lib/astermon/astermon-0.10.3" \
        "$case_dir/etc/systemd/system/astermon.service" \
        "$case_dir/etc/systemd/system/astermon-backup.service" \
        "$case_dir/etc/systemd/system/astermon-backup.timer" \
        "$case_dir/etc/systemd/system/astermon.service.d/10-astermon-paths.conf" \
        "$case_dir/run/astermon/worker.sock"
    : >"$case_dir/fake.log"
}

run_uninstaller() {
    local case_dir="$1"
    shift
    env \
        PATH="$FAKE_BIN:$PATH" \
        FAKE_LOG="$case_dir/fake.log" \
        ASTERMON_DEFAULT_DATA_DIR="$case_dir/var/lib/astermon" \
        ASTERMON_CONFIG_DIR="$case_dir/etc/astermon" \
        ASTERMON_ENV_FILE="$case_dir/etc/astermon/astermon.env" \
        ASTERMON_BIN_PATH="$case_dir/usr/local/bin/astermon" \
        ASTERMON_LIB_DIR="$case_dir/usr/local/lib/astermon" \
        ASTERMON_UNIT_DIR="$case_dir/etc/systemd/system" \
        ASTERMON_RUNTIME_DIR="$case_dir/run/astermon" \
        ASTERMON_MAIN_DROPIN_DIR="$case_dir/etc/systemd/system/astermon.service.d" \
        ASTERMON_SYSTEMD_RUN_DIR="$case_dir/run/systemd/system" \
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
assert_exists "$c1/usr/local/bin/astermon"
assert_exists "$c1/etc/astermon/astermon.toml"
assert_exists "$c1/var/lib/astermon/astermon.db"
assert_exists "$c1/etc/systemd/system/astermon.service"
if [ -s "$c1/fake.log" ]; then
    echo "FAIL: --dry-run invoked systemctl or userdel" >&2
    exit 1
fi
echo "PASS: --dry-run"

# 2. --purge with interactive PURGE confirmation (regression for STORAGE_DIR unbound variable)
c2="$WORK/purge-confirm"
setup_fixture "$c2"
if ! printf 'PURGE\n' | run_uninstaller "$c2" --purge >"$c2/out.log" 2>&1; then
    echo "FAIL: --purge with PURGE confirmation failed:" >&2
    cat "$c2/out.log" >&2
    exit 1
fi
assert_missing "$c2/usr/local/bin/astermon"
assert_missing "$c2/etc/astermon"
assert_missing "$c2/var/lib/astermon"
assert_missing "$c2/etc/systemd/system/astermon.service"
assert_missing "$c2/run/astermon"
grep -q "systemctl disable --now astermon.service" "$c2/fake.log"
echo "PASS: --purge (interactive confirmation)"

# 3. --purge with wrong confirmation aborts without deleting
c3="$WORK/purge-abort"
setup_fixture "$c3"
if printf 'nope\n' | run_uninstaller "$c3" --purge >"$c3/out.log" 2>&1; then
    echo "FAIL: --purge should have aborted on wrong confirmation" >&2
    exit 1
fi
assert_exists "$c3/usr/local/bin/astermon"
assert_exists "$c3/etc/astermon/astermon.toml"
assert_exists "$c3/var/lib/astermon/astermon.db"
echo "PASS: --purge (abort on mismatch)"

# 4. --purge --yes removes everything non-interactively
c4="$WORK/purge-yes"
setup_fixture "$c4"
run_uninstaller "$c4" --purge --yes >/dev/null 2>&1
assert_missing "$c4/usr/local/bin/astermon"
assert_missing "$c4/etc/astermon"
assert_missing "$c4/var/lib/astermon"
assert_missing "$c4/etc/systemd/system/astermon.service"
echo "PASS: --purge --yes"
