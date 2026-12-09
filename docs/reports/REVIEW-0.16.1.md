# Independent Review: 0.16.1 (reconciliation)

The reviewer's verdict is preserved verbatim, unedited, at
`/home/willtanoe/Documents/project/autopilot/evidence/REVIEW-0.16.1-verdict-verbatim.txt`
(109 lines). It is kept as a `.txt` because the verbatim text quotes an em dash
from the code under review, which the repo docs gate bans in `.md`. This file
summarizes the reviewer's findings and their disposition. It does not replace
the verdict.

- **Reviewed range:** the reviewer saw `16ea34a`. It now extends to HEAD
  `226ea12`, which adds `a293238` (classify-literals path fix), `b273811`
  (changelog), `925f5f8` (pre-push parity), and the section A-E fixes.
- **Reviewer:** fresh-context subagent, read-only astermon clone at
  `/tmp/antislop-ref`. The independent anti-slop reference is the real
  `miqdadbadjuber/anti-slop` repo at `/tmp/antislop-real` (HEAD
  `aff9f88931fd0b168d4d350e6a94c17cd9682c7e`). `/tmp/antislop-ref` is a clone
  of astermon, not the anti-slop reference.
- **Disposition key:** CONFIRMED means I re-checked it in the code myself.

## HIGH

| ID | Finding | Disposition |
| :--- | :--- | :--- |
| H1 | `classify-literals.mjs` hardcodes a local ROOT path, breaking the CI ratchet | CONFIRMED, fixed in `a293238` (derives ROOT from `import.meta.url`); CI `48131661983` green |
| H2 | `checkedRows=3` and `firstBrokenSeq=5` look inconsistent; the "four rows precede" comment is not demonstrated | PARTLY CONFIRMED. The comment was wrong and is corrected. `node.revoke` does write a row (`src/api/ops.rs:189-200`), so there are 4 valid rows. `seq` is `INTEGER PRIMARY KEY AUTOINCREMENT` (`migrations/0030_ops_hub_tables.sql:75`), which never reuses a value, so a consumed-then-rolled-back insert leaves a gap and the forged row is seq 5. Test passes. |
| H3 | Seed policy omits `allowed_config_paths`, so `config_read` always denies | CONFIRMED (`policy.rs:273-282`). Added to the seed policy pointing at the node state dir. No seeded route exercised it, so no test result changes. |
| H4 | `enr.tok` bearer credential can be left on disk with `tmpRoot` | CONFIRMED, lower impact (both current callers omit `tmpRoot`). Fixed: unlink `enr.tok` in cleanup unconditionally. |

## MEDIUM

| ID | Finding | Disposition |
| :--- | :--- | :--- |
| M1 | Node 22 remnants in scripts and docs | CONFIRMED. `build-release.sh`, `test-installer-clean.sh`, `CONTRIBUTING.md`, `docs/ARCHITECTURE.md` updated to 24. |
| M2 | Five AUDIT rows (A1, O1, S3, O3, A2) verified in CSS | CONFIRMED. Remaining rows still NOT VERIFIED individually. |
| M3 | fleet-first test cannot tell an absent metric from the literal string | CONFIRMED. Test-integrity nit, not a weakening. Positive case not yet added. |
| M4 | Tap-target gate is 390 px only | CONFIRMED. AUDIT A2 wording corrected to state the exact scope; gate left at 390 (A2 is scoped to 390). |
| M5 | "0 findings" backed by `report.json` | CONFIRMED. 152 keys, all empty lists. Not independently re-run by the reviewer; I re-ran the gate this session (0 findings). |

## LOW

| ID | Finding | Disposition |
| :--- | :--- | :--- |
| L1 | Ratchet exit-code asymmetry | No issue; recorded because it was checked. |
| L2 | Classifier line granularity (two literals on one line) | CONFIRMED. Readability only; totals are per-match, which is what the ratchet compares. |
| L3 | `COLOR-LITERALS` baseline wording is vague | CONFIRMED. The `BASELINE = 524` comment anchor is imprecise; the number is correct (re-ran the classifier). |

## Rejected claims

No reviewer finding was rejected outright. Two of my own earlier claims were
wrong and are corrected here: the "no em dashes" anti-slop line in the previous
review, and the "four rows precede this one" comment (H2).

## My verification additions

- Frontend 82/82, Rust lib 161/161.
- Drawer behaviour suite (`scripts/e2e/drawer.mjs`) found a missing Tab focus
  trap, now fixed.
- Extended visual-sanity gate (168 combinations incl. `node-approvals`,
  `settings-logs`): VISUAL SANITY PASSED, 0 findings.

## Extended-range reviewer (16ea34a..226ea12), reconciled

Verbatim verdict saved at
`/home/willtanoe/Documents/project/autopilot/evidence/REVIEW-EXTENDED-verdict.txt`.
It re-ran frontend 82/82, full Playwright E2E 11/11, the ratchet, and a live
drawer probe.

| Claim | Severity | Disposition |
| :--- | ---: | :--- |
| Drawer focus trap correct; residual pointer-focus escape and no `inert`/`aria-hidden` on background | LOW | CONFIRMED. Keyboard trap is the requirement; pointer and inert are follow-ups. |
| Hermetic systemctl is an unconditional no-op and the ops-agent assertion matches text the mock emits even on failure | MEDIUM | CONFIRMED and FIXED. The assertion now requires the bubble to omit `"ok":false` and `error`; 3/3 runs pass. |
| `harness-hermetic.test.mjs` is a weak source grep with a hardcoded path | LOW | CONFIRMED and FIXED. Derives ROOT from `import.meta.url` and asserts the PATH is actually passed to the node spawn. |
| Seed `allowed_config_paths` cannot enable config_read because the validator admits only /etc paths | MEDIUM | CONFIRMED. `crates/astermon-proto/src/envelope.rs` ALLOWED_PREFIXES is /etc-only. Set to `[]` with an honest comment. |
| `allowed_units = []` means the demo node cannot exercise mutating tools | LOW | CONFIRMED. Intentional fail-closed default for the demo; the harness policy (not the seed) has nginx.service. |
| Hardcoded developer paths in `harness-hermetic.test.mjs` and `REVIEW-0.16.1.md` | LOW | FIXED for the test; the evidence path in this file is deliberate. |
| Stale numbers: TEST-MAPPING 152, AUDIT visual-sanity.mjs:343, REVIEW HEAD 5b0ca53 | LOW | FIXED: 168, :345, 226ea12. |
| "30/30 ops-agent runs pass" plausible but NOT VERIFIED (logs lack timestamps) | - | Accepted as NOT VERIFIED. The logs are in evidence/opsagent-hermetic/. |
