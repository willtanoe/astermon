# Independent Verification Report for 0.16.0

Reviewed commits `5758411..85a5c18` by a fresh-context `research` verifier (`0.16.0 Reviewer`).

## Findings and Resolutions

1. **[HIGH] Monitor exposed `"Hub (This server)"` in `.mon-scope-select` and rendered Hub host OS metrics**
   - Location: `frontend/src/apps/monitor/index.ts`
   - Resolution: Removed `"Hub (This server)"` from `.mon-scope-select` and removed Hub host OS snapshot rendering in `MonitorApp` so Hub never displays host OS metrics.

2. **[HIGH] Monitor local scope selector and row click desynchronized from route-derived scope**
   - Location: `frontend/src/apps/monitor/index.ts`
   - Resolution: Updated both `.mon-scope-select` `change` and Fleet table row click in Monitor to update `window.location.hash` to `#/nodes/:id/monitor` or `#/monitor`, keeping the URL and topbar `.ops-scope-badge` in sync.

3. **[HIGH] Monitor retained a competing 15s polling timer**
   - Location: `frontend/src/apps/monitor/index.ts`
   - Resolution: Removed the 15s `setInterval` and subscribed Monitor to the single shell `astermon:refresh` event.

4. **[MEDIUM] Mobile 44px touch-target rule missed `.ops-rail-item` and `.ops-bottom-item`**
   - Location: `frontend/src/styles/ops.css`
   - Resolution: Added `.ops-rail-item` and `.ops-bottom-item` to `@media (max-width: 768px) { min-height: 44px; }`.

5. **[LOW] Pre-existing em-dash placeholders in `audit/index.ts` (`item.nodeId ?? "U+2014"`)**
   - Resolution: Replaced `"U+2014"` with `"-"` in `frontend/src/apps/audit/index.ts`.
   - Deferred LOW notes: Fleet `Nodes` / `Node Updates` buttons (`fleet/index.ts`) and `Tab` focus trapping inside `openDrawer` (`ui/primitives.ts`) are noted as low-priority enhancements.

## Verdict after Resolutions: PASS
