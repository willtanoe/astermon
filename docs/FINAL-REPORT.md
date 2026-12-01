# Astermon Hub-Agent Final Report

*(In progress — Stage C Manual QA checklist populated; Stage D & final metrics will be completed in `FINAL`.)*

## Manual QA Checklist (Stage C UI)
- [ ] **Ops Agent (`agent`)**:
  - [ ] Node picker lists enrolled nodes with live `online`/`offline`/`revoked` status and disables offline/revoked targets.
  - [ ] Submitting a prompt creates a run (`POST /api/ops/runs`), connects to `/api/ops/runs/{id}/events`, and renders live steps.
  - [ ] Reloading the window or clicking a run in Recent Runs reconnects and replays prior steps seamlessly.
  - [ ] Clicking **Cancel Run** terminates an active run (`POST /api/ops/runs/{id}/cancel`).
- [ ] **Approvals (`approvals`)**:
  - [ ] Pending tab displays node, tool, readable args, risk badge, live countdown, and `actionHash` prefix.
  - [ ] Low-risk approvals execute immediately on Approve; high-risk approvals open the password re-authentication prompt and reject self-approval.
  - [ ] Decided & Expired tab shows historical outcomes; **Enable Push Alerts** requests notification permission and subscribes when VAPID is configured.
- [ ] **Fleet (`fleet`)**:
  - [ ] Creating an enrollment token displays a single-use token with Copy button and expiry countdown.
  - [ ] Revoking an online node requires confirmation and immediately disconnects its WSS session.
- [ ] **Ops Audit (`audit`)**:
  - [ ] Filtering by `nodeId`, `tool`, and `eventType` updates the table; selecting a row opens the detail drawer.
  - [ ] Clicking **Verify Chain** calls `/api/ops/audit/verify` and reports verified count + head hash (or `firstBrokenSeq` on tampering).
- [ ] **Shell & Responsiveness**:
  - [ ] Tray shows pending-approvals badge count and opens `approvals` on click; leftover "Ask AI" buttons are absent.
  - [ ] Keyboard focus rings (`:focus-visible`) and `< 720px` single-column mobile layout render cleanly without horizontal overflow.
