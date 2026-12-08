# Test Mapping for 0.16.0

## Playwright E2E Suites

| Old selector / assertion | New selector / assertion | Reason |
| --- | --- | --- |
| `scripts/e2e/tokens.mjs`: `.ops-fleet-app .ops-toolbar input[type='text']` | Click `.ops-fleet-app button:has-text("+ Add Node")` then fill `.ui-drawer .ops-toolbar input[type='text']` | Node enrollment flow moved into the accessible `+ Add Node` drawer (`openDrawer`). |
| `scripts/e2e/fleet.mjs`: `.ops-fleet-count-btn`, inline row `Rename`/`Revoke`, `.ops-fleet-status` 5 tabs | `.ui-segmented-btn`, `button.ui-row-menu-trigger` + `button[role="menuitem"]`, row click opens `#/nodes/:id` with 6 tabs (`Overview`, `Monitor`, `Services`, `Approvals`, `Activity`, `Settings`) | Fleet replaced count pills with `segmentedControl`, row buttons with `rowActionMenu`, and inline detail with `#/nodes/:id` route navigation. |
| `scripts/e2e/monitor.mjs`: `select.taskbar-scope-select` | `.monitor-app select.mon-scope-select` | Removed topbar `taskbar-scope-select` so page scope is derived strictly from the route. |
| `scripts/e2e/scope.mjs`: `select.taskbar-scope-select` and `NODE OVERVIEW:` / `1 outdated` on Overview | `.ops-scope-badge` route-derived badge, row click on Monitor, `#/fleet` + `#/fleet?tab=updates` `99.99.0` parity | Scope is route-derived; Overview no longer duplicates Fleet > Node Updates counts. |
| (New suite) | `scripts/e2e/layout-a11y.mjs` | Verifies all 9 routes across 4 viewports (`390`, `768`, `1024`, `1440`) and both `light`/`dark` themes for zero horizontal overflow, >= 3:1 heading & gauge arc contrast, keyboard focus, and zero console errors. |

## Frontend Unit Tests (`82` total)

* `frontend/tests/fleet-first.test.ts`: Added `attention: 1` to expected `computeFleetCounts` object to match the new `Attention` segmented filter count.
* `frontend/tests/hub-release.test.ts`: Added 4 unit tests covering `up_to_date`, `update_available`, `check_failed` (HTTP 403), and `never_checked` states.
