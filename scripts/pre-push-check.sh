#!/usr/bin/env bash
# Local pre-push check mirroring .github/workflows/ci.yml.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

export PATH="$HOME/.cargo/bin:$PATH"

echo "[1/11] Shell syntax checks"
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

echo "[2/11] Embedded deploy assets sync & scratch installer/uninstaller tests"
scripts/sync-installer-assets.sh --check
bash scripts/test-installer-scratch.sh
bash scripts/test-uninstaller.sh
bash scripts/test-backup-service.sh

echo "[3/11] YAML lint & workflow SHA pin check"
if python3 -m yamllint --version >/dev/null 2>&1; then
  python3 -m yamllint -c .github/yamllint.yml .github/workflows
else
  echo "yamllint not installed locally; skipping local YAML lint"
fi
python3 scripts/check-workflow-pins.py
python3 scripts/check-deprecated-hub-names.py

echo "[4/12] Third-party license inventory check"
scripts/generate-third-party-licenses.sh --check

echo "[5/12] Docs link, anchor, and markdown check"
python3 scripts/check-docs-links.py
# Same tool, version and config as CI: always run via npx so a missing global
# binary cannot silently skip the lint. .markdownlint-cli2.jsonc is the shared
# config; the version is pinned so a new npx release cannot change the gate.
md_out=$(npx --yes markdownlint-cli2@0.24.2 2>&1)
echo "$md_out"
if echo "$md_out" | grep -q "Linting: 0 files"; then
  echo "ERROR: markdownlint-cli2 linted 0 files" >&2
  exit 1
fi
if echo "$md_out" | grep -qE "^Summary: [1-9][0-9]* issues?"; then
  echo "ERROR: markdownlint-cli2 reported issues" >&2
  exit 1
fi

echo "[5/11] Frontend tests and build"
# Same ratchet step as CI (Frontend build job): fail if component colour
# literals outside tokens.css increased.
node scripts/check-colour-ratchet.mjs
npm --prefix frontend test
npm --prefix frontend run build

echo "[6/11] Rust formatting"
cargo fmt --all -- --check

echo "[7/11] Clippy (-D warnings)"
cargo clippy --locked --all-targets -- -D warnings

echo "[8/11] Shared JSON schemas and fixtures"
cargo test --locked --test schemas_s3

echo "[9/11] Test hygiene check"
bash scripts/test-hygiene-check.sh

echo "[10/11] Rust workspace tests (with OpenCode required) & ops-evals"
ASTERMON_REQUIRE_OPENCODE=1 cargo test --locked --all-targets
node evals/run_evals.mjs

echo "[11/11] Dependency & secret audit"
if command -v cargo-deny >/dev/null 2>&1; then
  cargo-deny check advisories licenses bans sources
else
  echo "cargo-deny not installed locally; skipping"
fi
if command -v gitleaks >/dev/null 2>&1; then
  gitleaks detect --source . --no-banner --redact=100
else
  echo "gitleaks not installed locally; skipping"
fi

echo "[12/12] Playwright browser E2E (when Chromium is available)"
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
  echo "Playwright Chromium not installed locally; skipping browser E2E."
  echo "To install locally, see docs/OPS-RUNBOOK.md (Local Browser E2E Setup)."
fi

echo "pre-push-check: ALL CHECKS PASSED"
