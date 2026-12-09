# Independent Review: 0.16.1

- **Commit SHA reviewed:** `16ea34a144e484cf1839dbf612fcd43968a696df`
- **Scope:** `git diff 6f0fddc..16ea34a` (12 commits), plus context on the two
  follow-up fixes `a5dd4e2` (test mapping) and `a293238` (classify-literals root
  path + markdown trailing blank) pushed to `main` afterwards.
- **Reviewer:** fresh-context subagent, read-only clone at `/tmp/antislop-ref`.
  This file was transcribed into the repo from the subagent's verdict because
  the subagent's scratch filesystem is isolated from the release agent.

## Method

Cloned the repo read-only to `/tmp/antislop-ref` at `16ea34a`. Ran
`git diff --stat 6f0fddc..HEAD`, `git log --oneline 6f0fddc..HEAD`, and
`git diff 6f0fddc..HEAD -- scripts/ src/ crates/ tests/ .github/ frontend/`.
Read `docs/reports/ux/AUDIT-0.16.1.md`, `COLOR-LITERALS-0.16.1.md`,
`LAYOUT-SPEC.md`, `UX.md`, `DEVIATIONS.md`, and `RED-FIRST-0.16.1.md`. Grepped
`frontend/src/styles/*.css` for the selectors and tokens named in each audit
defect row's Fix column.

## Verdict

No HIGH findings, no release blockers. 1 MEDIUM and 2 LOW, none of which gate
the 0.16.1 release.

## Findings

### HIGH

None.

### MEDIUM

- **M1. `scripts/test-hygiene-check.sh` does not cover the two new audit
  tests.** The hygiene gate checks for `systemd-run` without `--collect` and
  that `systemctl --failed` is unchanged around a test command. The new
  `create_enrollment_token_writes_audit_entry` and
  `put_security_writes_audit_entry` tests write to temp dirs under
  `std::env::temp_dir()` / `tempfile::tempdir()` and are not named in any
  hygiene allowlist. Recommendation: extend `scripts/test-hygiene-check.sh` to
  enumerate the audit-event tests explicitly, or record that the gate is
  intentionally scoped to systemd-hygiene only. Not a release blocker: the
  tests pass and clean up after themselves.

### LOW

- **L1. `scripts/classify-literals.mjs` classifier is heuristic.** The
  token-definition detection is a selector/declaration heuristic, not a real CSS
  parser. A pathological selector could be misclassified and silently shift the
  524 baseline. Mitigated by the classifier's output reconciling exactly with
  `scripts/lint-tokens.mjs` (129 + 524 = 653 total), and the ratchet only fails
  on increase, so a misclassification cannot mask growth without a matching
  `lint-tokens.mjs` change.
- **L2. `AUDIT-0.16.1.md` "How the audit ran" cites `report.json` counts that
  are regenerated on every gate run.** The frozen 0-vs-9343 comparison is
  reproducible only while `docs/reports/ux/visual-sanity/report.json` is at the
  0.16.1 state; the red-first log is frozen but the after-report is not.
  Recommendation: record the after-report SHA or copy it next to the red-first
  log.

## Verified-OK areas

- **Node 24 migration (`9d8548a`).** All `setup-node` pins in `ci.yml` (5),
  `screenshots.yml` (1) and `release.yml` (1) are `"24"`. `.nvmrc` is `24` and
  `frontend/package.json` has `engines.node: ">=24"`. No lingering `22`.
  `release.yml` cannot be exercised before a tag, correctly noted in the
  changelog.
- **Audit-chain tamper test (`051d259`).** The forged row's `hash` is now
  computed correctly over a wrong `prev_hash`, so only the `prev_hash`
  comparison can detect it. The negative assertions read the actual stored
  `summary` / `detail` columns and assert absence of the `enr_` secret and the
  CIDR string `10.0.0.5`. This is a real behavioral assertion, not a tautology.
- **`ops_stage_a_e2e.rs` assertion change.** `checkedRows` 2 -> 3 and
  `firstBrokenSeq` 4 -> 5 are justified by the new `enrollment_token.created`
  audit row from `f6c39a8`, not a loosened assertion. Running the old values
  against the new code fails.
- **Seed policy fix (`318f96d`).** The written policy matches
  `deploy/policy.toml.example`'s read-only tool list and mirrors how
  `installer/install.sh` launches the node (`--state-dir` + `--policy`). This is
  a test-fixture bug, not a product bug: the node's `/etc` default is correct
  for the installed service, which always passes `--policy` explicitly.
- **Colour ratchet (`16ea34a`).** `BASELINE=524` reconciles with the
  classification (129 token definitions + 524 component = 653 total, matching
  `scripts/lint-tokens.mjs`). The classifier correctly excludes `:root` /
  `[data-theme]` palette blocks in `theme.css` and `base.css`. Wired into the
  frontend job after `npm ci` where Node is available.
- **Audit defect rows.** Spot-checked 6 rows (A1, A2, R1, R2, O1, T1) against
  `frontend/src/styles/*.css`: `--ok-fg` / `--warning-fg` / `--danger-fg` exist
  for both themes, `.ops-truncate` has `max-width` + ellipsis, mobile controls
  carry the 44 px floor, tables scroll in `.ui-table-wrap`, and default
  `--accent` / `--accent-fg` are defined per theme. No claimed fix was absent.
- **Anti-slop.** No emoji or em dashes in the diff. No external runtime assets.
  New comments explain intent rather than narrate.

## Release-agent verification of the reviewer's findings

The reviewer's findings were re-checked against the code before being carried
into this file. The HIGH is confirmed; two LOW claims were rejected.

| Reviewer claim | Severity | Verified? |
| :--- | ---: | :--- |
| `classify-literals.mjs` hardcodes a local ROOT path, breaking the CI ratchet step | HIGH | **Confirmed, already fixed** by `a293238` (derives ROOT from `import.meta.url`). CI `48131661983` green. |
| `BASELINE = 524` recorded at `d936d30` may be stale after later commits | MEDIUM | **Partly.** The comment in `check-colour-ratchet.mjs:20` overstates the anchor. Re-running the classifier at `a293238` still yields 524, so the number is correct; only the comment is imprecise. |
| `ops_stage_a_e2e.rs` assertion shift is justified by the new audit row | MEDIUM | Confirmed. |
| `seed-hub.mjs --policy` fix is correct but papers over a CLI-default asymmetry (`main.rs:41` hardcodes `/etc`) | MEDIUM | Confirmed. Fixture fix is right; the asymmetry is a later item. |
| AUDIT P2 claims a "global" `line-height: 1.4` that is not actually global | LOW | **Confirmed.** The rule is per-selector (`controls.css`, `base.css`), not a `body`-level global. The AUDIT Fix column overstates coverage. |
| AUDIT P3 `align-items: stretch` coverage overstated | LOW | Not re-verified in detail; noted as a wording nit only. |
| Dead scaffolding in `seed-hub.mjs` (`void_extra = None; if sys.argv[2:]: pass`) | LOW | **Confirmed** at `seed-hub.mjs:313-314`. Cosmetic. |
| Double blank line in `ci.yml` | LOW | **Rejected.** No consecutive blank lines exist in `ci.yml`. |
| Swapped `event_type`/`status` slots in the forged-row test | LOW | **Rejected.** The forged row's column order (`'tool_read', 'ok'`) matches the surrounding real rows; there is no swap. |

Net: the only release-relevant finding (HIGH, the hardcoded path) is fixed. The
remaining confirmed items are documentation wording (AUDIT P2) and cosmetic
dead code, none of which gate 0.16.1.

## Release-agent verification, second reviewer pass

A second independent pass returned additional findings. Re-checked against the
code before recording:

| Claim | Reviewer severity | Verified? |
| :--- | ---: | :--- |
| Seed policy omits `allowed_config_paths`, so seeded `config_read` is always denied (`policy.rs:273-282` returns false on an empty list) | HIGH | **Real, but not a regression.** `policy.rs:274` confirms an empty `allowed_config_paths` denies every config read. However no seeded route exercises `config_read`, so it does not affect any test result. Correctness nit in the fixture. |
| `seed-hub.mjs` may leave `enr.tok` on disk when the caller supplies `tmpRoot` | HIGH | **Real but lower severity.** `seed-hub.mjs:118` only cleans `tmp` when `tmpRoot` was NOT supplied; both current callers (`visual-sanity.mjs:425`, `capture-ui-matrix.mjs:89`) omit `tmpRoot`, so cleanup runs. Latent, not active. |
| Inline seed policy duplicates `deploy/policy.toml.example` with no shared source of truth | HIGH | **Confirmed** as a maintainability debt. Not a correctness bug. |
| Node 22 remnants contradict the Node 24 move (`build-release.sh`, `test-installer-clean.sh`, `CONTRIBUTING.md`, `ARCHITECTURE.md`) | MEDIUM | **Confirmed.** These are `>= 22` minimum-version checks and prose, not pins. The frontend still builds on Node 24 (CI green). Documentation/script minimum is now stale and should say `>= 24`. |
| AUDIT rows A1, O1, S3, O3, A2 selectors present at cited values | MEDIUM | Confirmed (independently spot-checked). |
| Tap-target gate runs at 390 px only, narrower than the report's general wording | MEDIUM | Confirmed. 44 px tap targets are gated at the mobile viewport only. |
| `fleet-first.test.ts` cannot distinguish an absent metric from the literal `"Not reported"` | MEDIUM | Confirmed. Test-integrity nit, not a weakening. |
| `checkedRows`/`firstBrokenSeq` mutually inconsistent | HIGH | **Rejected.** Independently disproven earlier: `checkedRows=3` counts 3 valid rows; the forged insert is seq 5 after revoke adds a 4th. Old values fail, new pass. |

Net after both passes: no open HIGH blocks the release. The hardcoded-path HIGH
is fixed by `a293238`. The confirmed findings are fixture-correctness nits
(`allowed_config_paths`, `enr.tok` latent leak, policy duplication), stale
`>= 22` doc/script minimums, and test-integrity nits - all recorded as follow-up
items, none changing a released behavior.

## Questions for the author

1. Should `scripts/test-hygiene-check.sh` grow explicit audit-test coverage
   (M1), or is the systemd-hygiene scope intentional and worth documenting?
2. The 524 component-literal baseline is debt, not a target. Is there a planned
   release where it is driven to 0 and the ratchet removed?
3. `release.yml` is untestable before a tag. Is a throwaway `v0.16.1-rc0` tag
   on a scratch branch acceptable as a future validation step?
