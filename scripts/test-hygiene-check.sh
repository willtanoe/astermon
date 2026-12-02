#!/usr/bin/env bash
set -euo pipefail

# 1. Static check: any systemd-run invocation in repo code/tests/scripts must pass --collect
#    so transient units do not linger in failed/inactive state.
if grep -rn "systemd-run" src/ crates/ tests/ scripts/ 2>/dev/null | grep -v -- "--collect"; then
  echo "ERROR: found systemd-run invocation without --collect" >&2
  exit 1
fi

# 2. If arguments are provided, run them as the test command and verify systemctl --failed
#    is unchanged before and after.
if [[ $# -gt 0 ]]; then
  have_systemd=0
  before_failed=""
  if command -v systemctl >/dev/null 2>&1 && before_failed=$(systemctl --failed --no-legend --plain 2>/dev/null); then
    have_systemd=1
  fi

  "$@"

  if [[ $have_systemd -eq 1 ]]; then
    after_failed=$(systemctl --failed --no-legend --plain 2>/dev/null || true)
    if [[ "$before_failed" != "$after_failed" ]]; then
      echo "ERROR: systemctl --failed changed after running: $*" >&2
      echo "--- before ---" >&2
      printf '%s\n' "$before_failed" >&2
      echo "--- after ---" >&2
      printf '%s\n' "$after_failed" >&2
      exit 1
    fi
    echo "Hygiene check OK: systemctl --failed unchanged."
  else
    echo "Hygiene check OK (systemd not active; static --collect check passed)."
  fi
else
  echo "Hygiene check OK (static --collect check passed)."
fi
