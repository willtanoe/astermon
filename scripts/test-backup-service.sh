#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
UNIT="$ROOT/deploy/astermon-hub-backup.service"

# Extract ExecStart command from deploy/astermon-hub-backup.service and replace
# /usr/local/bin/astermon-hub with our mock astermon binary in $WORK/bin.
EXEC_CMD=$(sed -n "s|^ExecStart=/bin/sh -eu -c '\(.*\)'$|\1|p" "$UNIT")
if [[ -z "$EXEC_CMD" ]]; then
    echo "failed to extract ExecStart from $UNIT" >&2
    exit 1
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/backups"
cat >"$WORK/bin/astermon-hub" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
out="${ASTERMON_TEST_BACKUP_DIR}/astermon-hub-db-20261201-120000.sqlite"
printf 'sqlite-dummy' >"$out"
printf '%s\n' "$out"
EOF
chmod +x "$WORK/bin/astermon-hub"

TEST_CMD=${EXEC_CMD//\/usr\/local\/bin\/astermon/$WORK\/bin\/astermon}
export ASTERMON_TEST_BACKUP_DIR="$WORK/backups"

# 1. Success path with mock age binary
cat >"$WORK/bin/age" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
# age -r <recipient> -o <out> <in>
out="$4"
in="$5"
printf 'AGE-ENCRYPTED:' >"$out"
cat "$in" >>"$out"
EOF
chmod +x "$WORK/bin/age"

ASTERMON_BACKUP_AGE_RECIPIENT="age1testrecipient" PATH="$WORK/bin:$PATH" /bin/sh -eu -c "$TEST_CMD"
[[ -f "$WORK/backups/astermon-hub-db-20261201-120000.sqlite.age" ]]
[[ ! -f "$WORK/backups/astermon-hub-db-20261201-120000.sqlite" ]]
echo "PASS: age encryption success path"

# 2. Failure path: age binary missing -> non-zero exit, clear error, plaintext kept
rm -f "$WORK/backups/"*
rm -f "$WORK/bin/age"
set +e
err=$(ASTERMON_BACKUP_AGE_RECIPIENT="age1testrecipient" PATH="$WORK/bin:/bin:/usr/bin" /bin/sh -eu -c "$TEST_CMD" 2>&1)
rc=$?
set -e
[[ "$rc" -ne 0 ]]
[[ "$err" == *"age binary was not found in PATH"* ]]
[[ -f "$WORK/backups/astermon-hub-db-20261201-120000.sqlite" ]]
echo "PASS: missing age binary failure path"

# 3. Failure path: age exits non-zero -> non-zero exit, clear error, plaintext kept, .tmp cleaned
rm -f "$WORK/backups/"*
cat >"$WORK/bin/age" <<'EOF'
#!/usr/bin/env bash
printf 'bad recipient\n' >&2
exit 1
EOF
chmod +x "$WORK/bin/age"
set +e
err=$(ASTERMON_BACKUP_AGE_RECIPIENT="invalid" PATH="$WORK/bin:/bin:/usr/bin" /bin/sh -eu -c "$TEST_CMD" 2>&1)
rc=$?
set -e
[[ "$rc" -ne 0 ]]
[[ "$err" == *"age encryption failed"* ]]
[[ -f "$WORK/backups/astermon-hub-db-20261201-120000.sqlite" ]]
[[ ! -f "$WORK/backups/astermon-hub-db-20261201-120000.sqlite.age.tmp" ]]
echo "PASS: failing age binary failure path"
