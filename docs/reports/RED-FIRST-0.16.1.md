# Red-First Evidence for 0.16.1

This file records the visual-sanity gate failing on the shipped 0.16.0 build
**before** any UI change in 0.16.1. It is committed together with
`scripts/e2e/visual-sanity.mjs` before the first UI edit.

## How to reproduce

```bash
# Build the 0.16.0 frontend and embed it in the hub binary
npm --prefix frontend run build
cargo build --locked -p astermon-hub -p astermon-node

# Seed a hub (real online node + stale/offline/old-agent rows + approvals + audit)
# and run the gate against the 0.16.0 build
node scripts/e2e/visual-sanity.mjs --record
```

The seed lives in `scripts/e2e/seed-hub.mjs`. The gate writes per route,
viewport and theme findings to `docs/reports/ux/visual-sanity/*.json` and a
machine summary to `report.json`. The raw console output of the red-first run is
saved as `docs/reports/ux/visual-sanity/red-first-run.log`.

## Result on the 0.16.0 build

Command exit code: `1`.

```text
visual-sanity: 9343 findings
{
  "spacing": 5121,
  "proportion": 2749,
  "responsive": 454,
  "overlap": 48,
  "accessibility": 966,
  "theme": 5
}
::error title=visual-sanity::9343 visual findings across routes/viewports/themes
```

The gate fails on every viewport and theme. The counts above include repeated
occurrences of the same layout defects across routes; each known defect from the
task brief is present with a concrete selector:

| Known 0.16.0 defect | Gate catch | Example evidence (from `report.json`) |
| --- | --- | --- |
| Glued mount text `/boot350 MiB / 960 MiB` | inline-gap `<4px` | `light/1440/node-monitor`: `section.mon-section > div.mon-disks > div.mon-disk-row > span.mon-disk-mount` `inline text pieces 0.0px apart (<4)` |
| Unpadded Monitor summary tiles | edge `<8px`, font `<12px` | `light/1440/monitor`: `div.app-toolbar ... span.live-label` `font-size 10.5px under 12px`; text `6.0px from top edge (<8)` on Monitor buttons and cards |
| Text glued to container edge across screens | edge `<8px` | `<td>` and `<th>` text `6.0px`/`7.0px from edge` on Fleet, Monitor and Audit tables |
| Panels squeezed to wrapped text | narrow container `>2` lines | `light/390/fleet`: `container 66px wide wraps text across 5 lines` on Fleet status cells |
| Fonts under the 12px floor | font `<12px` | scope pill and stat hints at `10.0px`/`11.0px` on every route |
| Text overlap | overlap `>2px` both axes | `light/390/node-monitor`: gauge value overlaps its ring label `9x4px`; Approvals action button overlaps `21x10px` |
| Theme differences that are not color-only | parity bbox/name mismatch | `parity/390/node-overview`: `.ui-card[0] bbox differs light ...115 vs dark ...132` |
| Accessible-name drift between themes | parity name tree | `parity/1440/overview`: relative-time text differs (`147s` vs `179s`), a genuine non-parity signal that must be normalized in the gate or content |
| Tap targets under 44px at 390 | tap target `<44px` | counted under `accessibility` on the mobile pass |
| Console errors | `state` findings | any page error is recorded and fails the run |

The Ops Agent drawer is opened explicitly by the gate at 1440 and 390 and must
also close on route change; the 0.16.0 drawer is a known failing surface
(one-word-per-line wrapping, clipped buttons).

## Interpretation

The gate fails on the known defects, so it is a valid red-first test. Per the
task rules the thresholds are not relaxed; the CSS and markup are fixed until
this gate passes. This file is committed before the first UI change of 0.16.1.
