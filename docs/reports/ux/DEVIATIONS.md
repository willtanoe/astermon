# UX Specification Deviations Log

Tracks intentional or staged deviations from [UX.md](UX.md).

## Phase 1 (`0.12.0` - Telemetry Data Layer)

1. **`/api/monitor/snapshot` retained in Phase 1:** Per the Phase 1 implementation plan, `/api/monitor/snapshot` is preserved during Phase 1 so the existing Resource Monitor desktop/host view does not break before Phase 2 retires the window manager and introduces `#/hub`.
2. **Responsive Ops Shell & Hash Router (`#/overview`, `#/hub`, etc.) deferred to Phase 2:** Phase 1 implements the backend telemetry data layer (`HeartbeatMetrics`, `node_metric_rollups`, `/api/ops/attention`, `/api/hub/health`, `/api/ops/nodes/:id/history`, `/api/ops/nodes/:id/deep-tool`, deterministic approval templates) plus targeted Monitor/Fleet fixes (subtitles, CPU sparkline binding, filtered real mounts, worst real mount in Fleet). Full shell migration is scheduled for Phase 2 (`0.13.0`).

## Phase 2 (`0.13.0` - Responsive Ops Shell & Hash Router)

1. **Responsive Ops Shell implemented:** Retired floating windows and desktop metaphor; `#/overview`, `#/fleet`, `#/nodes/:id/monitor`, `#/hub`, `#/agent`, `#/approvals`, `#/audit`, and `#/settings/:section` are live. `/api/monitor/snapshot` remains in the backend for backward compatibility with existing Rust API tests.
