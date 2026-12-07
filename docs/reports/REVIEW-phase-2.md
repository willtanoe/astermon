# Phase 2 Adversarial Review (`v0.12.0..9c78766`)

- **Reviewer:** Fresh-context `research` subagent (`e67a440f-0037-4c6a-a37b-40d5a4d513c6`)
- **Date:** 2026-12-07
- **Scope:** `v0.12.0..9c78766` (Phase 2 / responsive ops shell and hash router for `0.13.0`)

## Findings by Severity

- **HIGH:** None
- **MEDIUM (Resolved):**
  1. Per-node `"Updates"` button in `FleetView` (`frontend/src/apps/fleet/index.ts:908`) still targeted `controlpanel` (`#/settings/updates`) instead of `#/fleet?tab=updates`. **Resolution:** Updated to `this.openApp("fleet", { tab: "updates" })`.
- **LOW (Resolved):**
  1. Uncaptured cleanup callback from `renderUpdatesTab` in `frontend/src/apps/monitor/index.ts:959`. **Resolution:** Stored `this.updatesCleanup` and invoked on re-render and disposal.
  2. Stale `case "updates":` in `tabDescription()` (`frontend/src/apps/controlpanel/index.ts:208`). **Resolution:** Replaced with `case "logs":`.

## Verification Summary

- Protected paths (`crates/`, `src/`, `installer/`, `deploy/`): zero changes in `v0.12.0..9c78766`.
- `cargo test --test protocol_s2`: 6 passed, 0 failed.
- `frontend`: `npm run build` (`tsc --noEmit && vite build`) passed; `npm test` passed (73/73 tests).
- Playwright E2E (`scripts/playwright-e2e.mjs`): 8/8 suites passed; coverage mapping recorded in `docs/reports/TEST-MAPPING-phase-2.md`.
- Deprecated hub names (`check-deprecated-hub-names.py`), `check-docs-links.py`, and `markdownlint-cli2` all passed with 0 issues.
