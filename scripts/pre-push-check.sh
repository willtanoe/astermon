#!/usr/bin/env bash
# Local pre-push check mirroring .github/workflows/ci.yml.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$PATH"

# --- failure diagnostics -----------------------------------------------------
CURRENT_STEP="(startup)"
trap 'rc=$?; echo "pre-push-check: FAILED in step \"$CURRENT_STEP\" at line $LINENO (exit $rc)" >&2' ERR
step() { CURRENT_STEP="$1"; echo "$1"; }

# --- skipped-tool tracking ----------------------------------------------------
# A skipped check is a hole in the gate. With ASTERMON_STRICT=1 the gate fails
# instead of passing while a step was skipped.
SKIPPED=()
skip() {
  local name="$1" reason="$2"
  SKIPPED+=("$name: $reason")
  echo "SKIPPED: $name ($reason)" >&2
}
finish_skips() {
  if [[ ${#SKIPPED[@]} -gt 0 ]]; then
    echo "pre-push-check: ${#SKIPPED[@]} step(s) skipped:" >&2
    printf '  - %s\n' "${SKIPPED[@]}" >&2
    if [[ "${ASTERMON_STRICT:-0}" == "1" ]]; then
      echo "pre-push-check: ASTERMON_STRICT=1 and steps were skipped -> FAIL" >&2
      exit 1
    fi
  fi
}

# --- preflight ---------------------------------------------------------------
if [[ -z "${ASTERMON_OPENCODE_BIN:-}" ]]; then
  echo "pre-push-check: ASTERMON_OPENCODE_BIN is not set. The Rust test step requires the pinned OpenCode sidecar." >&2
  echo "  export ASTERMON_OPENCODE_BIN=\$HOME/opencode-2.4.3/opencode" >&2
  exit 1
fi
if [[ ! -x "$ASTERMON_OPENCODE_BIN" ]]; then
  echo "pre-push-check: ASTERMON_OPENCODE_BIN is not executable: $ASTERMON_OPENCODE_BIN" >&2
  exit 1
fi

step "[1/13] Shell syntax checks"
for f in installer/*.sh; do
  sh -n "$f"
done
for f in scripts/*.sh; do
  bash -n "$f"
done
if command -v shellcheck >/dev/null 2>&1; then
  shellcheck -s sh -x installer/install.sh installer/uninstall.sh
  shellcheck -s bash -x scripts/*.sh
fi

echo "[2/13] Embedded deploy assets sync & scratch installer/uninstaller tests"
scripts/sync-installer-assets.sh --check
bash scripts/test-installer-scratch.sh
bash scripts/test-uninstaller.sh
bash scripts/test-backup-service.sh

echo "[3/13] YAML lint & workflow SHA pin check"
if python3 -m yamllint --version >/dev/null 2>&1; then
  python3 -m yamllint -c .github/yamllint.yml .github/workflows
else
  skip "yamllint" "not installed locally (pip install yamllint)"
fi
python3 scripts/check-workflow-pins.py
python3 scripts/check-deprecated-hub-names.py

echo "[4/13] Third-party license inventory check"
scripts/generate-third-party-licenses.sh --check

echo "[5/13] Docs link, anchor, and markdown check"
python3 scripts/check-docs-links.py
# Same tool, version and config as CI: always run via npx so a missing global
# binary cannot silently skip the lint. .markdownlint-cli2.jsonc is the shared
# config; the version is pinned so a new npx release cannot change the gate.
# `|| rc=$?` keeps set -e from aborting before we can print the output.
md_rc=0
md_out=$(npx --yes markdownlint-cli2@0.24.2 2>&1) || md_rc=$?
if [[ $md_rc -ne 0 ]]; then
  echo "$md_out" >&2
  echo "ERROR: markdownlint-cli2 exited $md_rc" >&2
  exit "$md_rc"
fi
echo "$md_out"
if echo "$md_out" | grep -q "Linting: 0 files"; then
  echo "ERROR: markdownlint-cli2 linted 0 files" >&2
  exit 1
fi
if echo "$md_out" | grep -qE "^Summary: [1-9][0-9]* issues?"; then
  echo "ERROR: markdownlint-cli2 reported issues" >&2
  exit 1
fi

echo "[6/13] Frontend tests and build"
# Same ratchet step as CI (Frontend build job): fail if component colour
# literals outside tokens.css increased.
node scripts/check-colour-ratchet.mjs
npm --prefix frontend test
npm --prefix frontend run build

echo "[7/13] Rust formatting"
cargo fmt --all -- --check

echo "[8/13] Clippy (-D warnings)"
cargo clippy --locked --all-targets -- -D warnings

echo "[9/13] Shared JSON schemas and fixtures"
cargo test --locked --test schemas_s3

echo "[10/13] Test hygiene check"
bash scripts/test-hygiene-check.sh

echo "[11/13] Rust workspace tests (with OpenCode required) & ops-evals"
ASTERMON_REQUIRE_OPENCODE=1 cargo test --locked --all-targets
node evals/run_evals.mjs

echo "[12/13] Dependency & secret audit"
if command -v cargo-deny >/dev/null 2>&1; then
  cargo-deny check advisories licenses bans sources
else
  skip "cargo-deny" "not installed locally (cargo install cargo-deny --version 0.22.2 --locked)"
fi
if command -v gitleaks >/dev/null 2>&1; then
  gitleaks detect --source . --no-banner --redact=100
else
  skip "gitleaks" "not installed locally (see https://github.com/gitleaks/gitleaks releases)"
fi

echo "[13/13] Playwright browser E2E (when Chromium is available)"
PW_RUNNER_DIR=""
if node -e "require('playwright')" >/dev/null 2>&1; then
  PW_RUNNER_DIR="$ROOT"
elif [ -d /tmp/pw-runner/node_modules/playwright ]; then
  PW_RUNNER_DIR="/tmp/pw-runner"
fi
if [ -n "$PW_RUNNER_DIR" ]; then
  cargo build --locked -p astermon-hub -p astermon-node
  (cd "$PW_RUNNER_DIR" && ASTERMON_BIN="$ROOT/target/debug/astermon-hub" ASTERMON_NODE_BIN="$ROOT/target/debug/astermon-node" node "$ROOT/scripts/playwright-e2e.mjs")
else
  skip "Playwright browser E2E" "Chromium not installed locally (see docs/OPS-RUNBOOK.md, Local Browser E2E Setup)"
fi

finish_skips
echo "pre-push-check: ALL CHECKS PASSED"
