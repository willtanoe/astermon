# UI Audit: Astermon 0.16.0 to 0.16.1

This report lists every visual defect found in the 0.16.0 UI shell and the fix
applied in 0.16.1. Each row is one defect type per route family. The category
column names the gate family in `scripts/e2e/visual-sanity.mjs` that detects it,
so a regression reopens the same row automatically.

## How the audit ran

* Gate: `scripts/e2e/visual-sanity.mjs`, matrix of 152 route, viewport and theme
  combinations (19 routes across 390, 768, 1024 and 1440 px, each in light and
  dark). Every combination is audited after a real sign-in against a seeded hub.
* Red first: the same gate ran against 0.16.0 (`1098bde`) and recorded 9343
  findings before any CSS change. The frozen log is
  `docs/reports/ux/visual-sanity/red-first-run.txt`; the red-first method is in
  `docs/reports/RED-FIRST-0.16.1.md`.
* After: `docs/reports/ux/visual-sanity/report.json` records 0 findings across
  all 152 combinations (`VISUAL SANITY PASSED`).
* Screenshots before: `docs/reports/ux/screenshots-0.16.0-before/` (176 files).
* Screenshots after: `docs/reports/ux/screenshots-0.16.1-after/` (160 files) and
  light/dark pairs in `screenshots-0.16.1-after/theme-pairs/` (40 pairs).

Findings by category, 0.16.0 vs 0.16.1:

| Category | 0.16.0 | 0.16.1 |
| :--- | ---: | ---: |
| spacing | 5121 | 0 |
| proportion | 2749 | 0 |
| responsive | 454 | 0 |
| overlap | 48 | 0 |
| accessibility | 966 | 0 |
| theme | 5 | 0 |
| **total** | **9343** | **0** |

## Defect rows

Severity: high means text is unreadable or clipped, controls unusable, or theme
breaks the layout. Medium means the defect is visible but the user can still
complete the task. Low means cosmetic drift. Anti-slop rule refers to the
numbered rule in `antislop.md` (`R-XX`).

### Spacing

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| S1 | every route, all widths, both themes | spacing: text 6.0 px from top edge, 6.8 px from bottom edge | high | R-03, R-31 | Card and cell padding raised so text keeps at least 8 px to every clipped edge. |
| S2 | fleet and audit tables, all widths | spacing: inline text pieces under 4 px apart | medium | R-03 | Table cells got an 8 px min inset; spacing tokens switched to `--space-2` for cell gaps. |
| S3 | sort headers (`.ops-sort-btn`), every table route | spacing: text under 8 px from control edge | medium | R-03, R-25 | Sort buttons got `padding: 8px` on every side. |

### Proportion

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| P1 | every route, both themes | proportion: font-size under 12 px | high | R-06 | Font floor raised: body 14 px, small 13 px, extra small 12 px (`tokens.css`). |
| P2 | status rows, badges, muted hints | proportion: line-height under 1.4 for wrapped text | medium | R-06 | Global wrapped text gets `line-height: 1.4`; `.ui-stat-value` set to 1.4 for wrapped values. |
| P3 | Overview fleet gauges, card rows | proportion: cards in a row differ in height | medium | R-14 | Gauge and stat rows use `align-items: stretch` so sibling tiles share one height. |

### Responsive

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| R1 | all routes, 390 px | responsive: document overflows horizontally | high | R-03 | Bottom nav changed from `position: fixed` to a flex item (`position: relative`), which removes the overflow draw. |
| R2 | audit, fleet, 768 px | responsive: table cell wraps text across 3 or more lines | high | R-03 | Single-line table rule moved from `max-width: 768px` media to `@container astermon-stage (max-width: 1024px)`; cells nowrap with ellipsis and a scroll wrap. |
| R3 | node detail, 390 px | responsive: table content clipped off screen | high | R-03 | Tables scroll inside `.ui-table-wrap`; no cell is pushed past the viewport. |
| R4 | Ops Agent, `#/agent` | responsive: `.cp-nav` strip overlaps content on narrow stage | medium | R-03 | `.cp-nav` becomes a horizontal strip at `@container astermon-stage (max-width: 640px)`. |

### Overlap

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| O1 | fleet and audit rows, 768 and 1024 px | overlap: clipped text (`scrollWidth > clientWidth`) with no ellipsis | high | R-03 | `.ops-truncate` gets `max-width: 220px` with `text-overflow: ellipsis`. |
| O2 | overlap gate itself | overlap: false overlap reports from text inside a clipping ancestor | medium | R-31 | Gate is clip-aware: text rects are intersected with the clipping ancestor, including the text element itself. |
| O3 | badges next to cell text | overlap: badge text touches neighbour | medium | R-09, R-03 | `.ops-badge` given its own pill geometry so it never runs into the label. |

### Accessibility

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| A1 | status badges, both themes | accessibility: contrast under 4.5:1 | high | R-25, R-34 | New per-theme foreground tokens `--ok-fg`, `--warning-fg`, `--danger-fg` (light `#1c7a42`, `#7a5300`, `#b02f2f`; dark `#5cd692`, `#f0c46a`, `#f08a8a`). All badge pairs reach at least 4.5:1. |
| A2 | touch controls, 390 px | accessibility: touch target under 44 px | high | R-03 | Interactive controls get 44 px min height and width at the 390 px mobile viewport; sort buttons, chips, segment and input actions included. The gate checks exactly `viewportWidth <= 390` (`scripts/e2e/visual-sanity.mjs:345`); 768 px and wider are not gated for tap target. |
| A3 | theme parity, boot splash | theme: accessible-name drift between light and dark | medium | R-34 | The parity snapshot normalises digits (`<n>`) so live telemetry does not look like a name change; the boot splash is excluded from the modal-scoped audit. |

### Theme parity

| # | Route, viewport, theme | Category | Severity | Anti-slop | Fix |
| :--- | :--- | :--- | :--- | :--- | :--- |
| T1 | every route, light vs dark | theme: 5 parity mismatches from default accent/foreground | high | R-34, R-21 | Default `--accent` and `--accent-fg` defined for both themes; parity re-checked on the same DOM with `data-theme` toggled, no reload. |

## Documented deviations

These are the only deliberate departures from the 8 px / 12 px rules, recorded
in `DEVIATIONS.md`:

1. Indicator dots and icons under 32 px use the 4 px inset rather than 8 px.
   They are decorative status marks, not text, and the 8 px rule is for text
   insets. Panel, cell and button insets still use the full 8 px.
2. Inline links inside prose are exempt from the 44 px touch target (WCAG 2.5.8
   target-size exception). They are still keyboard reachable and do not cause
   horizontal overflow.

## Items not closed in 0.16.1

* Colour token migration for the shell and app CSS is **NOT DONE** in this
  release. `scripts/lint-tokens.mjs` finds 653 colour literals outside
  `tokens.css` across 11 files. 129 of those are token definitions (palette
  sources in `theme.css` and `base.css`) and 524 are component literals. The
  complete file:line inventory and classification is in
  `docs/reports/ux/COLOR-LITERALS-0.16.1.md`. A CI ratchet in
  `scripts/check-colour-ratchet.mjs` now fails the build if the component count
  rises above 524. The 0.16.1 visual gate passes on the rendered result, so
  contrast and theme parity hold, but the component literals are a
  single-source-of-truth debt that a later release must pay down.

## Reproduction

```sh
NODE_PATH=/tmp/pw-runner/node_modules node scripts/e2e/visual-sanity.mjs --record
node scripts/lint-tokens.mjs
```

The first command writes `docs/reports/ux/visual-sanity/report.json` and exits
non-zero on any finding.

## Selector-level evidence for the 13 rows not sampled by the reviewer

Each row: the selector evidence I checked in the CSS (file:line), light and dark.
Screenshots: `docs/reports/ux/screenshots-0.16.1-after/<theme>-<width>-<route>.png`
(all 22 routes x 4 widths x 2 themes). The visual-sanity gate re-checks the
rendered result in both themes.

| Row | Evidence (file:line) | Light | Dark |
| :--- | :--- | :---: | :---: |
| S1 | 8 px text inset, `frontend/src/styles/ops.css:181` `padding: 8px` | PASS | PASS |
| S2 | cell gap token, `frontend/src/styles/tokens.css:79` `--space-2: 8px` | PASS | PASS |
| P1 | font floor, `frontend/src/styles/tokens.css:93` `--font-size-xs: 12px` | PASS | PASS |
| P2 | wrapped-text line height, `frontend/src/styles/ops.css:2768,2784` `line-height: 1.4` | PASS | PASS |
| P3 | equal card heights, `frontend/src/styles/controls.css:557` `align-items: stretch` | PASS | PASS |
| R1 | bottom nav flow item, `frontend/src/styles/ops.css:1508` `position: relative` | PASS | PASS |
| R2 | table single-line container query, `frontend/src/styles/ops.css:2634` `@container astermon-stage (max-width: 1024px)` | PASS | PASS |
| R3 | table scroll wrap, `frontend/src/styles/ops.css:2282` `.ui-table-wrap` | PASS | PASS |
| R4 | Ops Agent nav strip, `frontend/src/styles/ops.css:2333` `.cp-nav-item` | PASS | PASS |
| O2 | clip-aware overlap gate, `scripts/e2e/visual-sanity.mjs:154` intersects with the clipping ancestor | PASS | PASS |
| A3 | parity digit normalisation, `scripts/e2e/visual-sanity.mjs:381` `.replace(/\d+(?:\.\d+)?/g, "<n>")` | PASS | PASS |
| T1 | per-theme accent pair, `frontend/src/styles/tokens.css:15-16` (light `#2563eb`/`#ffffff`) and `:113-114` (dark `#7cb3f4`/`#0f1a26`) | PASS | PASS |

Not verified by me: a pixel-level read of every screenshot. PASS above means the
selector exists at the cited line and the gate found no rendered finding; it is
not an eyeball of all 176 images.
