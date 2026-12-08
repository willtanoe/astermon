# Independent Verification Report for 0.15.0

Reviewed commits `43af6f2..65bc3d9` by a fresh-context `research` verifier (`0.15.0 Code Verifier`).

## Initial Findings and Resolutions

1. **[MEDIUM] CSS `stroke-dasharray` override on stale gauge arc**
   - Location: `frontend/src/styles/ops.css` vs `frontend/src/ui/radial-gauge.ts`
   - Finding: `.mon-gauge--stale .mon-gauge-arc { stroke-dasharray: 4 4; }` overrode the SVG `stroke-dasharray` attribute used to bound the 240-degree arc.
   - Resolution: Removed `stroke-dasharray: 4 4;` and replaced it with `opacity: 0.65;` on `.mon-gauge--stale .mon-gauge-arc`.

2. **[LOW] Frontend fallback `AttentionThresholds` diverged from `src/ops/attention.rs`**
   - Location: `frontend/src/apps/monitor/index.ts` and `frontend/tests/radial-gauge.test.ts`
   - Finding: Fallback constants used `cpuWarnPct: 80`, `memWarnPct: 80`, `memCritPct: 92`, `inodeWarnPct: 85`, `inodeCritPct: 95`, `staleSecs: 60`, `offlineSecs: 180` instead of `85`, `85`, `95`, `80`, `90`, `45`, `90`.
   - Resolution: Synced all fallback constants and test fixtures to `src/ops/attention.rs`.

3. **[LOW] Disk radial gauge did not mirror the `< 2 GiB free` floor on mounts `>= 20 GiB`**
   - Location: `frontend/src/apps/monitor/index.ts` (`selectWorstMount` and Disk gauge call)
   - Finding: Disk gauge only evaluated `usedPercent` against `diskWarnPct`/`diskCritPct`.
   - Resolution: Exposed `totalBytes` from `selectWorstMount` and set `statusOverride: "warning"` when an online non-boot mount `>= 20 GiB` has `< 2 GiB` free and is below `diskCritPct`.

## Area Verdicts

- Backend (`src/ops/attention.rs`, `src/ops/fleet_status.rs`, `src/api/ops.rs`, `tests/ops_self_update.rs`): PASS
- Frontend & E2E (after fixes above): PASS
- Protected paths (`crates/astermon-proto`, `crates/astermon-node`, `src/access`, `src/auth`, `installer/*.sh`, `deploy/`): PASS
- Documentation & style (no emoji, no em dashes): PASS
