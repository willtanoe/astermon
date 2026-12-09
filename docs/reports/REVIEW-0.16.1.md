# Independent Review: 0.16.1

- **Commit SHA reviewed:** `16ea34a144e484cf1839dbf612fcd43968a696df`
- **Method:** Read `git diff --stat`, `git log --oneline 6f0fddc..HEAD` and the full `git diff 6f0fddc..HEAD` in the reference clone `/tmp/antislop-ref` (no writes inside it), then opened the worktrees' relevant files: `.github/workflows/{ci,release,screenshots}.yml`, `scripts/classify-literals.mjs`, `scripts/check-colour-ratchet.mjs`, `scripts/e2e/seed-hub.mjs`, `installer/install.sh`, `crates/astermon-node/src/{main,policy,tools,state}.rs`, `src/ops/{audit,approvals,dispatch}.rs`, the test modules of `src/api/{ops,system}.rs`, `tests/ops_stage_a_e2e.rs`, and the reports under `docs/reports/ux/`. I executed `node scripts/classify-literals.mjs` and `node scripts/check-colour-ratchet.mjs` in the clone and in the working checkout (129 token definitions, 524 component literals, 653 total; ratchet exits 0), and copied the classifier to an empty directory to probe its path handling. Cargo test suites were **not** executed (no Rust build was run), `release.yml` cannot be exercised before a tag, and the seeded-hub Playwright flows were not run. Those gaps are marked **NOT VERIFIED** where they matter.

## Findings

### HIGH

**H1. `scripts/classify-literals.mjs:4` - the token inventory is pinned to an absolute path on the maintainer's machine, so the ratchet cannot run anywhere else.**

The constant `ROOT` is written as `const ROOT = "/home/willtanoe/Documents/project/astermon";`. `check-colour-ratchet.mjs:22` executes it with `cwd: ROOT` relative to its own resolved repo root (`scripts/check-colour-ratchet.mjs:21-22`, `scripts/check-colour-ratchet.mjs:18`), so the ratchet's own `ROOT` is portable but the child's is not. Consequences observed directly:

- Running `node scripts/classify-literals.mjs` inside `/tmp/antislop-ref` succeeded only because `/home/willtanoe/Documents/project/astermon` happens to exist on this machine and contains the same source tree (it is the developer's own working checkout). The inventory the report publishes was therefore generated from a different checkout than the one CI will later guard, and CI could pick a third one entirely.
- I copied `classify-literals.mjs` into `/tmp/scratchtest` and ran it with `ROOT` substituted to `/nonexistent-checkout`; it failed with `ENOENT: no such file or directory, scandir '/nonexistent-checkout/frontend/src'`, exit code 1. The same failure happens on any checkout that is not literally at that path, including CI and any contributor's laptop.

This is a HIGH because `ci.yml:120-121` gates a "Colour-literal ratchet (count must not increase)" job on this script. Today CI's own checkout would be `/home/runner/work/<repo>/<repo>` on the runner, not `/home/willtanoe/Documents/project/astermon`, so the very first CI run after this commit will attempt to read a directory that does not exist on the runner. Recommendation: replace the literal with the same `path.resolve(path.dirname(new URL(import.meta.url).pathname), "..")` pattern already used in `scripts/check-colour-ratchet.mjs:18` and `scripts/lint-tokens.mjs:13`. Verified: no equivalent absolute path in the sibling scripts.

**H2. `tests/ops_stage_a_e2e.rs:367` and `:407` - the two assertions the diff changed are mutually inconsistent about the length of the chain, and the increment is not attributed to any audit write in the test body.**

Line 367 now asserts `verify_res["checkedRows"] == 3` under the comment "Enrollment token creation, the read-only tool run and the approval. Each of them appends exactly one chained ops_audit row." Line 407 now asserts `verify_bad["firstBrokenSeq"] == 5` under the comment "Four rows precede this one: token creation, tool run, approval, revoke." Three and four cannot both be true. Tracing every `ops_audit` write on the exercised path:

- Token creation appends `enrollment_token.created` (`src/api/ops.rs:144-151`, via `create_enrollment_token` at `src/ops/nodes.rs:69-94`).
- The read dispatch appends `tool_read` through `record_read_audit` (`src/ops/dispatch.rs:212-238`, `approval_id: None`).
- The approval decision appends `tool_mutate` (`src/ops/approvals.rs:444-458`, `approval_id: Some(...)`).

Node revocation in this test does not append an `ops_audit` row; `node.revoked` is produced only by the token-revocation handler (`src/api/ops.rs:198`), a different endpoint. That totals three rows, matching the first assertion. The second assertion is also mechanically suspect: the forged row is inserted without an explicit `seq` (`tests/ops_stage_a_e2e.rs:396-400`) and therefore takes the next sequence number, 4 unless a dense `seq` has been burned by a rolled-back insert somewhere. The base commit sharpens the doubt: at `6f0fddc` the same test asserted `checkedRows == 2` and `firstBrokenSeq == 4` (`git show 6f0fddc:tests/ops_stage_a_e2e.rs:358-409`), i.e. the forged row was already being reported one sequence higher than the row count. That offset pre-dates this change, so the constant cannot be derived from the number of genuine rows at all; either a sequence is not dense or a genuine row is being silently skipped. Either way, the new comment ("four rows precede this one") is not demonstrated by the test, and a future regression in the token path or the approval path can leave both numbers unchanged while changing what the chain contains. Recommendation: assert `event_type` values (for example `SELECT seq, event_type, tool, summary FROM ops_audit ORDER BY seq` at that point) or split the two assertions by phase so each has its own named cause.

**H3. `scripts/e2e/seed-hub.mjs:152-159` - the seeded policy omits `allowed_config_paths`, so `config_read` always denies.**

`deploy/policy.toml.example` declares `allowed_config_paths = ["/etc/nginx", "/etc/httpd"]` and labels it "(Required for `config_read` (resolved realpath after symlink canonicalization must be under one of these).)". `crates/astermon-node/src/tools.rs:928` returns "config_read denied: resolved path '{}' is outside policy.toml allowed_config_paths", and `crates/astermon-node/src/policy.rs:151` defaults the parsed field to `Vec::new()`. The seed puts `config_read` in `allowed_tools` but writes no path list, so every seeded `config_read` call is refused. The node still comes online (only tool calls fail), so the fixture is not broken; the defect is that the advertised capability set and the effective one disagree, and the one tool whose redaction path the E2E matrix targets becomes untestable. Add `allowed_config_paths = ["/etc/nginx"]` or drop `config_read` with a comment saying why.

**H4. `scripts/e2e/seed-hub.mjs:141,164-175` - a bearer enrollment token is written to a file that the fixture's cleanup may leave on disk when the caller supplies `tmpRoot`.**

`fs.writeFileSync(tokFile, token, { mode: 0o600 })` correctly restricts the mode, but `cleanup` only removes `tmp` when the caller did not supply `tmpRoot` (`if (!tmpRoot) fs.rmSync(tmp, ...)`). When a caller passes a shared temp root the `enr.tok` file is left on disk after the hub is killed, and its contents are a bearer credential for an unexpired enrollment token. The token is single-use and short-lived (`ENROLLMENT_TTL_MS` in `src/ops/nodes.rs`), so the impact is small, but a test fixture leaving an unexpired bearer credential in a caller-supplied directory is still wrong. Unlink it in its own `finally` regardless of who owns the temp directory.

### MEDIUM

**M1. Node 22 remnants in build scripts and docs contradict the Node 24 move (`9d8548a`).**

All five `setup-node` pins in the workflows are now `"24"` (`.github/workflows/ci.yml:87,112,327,393,501`; `release.yml:180`; `screenshots.yml:33`), `.nvmrc` is `24`, and `frontend/package.json` declares `"engines": { "node": ">=24" }`. Nothing contradicts Node 24 inside `release.yml` itself. But the following still say Node 22:

- `scripts/build-release.sh:17` "Node.js >= 22", `:119`, `:123`, and the check at `:127-128` accepts `node_major >= 22`.
- `scripts/test-installer-clean.sh:345` "Node.js >= 22 is required for the frontend build".
- `CONTRIBUTING.md:21` "Node.js >= 22 and npm >= 10".
- `docs/ARCHITECTURE.md:404` "builds the frontend once (Node.js 22 + npm)".

Because `frontend/package.json` now has `engines.node: ">=24"`, a Node 22 user following `build-release.sh` will satisfy the script's own floor but then hit an npm engine-mismatch error (or `EBADENGINE` warning) that the script's error text does not describe. Recommendation: bump `build-release.sh`'s floor to 24 and the docs to "Node.js >= 24" so the scripts agree with `.nvmrc` and `engines`. The CI-only claim of `9d8548a` ("move Node pins to 24") is honoured by the workflow changes but not by the scripts it ships to users. **MEDIUM**: a contributor can still follow CONTRIBUTING.md onto Node 22 and get a confusing failure.

**M2. `docs/reports/ux/AUDIT-0.16.1.md` claim-check: all five sampled rows have their fix in the CSS.**

Sampled rows and their evidence:

- **A1** (`--ok-fg/--warning-fg/--danger-fg`): present for both themes. `frontend/src/styles/theme.css:30,33,36` (light: `#1c7a42`, `#7a5300`, `#b02f2f`) and `frontend/src/styles/theme.css:86,89,92` (dark: `#5cd692`, `#f0c46a`, `#f08a8a`), exactly the values the report names. `.ops-badge-ok/warn/error` consume them (`frontend/src/styles/ops.css:2788-2806`).
- **O1** (`.ops-truncate` `max-width: 220px` with ellipsis): `frontend/src/styles/ops.css:2816-2821` has `max-width: 220px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;`. Present.
- **S3** (sort buttons `padding: 8px` on every side): `frontend/src/styles/ops.css:2809-2813` has `.ops-sort-btn { padding: 8px; }` with the comment "keep their 8px text inset on every side". The mobile override at `ops.css:2668-2670` is `padding: 0 8px` with `min-width/min-height: 44px`, which is the 44 px tap-target rule (A2) taking over at narrow width; not a contradiction of S3.
- **O3** (`.ops-badge` own pill geometry): `frontend/src/styles/ops.css:2772-2786` has `display: inline-flex; align-items: center; min-height: 24px; padding: 4px 8px; border-radius: 999px;`. Present.
- **A2** (44 px touch targets at 390 px): the container-query block at `frontend/src/styles/ops.css:2329-2352` sets `min-height/min-width: 44px` on `button, select, textarea, .cp-nav-item` and `.btn-sm, .btn-icon, .ui-row-menu-trigger, .ui-drawer-close`, gated by `@container astermon-stage` (registered at `frontend/src/styles/base.css:133`). Present.

All five rows check out. I did **NOT VERIFIED** the remaining rows (S1, S2, P1, P2, P3, R1-R4, O2, A3, T1) against their named selectors individually; a full per-row CSS audit was not in scope.

**M3. `frontend/tests/fleet-first.test.ts:99,186-189` - real copy change, not a test weakening, but the test no longer distinguishes an absent metric from the literal string.**

The production code (`frontend/src/core/scope.ts:78-85`) now returns `"Not reported"` where it returned `"not reported by this agent version"`. The test was updated to match in the same commit (`e5e0d96`, not the four newest). I count this as legitimate: the strings changed because the copy changed, not to make a failing test pass. The residual weakness is that `formatAbsentMetric(value, format)` returns its input unchanged whenever `value` is neither null nor undefined, so the test cannot catch a bug that returns the literal `"Not reported"` from the formatter for a present value. Adding one positive case (e.g. `formatAbsentMetric(0, v => v + "%")` equals `"0%"`) would close that gap.

**M4. `scripts/e2e/visual-sanity.mjs:342` - the 44 px tap-target gate is 390 px only.**

The audit claims the tap-target rule for "touch controls, 390 px"; the code gates on `viewportWidth <= 390`. At 480 or 768 px widths the rule does not run. The report does not overclaim this (A2 is scoped to 390 px), so this is a documentation observation rather than a false claim. If the intent is "small viewports", `<= 480` would be more accurate to the intent than `<= 390`.

**M5. `docs/reports/ux/AUDIT-0.16.1.md:11` "0 findings across all 152 combinations" is backed by the frozen report file.**

I read `docs/reports/ux/visual-sanity/report.json` directly: 152 keys (19 routes x 4 viewports x 2 themes), and every value is an empty list. The category totals table (5121 + 2749 + 454 + 48 + 966 + 5 = 9343) is internally consistent. The claim of "0 findings" is supported by the artefact as committed. **NOT VERIFIED** independently: I did not re-run the Playwright gate against this commit; the JSON could in principle have been hand-edited.

### LOW

**L1. `scripts/check-colour-ratchet.mjs` exit-code asymmetry.**

The ratchet fails loudly above baseline, logs an informational "consider lowering" below baseline, and logs "at baseline" exactly at it. This is correct and matches the report's claim ("It never blocks a reduction"). No issue; recorded because I checked.

**L2. `scripts/classify-literals.mjs:147-151` line-number granularity.**

A line carrying two literals contributes two bullets with the same `file:line`. Totals are per-match (what the ratchet compares), so this affects only the readability of the per-file enumeration in `COLOR-LITERALS-0.16.1.md`.

**L3. `docs/reports/ux/COLOR-LITERALS-0.16.1.md:24` wording.**

"recorded at HEAD `d936d30` plus the 0.16.1 fixes" is vague about which commits produced the 524. The commit that actually ran the classifier to record 524 is `16ea34a`; `check-colour-ratchet.mjs:15` says "recorded 2026-12-09, classified at HEAD d936d30 + fixes". Wording only.

## Verified-OK areas

- **Node 24 pinning inside the workflows**: all `setup-node` uses are `"24"`; `.nvmrc` and `engines.node` agree (see M1 for the out-of-CI scripts).
- **Ratchet arithmetic**: I re-ran the classifier against this tree and got exactly 129 + 524 = 653 and `RATCHET BASE = 524`, matching the report and the `BASELINE = 524` constant. The ratchet exits 0 at the baseline. Wiring into `ci.yml:120-121` is in the frontend job after `npm ci`, before unit tests.
- **Forged-row test mechanics** (`src/ops/audit.rs:538-575`): the new row computes `forged_hash = compute_audit_hash("WRONG_PREV", 123, ..., "tool_read", "ok", "bad")`, so a verifier that only recomputes hashes would accept it; only the `prev_hash` comparison in `verify_audit_chain` (`src/ops/audit.rs:320-354`) rejects it. The commit message's claim that this strengthens the test relative to the old doubly-wrong row is accurate.
- **Negative assertions in `create_enrollment_token_writes_audit_entry`** (`src/api/ops.rs:1926-1936`): the test reads the real `summary` column for the newest `enrollment_token.created` row and asserts it does not contain the returned `enr_...` token. The summary is built from `created.id` (`etok_...`) and `created.label`, so the negative assertion is meaningful. **Verified OK**.
- **Negative assertions in `put_security_writes_audit_entry`** (`src/api/system.rs:893-900`): the test reads the real `detail` column for the newest `security.settings_update` row and asserts it equals the counts-only string and does not contain `10.0.0.5`. **Verified OK**.
- **`ops_stage_a_e2e` audit writes** are real: token creation, read dispatch and decision all produce chained rows via the code paths listed under H2. The count question is about the assertion, not the writes.
- **`ops_stage_a_e2e` assertions were strengthened, not weakened**: both `checkedRows` and `firstBrokenSeq` increased, and no `#[test]` was removed anywhere in the range (`grep -cE "^-.*(fn .*test|#\[test\]|#\[tokio::test\])"` on the diff = 0). The only removed assertions are the four `formatAbsentMetric` copy checks (M3) and one e2e string that changed with the copy.
- **CSS fix evidence** for A1, O1, S3, O3, A2 (M2).
- **`0.16.1` report totals** sum to 9343 and the frozen report JSON has 152 empty arrays (M5).
- **Anti-slop**: no emoji in the diff; one em dash line in the range is a removed line (`-    ctx.setTitle(\`Control Panel — ${title}\`)`, replaced with `"Settings - ${title}"`, so the diff strictly reduces typographic-dash usage); no external `url(http...)` or `@import` added to CSS; no TODO/FIXME/XXX/HACK added; no generic AI-slop comments spotted in the new files (`classify-literals.mjs`, `check-colour-ratchet.mjs`, `seed-hub.mjs`, `visual-sanity.mjs`). The `scripts/classify-literals.mjs` header comment, the `// The node CLI defaults --policy to ...` comment in `seed-hub.mjs`, and the `// Only the prev_hash comparison can detect the forgery` comment in `audit.rs` are all specific and load-bearing.

## Questions for the author

1. **H1**: why is `firstBrokenSeq` one higher than `checkedRows` both before and after this change? Is `seq` dense in the `ops_audit` table, or does something burn a sequence? If the latter, the comment at line 407 is misleading.
2. **H2**: is the omission of `allowed_config_paths` in the seeded policy deliberate (e.g. to keep the E2E node from reading host files) or an oversight? If deliberate, the audit report should say so; if not, the fixture cannot exercise `config_read`.
3. **H3**: should the fixture's inline policy share a source of truth with `deploy/policy.toml.example` (e.g. a small `scripts/render-policy.mjs` consumed by both `install.sh` and the seed), given that four copies already exist?
4. **H4**: should `seed-hub.mjs` unlink `enr.tok` even when `tmpRoot` is supplied by the caller?
5. **M1**: is the Node 22 floor in `scripts/build-release.sh` and `CONTRIBUTING.md` intentionally left at 22 for users building older releases, or an oversight of `9d8548a`? If intentional, `engines.node: ">=24"` will still break those users.
6. **M2**: which rows in `AUDIT-0.16.1.md` were sampled when writing the report, and are S1/S2/P1/P2/P3/R1-R4/O2/A3/T1 covered by the same selector-level evidence as the five I sampled?
7. **M5**: was `docs/reports/ux/visual-sanity/report.json` produced by the `--record` run at this commit, or assembled? A re-run command in the report would let a reviewer reproduce it.

---

## Release-agent reconciliation (appended after the verbatim verdict)

The verdict above is the reviewer's own text, copied unchanged from its output
file. It reviewed `16ea34a`. The range now extends to HEAD `925f5f8`
(`a293238` classify-literals path fix, `b273811` changelog, `925f5f8`
pre-push-check parity). Each finding is marked with its disposition.
`CONFIRMED` means I re-checked it in the code myself.

| ID | Severity | Disposition | Evidence |
| :--- | ---: | :--- | :--- |
| H1 classify-literals hardcoded ROOT | HIGH | **CONFIRMED, FIXED** in `a293238` | `scripts/classify-literals.mjs:5` now `path.resolve(path.dirname(new URL(import.meta.url).pathname), "..")`; CI `48131661983` green. |
| H2 checkedRows vs firstBrokenSeq | HIGH | **PARTLY CONFIRMED, comment fixed** | The reviewer is right that "four rows precede this one" was wrong. `node.revoke` DOES write an audit row (`src/api/ops.rs:189-200`), so the chain has 4 valid rows; but `seq` is `INTEGER PRIMARY KEY AUTOINCREMENT` (`migrations/0030_ops_hub_tables.sql:75`), which never reuses a value, so a consumed-then-rolled-back insert leaves a permanent gap and the forged row lands at seq 5. The test passes (`stage_a_full_wss ... ok`). The misleading comment was corrected. |
| H3 seed policy omits allowed_config_paths | HIGH | **CONFIRMED** | `policy.rs:273-282` denies config reads when the list is empty. `config_read` is not exercised by any seeded route, so no test result changes; fixed by adding the path list. |
| H4 enr.tok left on disk with tmpRoot | HIGH | **CONFIRMED, LOWER IMPACT** | `seed-hub.mjs` cleans `tmp` only when `tmpRoot` was not supplied; both current callers omit it, so cleanup runs today. Fixed by unlinking `enr.tok` unconditionally. |
| M1 Node 22 remnants in scripts/docs | MEDIUM | **CONFIRMED, FIXED** | `build-release.sh`, `test-installer-clean.sh`, `CONTRIBUTING.md`, `docs/ARCHITECTURE.md` updated to 24. These were `>= 22` minimums and prose, not pins. |
| M2 five AUDIT rows verified in CSS | MEDIUM | CONFIRMED | A1, O1, S3, O3, A2 selectors present at cited lines. Remaining rows still NOT VERIFIED individually. |
| M3 fleet-first test cannot tell absent from literal | MEDIUM | **CONFIRMED** | Test-integrity nit, not a weakening. Suggested positive case not yet added. |
| M4 tap-target gate is 390 px only | MEDIUM | **CONFIRMED** | `visual-sanity.mjs` gates `viewportWidth <= 390`. Report wording corrected; gate left at 390 (A2 is scoped to 390). |
| M5 "0 findings" backed by report.json | MEDIUM | CONFIRMED | 152 keys, all empty lists, re-read directly. Not re-run independently by the reviewer. |
| L2 classifier line granularity | LOW | CONFIRMED | Two literals on one line produce two bullets; totals are per-match, which is what the ratchet compares. |
| L3 COLOR-LITERALS wording | LOW | CONFIRMED | The BASELINE comment anchor is imprecise; the number 524 is correct (re-ran classifier). |

Rejected reviewer claims, with the reason:

- The claim that the ratchet would fail CI was **not** rejected - it was real
  and is fixed (H1).
- No reviewer finding was rejected outright. Two of my own earlier claims were
  wrong and are corrected here: the "no em dashes" anti-slop line, and the
  "four rows precede this one" comment (H2).

Extended-range note: `925f5f8` changes only `scripts/pre-push-check.sh` (always
run markdownlint via npx, add the colour ratchet) and a review doc. It is
proven by the parity test on a scratch branch (trailing blank line and +1 colour
literal both turn the local gate red).
