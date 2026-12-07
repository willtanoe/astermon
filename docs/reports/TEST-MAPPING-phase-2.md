# Phase 2 Test Coverage Mapping (`0.13.0`)

Records the old-test to new-test mapping for the Phase 2 migration from floating windows / desktop metaphor to the responsive ops shell and hash router.

## Frontend Unit Tests (`frontend/tests/`)

| Removed Window-Manager Test | Reason | Equivalent / Replacement Coverage |
| --- | --- | --- |
| `desktop-space.test.ts` | Retired floating desktop collision & widget placement (`desktop-space.ts`) | `router.test.ts` + `scope.mjs` responsive layout checks (`1440x900`, `390x844`) |
| `icon-layout.test.ts` | Retired desktop icon grid (`icon-layout.ts`) | `router.test.ts` + primary rail / mobile bottom nav in `ops-shell.ts` |
| `taskbar.test.ts` | Retired desktop taskbar ordering (`taskbar-order.ts`) | `ops-shell.ts` deterministic JTBD rail order (`A -> B -> C -> D -> E -> F`) |
| `widgets.test.ts` | Retired desktop host widgets (`widgets.ts`) | `hub` (`#/hub`) + `overview` (`#/overview`) + `monitor` (`#/nodes/:id/monitor`) |
| `window-dialogs.test.ts` | Retired per-window modal persistence (`window-dialogs.ts`) | `ops-shell.ts` modal/confirmDialog flows |
| `window-session.test.ts` | Retired floating window geometry persistence (`window-session.ts`) | Hash URL persistence (`#/overview`, `#/nodes/:id/monitor`, `#/settings/:section`) tested in `router.test.ts` |
| `window-view.test.ts` | Retired window view state serialization (`window-view.ts`) | `router.test.ts` query/param serialization |

## Playwright E2E Suites (`scripts/e2e/`)

| Suite | Old Selector / Route | New Selector / Route | Equivalent Coverage |
| --- | --- | --- | --- |
| `harness.mjs` | `.taskbar` + `section.window` resize | `.ops-shell` + `page.setViewportSize` | Auth, hub restart, SSE reconnect, viewport sizing |
| `monitor.mjs` | Close button on `section.window` | `openApp("overview")` (`#/overview`) | Polling stops completely when leaving Monitor |
| `ops-agent.mjs` | `.ops-agent-app` closest `.window` | `.ops-workspace` | Chat stream & composer fit cleanly at `800x560` and `1440x900` |
| `control-panel-updates.mjs` | `.app-controlpanel` (`controlpanel` > `updates`) | `.ops-fleet-updates-pane` (`#/fleet?tab=updates`) | Node readiness, unknown-readiness dialog, rollout failure |
| `audit.mjs` | `.ops-audit-app .ops-table-wrap` at `750x220` window | `.ops-workspace` at `750x360` viewport | Audit table & workspace overflow, wheel scroll, and PageDown scroll |
| `scope.mjs` | `section.window` drag/minimize/close + Launcher | `#/overview`, `#/fleet`, `#/nodes/:id/monitor`, `#/hub`, `#/approvals`, `#/settings/profile`, `390x844` mobile nav | Scope switching, Hub pill, hash routes, responsive layout, outdated counts |
