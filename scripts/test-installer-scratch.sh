#!/usr/bin/env bash
# Scratch-directory test for installer/install.sh with strict owner/group checks.
# Never touches host paths, users, groups, or real systemd.
# Usage: scripts/test-installer-scratch.sh [--installer PATH]

set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
INSTALLER="$ROOT/installer/install.sh"
REWRITE_PREFIX=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --installer)
            shift
            INSTALLER="$1"
            REWRITE_PREFIX=1
            ;;
        *)
            echo "unknown option: $1" >&2
            exit 2
            ;;
    esac
    shift
done

WORK=$(mktemp -d "${TMPDIR:-/tmp}/astermon-install-scratch.XXXXXX")
cleanup() { rm -rf -- "$WORK"; }
trap cleanup EXIT

FAKE_BIN="$WORK/bin"
STATE_DIR="$WORK/state"
ROOT_FS="$WORK/root"
REL_DIR="$WORK/releases/v0.11.0"

mkdir -p "$FAKE_BIN" "$STATE_DIR" \
    "$ROOT_FS/etc" "$ROOT_FS/var/lib" "$ROOT_FS/usr/local/bin" "$ROOT_FS/usr/local/lib" \
    "$ROOT_FS/etc/systemd/system" "$ROOT_FS/run/systemd/system" \
    "$REL_DIR"

printf 'root\n' >"$STATE_DIR/users.db"
printf 'root\n' >"$STATE_DIR/groups.db"
: >"$STATE_DIR/calls.log"

cat >"$FAKE_BIN/groupadd" <<'EOF'
#!/bin/sh
set -eu
grp=""
for arg in "$@"; do
    case "$arg" in
        -*) ;;
        *) grp="$arg" ;;
    esac
done
[ -n "$grp" ] || { echo "groupadd: missing group name" >&2; exit 1; }
grep -Fxq "$grp" "${FAKE_STATE:?}/groups.db" || printf '%s\n' "$grp" >>"${FAKE_STATE}/groups.db"
printf 'groupadd %s\n' "$*" >>"${FAKE_STATE}/calls.log"
EOF
chmod +x "$FAKE_BIN/groupadd"

cat >"$FAKE_BIN/useradd" <<'EOF'
#!/bin/sh
set -eu
grp=""
usr=""
prev=""
for arg in "$@"; do
    if [ "$prev" = "--gid" ] || [ "$prev" = "-g" ]; then
        grp="$arg"
        prev=""
        continue
    fi
    case "$arg" in
        --gid|-g|--home-dir|-d|--shell|-s|--comment|-c) prev="$arg" ;;
        --system|--no-create-home|-M|-r) ;;
        -*) ;;
        *)
            if [ -n "$prev" ]; then
                prev=""
            else
                usr="$arg"
            fi
            ;;
    esac
done
[ -n "$usr" ] || { echo "useradd: missing username" >&2; exit 1; }
if [ -n "$grp" ]; then
    grep -Fxq "$grp" "${FAKE_STATE:?}/groups.db" || {
        echo "useradd: group '$grp' does not exist" >&2
        exit 6
    }
else
    grep -Fxq "$usr" "${FAKE_STATE:?}/groups.db" || printf '%s\n' "$usr" >>"${FAKE_STATE}/groups.db"
fi
grep -Fxq "$usr" "${FAKE_STATE}/users.db" || printf '%s\n' "$usr" >>"${FAKE_STATE}/users.db"
printf 'useradd %s\n' "$*" >>"${FAKE_STATE}/calls.log"
EOF
chmod +x "$FAKE_BIN/useradd"

cat >"$FAKE_BIN/usermod" <<'EOF'
#!/bin/sh
printf 'usermod %s\n' "$*" >>"${FAKE_STATE:?}/calls.log"
exit 0
EOF
chmod +x "$FAKE_BIN/usermod"

cat >"$FAKE_BIN/getent" <<'EOF'
#!/bin/sh
db="${1:-}"
key="${2:-}"
case "$db" in
    passwd)
        if grep -Fxq "$key" "${FAKE_STATE:?}/users.db"; then
            printf '%s:x:999:999::/nonexistent:/usr/sbin/nologin\n' "$key"
            exit 0
        fi
        exit 2
        ;;
    group)
        if grep -Fxq "$key" "${FAKE_STATE:?}/groups.db"; then
            printf '%s:x:999:\n' "$key"
            exit 0
        fi
        exit 2
        ;;
esac
exit 2
EOF
chmod +x "$FAKE_BIN/getent"

cat >"$FAKE_BIN/id" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "-u" ] && [ "$#" -eq 1 ]; then
    echo 0
    exit 0
fi
if [ "${1:-}" = "-u" ] && [ -n "${2:-}" ]; then
    grep -Fxq "$2" "${FAKE_STATE:?}/users.db" && echo 999 && exit 0
    exit 1
fi
if [ "${1:-}" = "-gn" ] && [ -n "${2:-}" ]; then
    grep -Fxq "$2" "${FAKE_STATE:?}/users.db" && echo "$2" && exit 0
    exit 1
fi
if [ "$#" -eq 1 ]; then
    grep -Fxq "$1" "${FAKE_STATE:?}/users.db" && exit 0
fi
exit 1
EOF
chmod +x "$FAKE_BIN/id"

cat >"$FAKE_BIN/install" <<'EOF'
#!/bin/sh
set -eu
owner=""
group=""
args=""
prev=""
# Build positional args via a temp script or eval-free loop using $@
# Save count and reconstruct without -o/-g so real /usr/bin/install does not chown.
set -- "$@"
i=0
n=$#
out_args=""
skip_next=""
for a in "$@"; do
    if [ -n "$skip_next" ]; then
        if [ "$skip_next" = "o" ]; then owner="$a"; fi
        if [ "$skip_next" = "g" ]; then group="$a"; fi
        skip_next=""
        continue
    fi
    case "$a" in
        -o) skip_next="o" ;;
        -g) skip_next="g" ;;
        *)
            escaped=$(printf '%s\n' "$a" | sed "s/'/'\\\\''/g")
            out_args="$out_args '$escaped'"
            ;;
    esac
done
if [ -n "$owner" ]; then
    grep -Fxq "$owner" "${FAKE_STATE:?}/users.db" || {
        echo "install: invalid user '$owner'" >&2
        exit 1
    }
fi
if [ -n "$group" ]; then
    grep -Fxq "$group" "${FAKE_STATE:?}/groups.db" || {
        echo "install: invalid group '$group'" >&2
        exit 1
    }
fi
printf 'install -o %s -g %s\n' "${owner:-}" "${group:-}" >>"${FAKE_STATE}/calls.log"
eval "set -- $out_args"
exec /usr/bin/install "$@"
EOF
chmod +x "$FAKE_BIN/install"

cat >"$FAKE_BIN/chown" <<'EOF'
#!/bin/sh
set -eu
spec=""
for a in "$@"; do
    case "$a" in
        -*) ;;
        *) spec="$a"; break ;;
    esac
done
u="${spec%%:*}"
g=""
case "$spec" in
    *:*) g="${spec#*:}" ;;
esac
if [ -n "$u" ]; then
    grep -Fxq "$u" "${FAKE_STATE:?}/users.db" || {
        echo "chown: invalid user: '$spec'" >&2
        exit 1
    }
fi
if [ -n "$g" ]; then
    grep -Fxq "$g" "${FAKE_STATE:?}/groups.db" || {
        echo "chown: invalid group: '$spec'" >&2
        exit 1
    }
fi
printf 'chown %s\n' "$*" >>"${FAKE_STATE}/calls.log"
EOF
chmod +x "$FAKE_BIN/chown"

cat >"$FAKE_BIN/chgrp" <<'EOF'
#!/bin/sh
set -eu
g=""
for a in "$@"; do
    case "$a" in
        -*) ;;
        *) g="$a"; break ;;
    esac
done
if [ -n "$g" ]; then
    grep -Fxq "$g" "${FAKE_STATE:?}/groups.db" || {
        echo "chgrp: invalid group: '$g'" >&2
        exit 1
    }
fi
printf 'chgrp %s\n' "$*" >>"${FAKE_STATE}/calls.log"
EOF
chmod +x "$FAKE_BIN/chgrp"

cat >"$FAKE_BIN/systemctl" <<'EOF'
#!/bin/sh
printf 'systemctl %s\n' "$*" >>"${FAKE_STATE:?}/calls.log"
exit 0
EOF
chmod +x "$FAKE_BIN/systemctl"

case "$(uname -m)" in
    x86_64|amd64) ARCH=x86_64 ;;
    aarch64|arm64) ARCH=aarch64 ;;
    *) echo "unsupported arch" >&2; exit 1 ;;
esac

ASSET="astermon-hub-linux-$ARCH"
cat >"$REL_DIR/$ASSET" <<'EOF'
#!/bin/sh
case "${1:-}" in
    version|--version) echo "Astermon 0.11.0" ;;
    *) exit 0 ;;
esac
EOF
chmod +x "$REL_DIR/$ASSET"
cp -- "$ROOT/deploy/astermon-hub.toml.example" "$REL_DIR/astermon-hub.toml.example"
(cd "$REL_DIR" && sha256sum "$ASSET" astermon-hub.toml.example >SHA256SUMS)

TARGET_INSTALLER="$INSTALLER"
if [[ "$REWRITE_PREFIX" -eq 1 ]]; then
    TARGET_INSTALLER="$WORK/install-scoped.sh"
    sed \
        -e "s|/var/lib/astermon-hub|$ROOT_FS/var/lib/astermon-hub|g" \
        -e "s|/usr/local/bin/astermon-hub|$ROOT_FS/usr/local/bin/astermon-hub|g" \
        -e "s|/usr/local/lib/astermon-hub|$ROOT_FS/usr/local/lib/astermon-hub|g" \
        -e "s|/etc/astermon-hub|$ROOT_FS/etc/astermon-hub|g" \
        -e "s|/etc/systemd/system|$ROOT_FS/etc/systemd/system|g" \
        -e "s|/run/systemd/system|$ROOT_FS/run/systemd/system|g" \
        -e "s|^PATH=\"/usr/local/sbin:|PATH=\"$FAKE_BIN:/usr/local/sbin:|" \
        "$INSTALLER" >"$TARGET_INSTALLER"
fi

env \
    PATH="$FAKE_BIN:$PATH" \
    ASTERMON_TEST_BIN="$FAKE_BIN" \
    FAKE_STATE="$STATE_DIR" \
    ASTERMON_VERSION="0.11.0" \
    ASTERMON_RELEASE_BASE_URL="file://$WORK/releases" \
    ASTERMON_NO_START="1" \
    ASTERMON_WITH_LOCAL_NODE="0" \
    ASTERMON_DEFAULT_DATA_DIR="$ROOT_FS/var/lib/astermon-hub" \
    ASTERMON_BIN_PATH="$ROOT_FS/usr/local/bin/astermon-hub" \
    ASTERMON_LIB_DIR="$ROOT_FS/usr/local/lib/astermon-hub" \
    ASTERMON_CONFIG_DIR="$ROOT_FS/etc/astermon-hub" \
    ASTERMON_CONFIG_FILE="$ROOT_FS/etc/astermon-hub/astermon-hub.toml" \
    ASTERMON_UNIT_DIR="$ROOT_FS/etc/systemd/system" \
    ASTERMON_MAIN_DROPIN_DIR="$ROOT_FS/etc/systemd/system/astermon-hub.service.d" \
    ASTERMON_SYSTEMD_RUN_DIR="$ROOT_FS/run/systemd/system" \
    sh "$TARGET_INSTALLER" --version 0.11.0 --no-start --without-local-node

grep -Fxq "astermon-hub" "$STATE_DIR/users.db"
grep -Fxq "astermon-hub" "$STATE_DIR/groups.db"
if grep -Fxq "astermon" "$STATE_DIR/users.db"; then
    echo "FAIL: legacy user 'astermon' must not exist in users.db" >&2
    exit 1
fi
if grep -Fxq "astermon" "$STATE_DIR/groups.db"; then
    echo "FAIL: legacy group 'astermon' must not exist in groups.db" >&2
    exit 1
fi
test -f "$ROOT_FS/etc/astermon-hub/astermon-hub.toml"
test -x "$ROOT_FS/usr/local/bin/astermon-hub"
test -f "$ROOT_FS/etc/systemd/system/astermon-hub.service"
test -f "$ROOT_FS/etc/systemd/system/astermon-hub-backup.service"
test -f "$ROOT_FS/etc/systemd/system/astermon-hub-backup.timer"

# Verify upgrade over an existing config preserves bind, public_url, and data_dir.
cat >"$ROOT_FS/etc/astermon-hub/astermon-hub.toml" <<'EOF'
bind = "127.0.0.1:9999"
public_url = "https://hub.example.test"
data_dir = "/srv/astermon-custom-data"
EOF

env \
    PATH="$FAKE_BIN:$PATH" \
    ASTERMON_TEST_BIN="$FAKE_BIN" \
    FAKE_STATE="$STATE_DIR" \
    ASTERMON_ALLOW_NONROOT="1" \
    ASTERMON_RELEASE_BASE_URL="file://$WORK/releases" \
    ASTERMON_NO_START="1" \
    ASTERMON_WITH_LOCAL_NODE="0" \
    ASTERMON_DEFAULT_DATA_DIR="$ROOT_FS/var/lib/astermon-hub" \
    ASTERMON_BIN_PATH="$ROOT_FS/usr/local/bin/astermon-hub" \
    ASTERMON_LIB_DIR="$ROOT_FS/usr/local/lib/astermon-hub" \
    ASTERMON_CONFIG_DIR="$ROOT_FS/etc/astermon-hub" \
    ASTERMON_CONFIG_FILE="$ROOT_FS/etc/astermon-hub/astermon-hub.toml" \
    ASTERMON_UNIT_DIR="$ROOT_FS/etc/systemd/system" \
    ASTERMON_MAIN_DROPIN_DIR="$ROOT_FS/etc/systemd/system/astermon-hub.service.d" \
    ASTERMON_SYSTEMD_RUN_DIR="$ROOT_FS/run/systemd/system" \
    sh "$TARGET_INSTALLER" --version 0.11.0 --bind "127.0.0.1:8888" --public-url "https://other.example.test" --data-dir "$ROOT_FS/var/lib/astermon-ignored" --no-start --without-local-node

grep -Fxq 'bind = "127.0.0.1:9999"' "$ROOT_FS/etc/astermon-hub/astermon-hub.toml"
grep -Fxq 'public_url = "https://hub.example.test"' "$ROOT_FS/etc/astermon-hub/astermon-hub.toml"
grep -Fxq 'data_dir = "/srv/astermon-custom-data"' "$ROOT_FS/etc/astermon-hub/astermon-hub.toml"
echo "PASS: installer scratch test (including config preservation on upgrade)"
