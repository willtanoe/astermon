# Independent Verification Report for 0.15.1

Reviewed commits `bb52a33..ce925d9` by a fresh-context `research` verifier (`0.15.1 Reviewer`).

## Verdict: PASS

- **Threshold single source & contract parity (`NONE`):** `frontend/src/apps/monitor/index.ts` removed all hardcoded `AttentionThresholds` fallback constants, `diskFreeFloorWarn`, and `/boot` exceptions, consuming `this.fleetThresholds` and `node.metricStatuses` directly. `schemas/fixtures/attention_contract.json` matches `AttentionThresholds::public()` and `evaluate_node_metric_statuses()` in `src/ops/attention.rs` and is loaded directly in `frontend/tests/radial-gauge.test.ts`.
  - Informational note (`LOW`): `frontend/src/apps/monitor/index.ts` still retains `if (percent > 90)` on the legacy local `/api/monitor/snapshot` disk table progress bar (not fleet node gauges; will be replaced in `0.16.0`).
- **Hub release check (`NONE`):** `src/update.rs` uses a non-redirecting `HEAD` request to `https://github.com/willtanoe/astermon/releases/latest`; `migrations/0036_hub_release_cache.sql` and `src/api/system.rs` persist the cache with a 6-hour TTL, exponential failure backoff, and 60-second manual refresh rate limit (`429 Retry-After`); `frontend/src/apps/hub/index.ts` renders all 4 honest states (`up_to_date`, `update_available`, `check_failed`, `never_checked`).
- **Installer & docs (`NONE`):** Full path `/usr/local/bin/astermon-hub` used across `installer/install.sh`, `docs/OPERATIONS.md`, `docs/DEPLOY-HUB.md`, and `frontend/src/apps/hub/index.ts`; config preservation tested in `scripts/test-installer-scratch.sh`.
- **Tests & accessibility (`NONE`):** No weakened tests, no unsafe defaults, no emoji, no em dashes; `.mon-gauge--stale .mon-gauge-track` adds dashed pattern cue.
