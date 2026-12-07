# Phase 1 Adversarial Review (`v0.11.1..30b9d0a`)

- **Reviewer:** Fresh-context `research` subagent (`b7391637-e70a-454f-b93e-d5f850cab82c`)
- **Date:** 2026-12-07
- **Scope:** `v0.11.1..30b9d0a` (Phase 1 / telemetry data layer for `0.12.0`)

## Findings by Severity

- **HIGH:** None
- **MEDIUM (Resolved):**
  1. `prune_old_rollups` in `src/ops/rollups.rs` was unit-tested but had no production caller. **Resolution:** Wired throttled periodic pruning (`LAST_ROLLUP_PRUNE_MS`, every 15 minutes) into `ingest_heartbeat_and_rollup` in `src/ops/fleet_status.rs` using `state.config.metrics_retention_days`.
- **LOW (Resolved):**
  1. Em-dash in comment at `src/api/system.rs:33`. **Resolution:** Replaced with `-`.

## Verification Summary

- Protocol (`crates/astermon-proto/src/protocol.rs`): `Option<T>` with `#[serde(default)]`, `FIELD_INTRODUCED_IN` table, no `os_updates_pending`, bidirectional `v0.11.1` <-> `0.12.0` tests pass (6/6), `protocol_s2` passes (6/6).
- Node collectors (`crates/astermon-node/src/collectors.rs`): `/proc`-based collectors with injectable roots, 50 ms budget, pseudo-fs filtering, plain `systemctl list-units --failed --no-legend --plain` parsing (7 unit + 7 integration tests pass).
- Hub (`src/ops/fleet_status.rs`, `src/ops/rollups.rs`, `src/ops/attention.rs`, `src/api/ops.rs`, `src/api/system.rs`, `src/ops/approvals.rs`): clamping, 1m SQLite rollups with 500 MiB disk-pause guard, history API (`<= 500` points), attention engine + `ops.attention` SSE, `/api/hub/health` (Hub-only), audited deep tools (`not_supported` vs `not_allowed_by_policy`), deterministic approval templates + `"Model explanation (unverified)"`.
- Protected paths: strictly additive (`status_services_list` getter, `metrics_retention_days: 7` in auth test fixture, `Option` fields on `ApprovalRecord`).
- Deprecated hub names & docs checks: passed (`markdownlint-cli2` 0 issues across 33 files, `check-docs-links.py` OK, `check-deprecated-hub-names.py` OK).
