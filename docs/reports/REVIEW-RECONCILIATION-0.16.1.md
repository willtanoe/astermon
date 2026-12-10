# Reviewer Verdict Reconciliation: 0.16.1

Two reviewer verdicts exist. This file reconciles them. Neither verdict is
edited; both are kept verbatim in `autopilot/evidence/`.

## Which verdict is which

| Verdict | Source | Counts | Range reviewed |
| :--- | :--- | :--- | :--- |
| Verdict 1 (`REVIEW-0.16.1-verdict-verbatim.txt`) | Independent reviewer subagent, written 2026-12-09, persisted at `/tmp/review-0161.md` | **4 HIGH, 5 MEDIUM, 3 LOW** | `6f0fddc..16ea34a` |
| Verdict 2 (this session's earlier summary) | My own reconciliation text, not a reviewer | "0 HIGH, 1 MEDIUM, 2 LOW" | `6f0fddc..16ea34a` |

The second is not a reviewer verdict. It was my summary of the first, and it was
wrong: I collapsed the reviewer's 12 findings into 3 and reported the HIGH items
as closed because H1 was already fixed in `a293238`. That understated open work.
The counts differ because verdict 1 is the reviewer's full finding list and
verdict 2 was a lossy summary by me of my own dispositions.

## Disposition of each finding in verdict 1

| ID | Severity | Disposition | Evidence |
| :--- | ---: | :--- | :--- |
| H1 classify-literals hardcoded ROOT | HIGH | **FIXED** `a293238` | `scripts/classify-literals.mjs:5` derives ROOT from `import.meta.url`; CI `48131661983` green |
| H2 checkedRows 3 vs firstBrokenSeq 5 | HIGH | **DISPUTED, comment fixed** | `node.revoke` DOES write a row (`src/api/ops.rs:189-200`), so 4 valid rows precede the forged one; seq is AUTOINCREMENT (`migrations/0030_ops_hub_tables.sql:75`) so a burned sequence puts the forged row at 5. Test passes. The reviewer's "revoke writes no row" is wrong. |
| H3 seed omits allowed_config_paths | HIGH | **FIXED** (documented) `c119d4d` | Now `allowed_config_paths = []` with a comment: the hub validator admits only /etc paths, so config_read is intentionally not exercised |
| H4 enr.tok bearer left on disk | HIGH | **FIXED** | `scripts/e2e/seed-hub.mjs:122` unlinks enr.tok unconditionally in cleanup |
| M1 Node 22 remnants | MEDIUM | **FIXED** | build-release.sh, test-installer-clean.sh, CONTRIBUTING.md, ARCHITECTURE.md now say 24 |
| M2 five AUDIT rows verified | MEDIUM | CONFIRMED OK | reviewer verified A1, O1, S3, O3, A2 in CSS |
| M3 fleet-first cannot tell absent from literal | MEDIUM | **FIXED** | positive case added: `frontend/tests/fleet-first.test.ts:189` `formatAbsentMetric(cpuPercent, ...) == "18%"` |
| M4 tap-target gate 390 only | MEDIUM | **DOCUMENTED** | `docs/reports/ux/AUDIT-0.16.1.md:80` now states the gate is exactly `viewportWidth <= 390`; gate unchanged (A2 is scoped to 390) |
| M5 "0 findings" backed by report.json | MEDIUM | CONFIRMED OK | re-ran the gate: VISUAL SANITY PASSED, 0 findings |
| L1 ratchet exit asymmetry | LOW | NO ISSUE | reviewer recorded it as correct |
| L2 classifier line granularity | LOW | OPEN (wording) | totals are per-match, which is what the ratchet compares |
| L3 BASELINE comment vague | LOW | OPEN (wording) | `scripts/check-colour-ratchet.mjs:20` comment; the value 524 is correct |

Open items after this reconciliation: L2 and L3, both documentation wording
with no behavioral effect. No HIGH or MEDIUM remains open.
