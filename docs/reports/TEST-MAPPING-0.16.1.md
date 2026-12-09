# Test Mapping for 0.16.1

Scope: `git diff 6f0fddc..HEAD` (12 commits, `1098bde` through `16ea34a`).
Each entry names the test or gate that covers a change, or says `NONE` when a
change has no automated coverage.

## New gates and suites

| Gate / suite | Covers | Result on this machine |
| :--- | :--- | :--- |
| `scripts/e2e/visual-sanity.mjs` (new, 629 lines) | 168 route x viewport x theme combinations (21 routes x 4 viewports x 2 themes). Checks spacing, proportion, responsive overflow, overlap, accessibility (contrast >= 4.5:1, 44 px mobile tap targets), and theme parity. | 0 findings, exit 0. |
| `scripts/e2e/settings-security.mjs` (new) | Settings > Security save works repeatedly in one tab; a stale CSRF token (hub restart) is refreshed and retried instead of surfacing a hard error. | PASS in all 10 E2E loop runs. |
| `scripts/lint-tokens.mjs` + `scripts/classify-literals.mjs` + `scripts/check-colour-ratchet.mjs` (new) | Counts colour literals outside `tokens.css`; classifies token definitions (129) vs component literals (524); fails CI if the component count rises above 524. | Ratchet at baseline, exit 0. |

## Playwright E2E suite changes

| Suite | Change in `6f0fddc..HEAD` | Reason |
| :--- | :--- | :--- |
| `scripts/e2e/monitor.mjs` | `select.mon-scope-select` navigation replaced with route/hash navigation and `.mon-node-card` clicks; "not reported by this agent version" replaced with "Not reported". | Monitor scope is route-derived; the absent-metric string was shortened. |
| `scripts/e2e/scope.mjs` | Fleet scope table selectors replaced with `.mon-node-card` clicks. | Same route-derived scope change. |
| `scripts/e2e/fleet.mjs` | Absent-metric assertion string changed to "Not reported". | String change in `monitor/index.ts`. |
| `scripts/e2e/seed-hub.mjs` | 319 insertions: full demo seed (online node, stale/offline/old-agent rows, approvals, audit, enrollment token) plus the seeded node's own fail-closed policy. | Gives `visual-sanity` and `layout-a11y` a realistic seeded hub. The `--policy` fix (commit `318f96d`) is described in the report. |
| `scripts/playwright-e2e.mjs` | Registered `settings-security` (bringing the loop to 10 suites). | New coverage above. |

## Frontend unit tests

`frontend/tests/fleet-first.test.ts`: updated expected `computeFleetCounts` /
attention counts to match the rebuilt Fleet attention model. Frontend suite is
`107/107` on this machine (run as part of `pre-push-check`).

## Rust unit and integration tests

| Change | Test | Where |
| :--- | :--- | :--- |
| Sandbox bind-mount dedupe (`cc43538`) | `mountinfo_duplicates_drop_sandbox_binds_of_the_root_device`, `mountinfo_duplicates_tolerate_missing_mountinfo`, `mountinfo_duplicates_keep_real_separate_filesystems`, `parse_real_mounts_skipping_dedupes_sandbox_binds` | `crates/astermon-node/src/collectors.rs:1157-1210` |
| `security.settings_update` audit event (`f6c39a8`) | `put_security_writes_audit_entry`, strengthened in `051d259` to assert the detail carries only counts and never the CIDR strings. | `src/api/system.rs:840` |
| `enrollment_token.created` audit event (`f6c39a8`) | `create_enrollment_token_writes_audit_entry`, strengthened in `051d259` to assert the summary carries only id and label, never the `enr_` secret. | `src/api/ops.rs:1871` |
| Audit-chain tamper detection | `audit_chain_is_append_only_and_detects_corruption`, strengthened in `051d259` so the forged row's hash is valid over a wrong `prev_hash`, exercising the `prev_hash` comparison specifically. | `src/ops/audit.rs:516` |
| Audit chain after revoke (`tests/ops_stage_a_e2e.rs`) | `stage_a_full_wss_dispatch_approval_revoke_and_audit_e2e`: `checkedRows` 2 -> 3 and `firstBrokenSeq` 4 -> 5. | `tests/ops_stage_a_e2e.rs:364,405` |
| Ops Agent capabilities summary (`3ecd14a`) | `runOpsAgentSuite` (Playwright) exercises the `#/agent` page. | `scripts/e2e/ops-agent.mjs` |

### `ops_stage_a_e2e.rs` assertion change, justified

The old expectations (`checkedRows == 2`, `firstBrokenSeq == 4`) predate
`f6c39a8`, which added one `enrollment_token.created` row to the ops_audit
ledger when the stage-A test creates its enrollment token. At the verify step
the chain now holds 3 valid rows (token, tool run, approval), so `checkedRows`
is 3. The revoke adds a fourth valid row, so the forged insert lands at seq 5
and `firstBrokenSeq` is 5. This is a stricter assertion over a longer chain,
not a loosened one. Running the test with the old values against the new code
fails (`left: Number(3), right: 2`); running it with the new values passes.

### Lib test count

The reported "162 -> 161" is not reproducible. Measured directly:

- `6f0fddc`: `cargo test --lib` runs **159** tests, all pass.
- `HEAD`: `cargo test --lib` runs **161** tests, all pass.

Two tests were added (`create_enrollment_token_writes_audit_entry`,
`put_security_writes_audit_entry`) and zero were deleted
(`git diff 6f0fddc..HEAD -- src/` shows only `+#[tokio::test]` lines). No
revision with a 162 count was found, so the premise of the question appears
mistaken. No test was weakened or removed.

## Changes with no automated coverage (NONE)

| Change | Coverage |
| :--- | :--- |
| Node 24 CI pins (`9d8548a`) | `scripts/check-workflow-pins.py` verifies SHA pins and permissions but not the Node major version. `release.yml` cannot be exercised before a tag. |
| Colour-literal ratchet baseline (524) | The ratchet is itself the check; there is no test that the classifier is correct beyond its output matching `lint-tokens.mjs` (653 total). |
| Screenshot recapture (`5e56678`, `d936d30`) | Binary image artifacts; verified by the Screenshots workflow, not a unit test. |
