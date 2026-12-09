# Colour Literal Inventory: 0.16.1

Source: `scripts/classify-literals.mjs` (same 4 pattern groups as `scripts/lint-tokens.mjs`).

Every colour literal in CSS or TypeScript outside `frontend/src/styles/tokens.css`,
with `file:line`, classified as:

- **Token definition**: a custom-property declaration (`--name: value;`) inside a
  `:root`/`html`/`body` selector optionally carrying `[data-theme]` or
  `[data-wallpaper]` attribute conditions. These are palette sources, not debt.
- **Component**: any literal in a CSS rule or TypeScript code. These bypass the
  token system and are the debt recorded in [AUDIT-0.16.1.md](AUDIT-0.16.1.md).

## Totals

| Class | Count |
| :--- | ---: |
| Token definitions (legitimate) | 129 |
| Component (debt) | 524 |
| **Total** | **653** |

The CI ratchet `scripts/check-colour-ratchet.mjs` fails the build if the
component count rises above 524 (recorded at HEAD `d936d30` plus the
0.16.1 fixes). It never blocks a reduction. The baseline is 524 and stays 524
in this release.

## What "no parity break" does and does not mean

The statement that no functional literal breaks light/dark parity rests on the
visual-sanity gate ALONE: it renders each route in light and dark at four
widths and flags contrast or theme-parity findings. It records 0 findings on
the 0.16.1 build.

It does NOT cover interaction states. Hover, focus, active, error, warning,
disabled and selected states are not part of the static gate, so a literal that
only appears in one of those states could still differ between themes without
being caught here. Those states need a separate audit before this debt can be
called fully mapped.

## Per file

| File | Token def | Component |
| :--- | ---: | ---: |
| `frontend/src/styles/theme.css` | 75 | 109 |
| `frontend/src/styles/shell.css` | 0 | 136 |
| `frontend/src/styles/base.css` | 54 | 49 |
| `frontend/src/styles/ops.css` | 0 | 71 |
| `frontend/src/core/icons.ts` | 0 | 62 |
| `frontend/src/styles/apps.css` | 0 | 50 |
| `frontend/src/core/appearance.ts` | 0 | 21 |
| `frontend/src/styles/controls.css` | 0 | 11 |
| `frontend/src/core/appearance-editor.ts` | 0 | 8 |
| `frontend/src/shell/brand.ts` | 0 | 6 |
| `frontend/src/core/wallpaper-crop.ts` | 0 | 1 |

## Component literals by file:line

### frontend/src/styles/theme.css (109)

- `frontend/src/styles/theme.css:175`
- `frontend/src/styles/theme.css:201`
- `frontend/src/styles/theme.css:207`
- `frontend/src/styles/theme.css:208`
- `frontend/src/styles/theme.css:212`
- `frontend/src/styles/theme.css:219`
- `frontend/src/styles/theme.css:220`
- `frontend/src/styles/theme.css:230`
- `frontend/src/styles/theme.css:231`
- `frontend/src/styles/theme.css:232`
- `frontend/src/styles/theme.css:237`
- `frontend/src/styles/theme.css:238`
- `frontend/src/styles/theme.css:243`
- `frontend/src/styles/theme.css:252`
- `frontend/src/styles/theme.css:258`
- `frontend/src/styles/theme.css:259`
- `frontend/src/styles/theme.css:272`
- `frontend/src/styles/theme.css:275`
- `frontend/src/styles/theme.css:278`
- `frontend/src/styles/theme.css:281`
- `frontend/src/styles/theme.css:284`
- `frontend/src/styles/theme.css:287`
- `frontend/src/styles/theme.css:290`
- `frontend/src/styles/theme.css:293`
- `frontend/src/styles/theme.css:296`
- `frontend/src/styles/theme.css:331`
- `frontend/src/styles/theme.css:520`
- `frontend/src/styles/theme.css:524`
- `frontend/src/styles/theme.css:554`
- `frontend/src/styles/theme.css:557`
- `frontend/src/styles/theme.css:560`
- `frontend/src/styles/theme.css:563`
- `frontend/src/styles/theme.css:566`
- `frontend/src/styles/theme.css:569`
- `frontend/src/styles/theme.css:591`
- `frontend/src/styles/theme.css:604`
- `frontend/src/styles/theme.css:651`
- `frontend/src/styles/theme.css:660`
- `frontend/src/styles/theme.css:681`
- `frontend/src/styles/theme.css:682`
- `frontend/src/styles/theme.css:686`
- `frontend/src/styles/theme.css:687`
- `frontend/src/styles/theme.css:688`
- `frontend/src/styles/theme.css:698`
- `frontend/src/styles/theme.css:699`
- `frontend/src/styles/theme.css:704`
- `frontend/src/styles/theme.css:708`
- `frontend/src/styles/theme.css:712`
- `frontend/src/styles/theme.css:716`
- `frontend/src/styles/theme.css:717`
- `frontend/src/styles/theme.css:718`
- `frontend/src/styles/theme.css:722`
- `frontend/src/styles/theme.css:726`
- `frontend/src/styles/theme.css:731`
- `frontend/src/styles/theme.css:738`
- `frontend/src/styles/theme.css:765`
- `frontend/src/styles/theme.css:771`
- `frontend/src/styles/theme.css:772`
- `frontend/src/styles/theme.css:777`
- `frontend/src/styles/theme.css:778`
- `frontend/src/styles/theme.css:782`
- `frontend/src/styles/theme.css:785`
- `frontend/src/styles/theme.css:803`
- `frontend/src/styles/theme.css:830`
- `frontend/src/styles/theme.css:832`
- `frontend/src/styles/theme.css:837`
- `frontend/src/styles/theme.css:838`
- `frontend/src/styles/theme.css:839`
- `frontend/src/styles/theme.css:844`
- `frontend/src/styles/theme.css:850`
- `frontend/src/styles/theme.css:854`
- `frontend/src/styles/theme.css:858`
- `frontend/src/styles/theme.css:896`
- `frontend/src/styles/theme.css:901`
- `frontend/src/styles/theme.css:902`
- `frontend/src/styles/theme.css:1085`
- `frontend/src/styles/theme.css:1235`
- `frontend/src/styles/theme.css:1236`
- `frontend/src/styles/theme.css:1240`
- `frontend/src/styles/theme.css:1241`
- `frontend/src/styles/theme.css:1245`
- `frontend/src/styles/theme.css:1246`
- `frontend/src/styles/theme.css:1250`
- `frontend/src/styles/theme.css:1251`
- `frontend/src/styles/theme.css:1255`
- `frontend/src/styles/theme.css:1258`
- `frontend/src/styles/theme.css:1261`
- `frontend/src/styles/theme.css:1264`
- `frontend/src/styles/theme.css:1325`
- `frontend/src/styles/theme.css:1326`
- `frontend/src/styles/theme.css:1331`
- `frontend/src/styles/theme.css:1416`
- `frontend/src/styles/theme.css:1429`
- `frontend/src/styles/theme.css:1525`
- `frontend/src/styles/theme.css:1729`
- `frontend/src/styles/theme.css:1778`
- `frontend/src/styles/theme.css:1807`
- `frontend/src/styles/theme.css:1809`
- `frontend/src/styles/theme.css:1817`
- `frontend/src/styles/theme.css:1887`
- `frontend/src/styles/theme.css:1892`
- `frontend/src/styles/theme.css:1893`
- `frontend/src/styles/theme.css:1894`

### frontend/src/styles/shell.css (136)

- `frontend/src/styles/shell.css:27`
- `frontend/src/styles/shell.css:28`
- `frontend/src/styles/shell.css:29`
- `frontend/src/styles/shell.css:45`
- `frontend/src/styles/shell.css:46`
- `frontend/src/styles/shell.css:47`
- `frontend/src/styles/shell.css:48`
- `frontend/src/styles/shell.css:57`
- `frontend/src/styles/shell.css:64`
- `frontend/src/styles/shell.css:71`
- `frontend/src/styles/shell.css:81`
- `frontend/src/styles/shell.css:106`
- `frontend/src/styles/shell.css:107`
- `frontend/src/styles/shell.css:108`
- `frontend/src/styles/shell.css:112`
- `frontend/src/styles/shell.css:113`
- `frontend/src/styles/shell.css:114`
- `frontend/src/styles/shell.css:118`
- `frontend/src/styles/shell.css:139`
- `frontend/src/styles/shell.css:140`
- `frontend/src/styles/shell.css:142`
- `frontend/src/styles/shell.css:176`
- `frontend/src/styles/shell.css:186`
- `frontend/src/styles/shell.css:208`
- `frontend/src/styles/shell.css:209`
- `frontend/src/styles/shell.css:210`
- `frontend/src/styles/shell.css:211`
- `frontend/src/styles/shell.css:312`
- `frontend/src/styles/shell.css:317`
- `frontend/src/styles/shell.css:591`
- `frontend/src/styles/shell.css:599`
- `frontend/src/styles/shell.css:603`
- `frontend/src/styles/shell.css:608`
- `frontend/src/styles/shell.css:609`
- `frontend/src/styles/shell.css:610`
- `frontend/src/styles/shell.css:611`
- `frontend/src/styles/shell.css:615`
- `frontend/src/styles/shell.css:616`
- `frontend/src/styles/shell.css:617`
- `frontend/src/styles/shell.css:618`
- `frontend/src/styles/shell.css:622`
- `frontend/src/styles/shell.css:623`
- `frontend/src/styles/shell.css:624`
- `frontend/src/styles/shell.css:625`
- `frontend/src/styles/shell.css:629`
- `frontend/src/styles/shell.css:630`
- `frontend/src/styles/shell.css:631`
- `frontend/src/styles/shell.css:635`
- `frontend/src/styles/shell.css:636`
- `frontend/src/styles/shell.css:637`
- `frontend/src/styles/shell.css:641`
- `frontend/src/styles/shell.css:642`
- `frontend/src/styles/shell.css:643`
- `frontend/src/styles/shell.css:647`
- `frontend/src/styles/shell.css:648`
- `frontend/src/styles/shell.css:649`
- `frontend/src/styles/shell.css:653`
- `frontend/src/styles/shell.css:654`
- `frontend/src/styles/shell.css:655`
- `frontend/src/styles/shell.css:659`
- `frontend/src/styles/shell.css:663`
- `frontend/src/styles/shell.css:664`
- `frontend/src/styles/shell.css:665`
- `frontend/src/styles/shell.css:677`
- `frontend/src/styles/shell.css:682`
- `frontend/src/styles/shell.css:683`
- `frontend/src/styles/shell.css:684`
- `frontend/src/styles/shell.css:696`
- `frontend/src/styles/shell.css:703`
- `frontend/src/styles/shell.css:721`
- `frontend/src/styles/shell.css:728`
- `frontend/src/styles/shell.css:734`
- `frontend/src/styles/shell.css:774`
- `frontend/src/styles/shell.css:827`
- `frontend/src/styles/shell.css:828`
- `frontend/src/styles/shell.css:845`
- `frontend/src/styles/shell.css:850`
- `frontend/src/styles/shell.css:885`
- `frontend/src/styles/shell.css:1149`
- `frontend/src/styles/shell.css:1650`
- `frontend/src/styles/shell.css:1716`
- `frontend/src/styles/shell.css:1717`
- `frontend/src/styles/shell.css:1721`
- `frontend/src/styles/shell.css:1722`
- `frontend/src/styles/shell.css:1726`
- `frontend/src/styles/shell.css:1727`
- `frontend/src/styles/shell.css:1731`
- `frontend/src/styles/shell.css:1732`
- `frontend/src/styles/shell.css:1736`
- `frontend/src/styles/shell.css:1737`
- `frontend/src/styles/shell.css:1766`
- `frontend/src/styles/shell.css:1915`
- `frontend/src/styles/shell.css:1916`
- `frontend/src/styles/shell.css:1965`
- `frontend/src/styles/shell.css:1966`
- `frontend/src/styles/shell.css:1967`

### frontend/src/styles/base.css (49)

- `frontend/src/styles/base.css:47`
- `frontend/src/styles/base.css:48`
- `frontend/src/styles/base.css:49`
- `frontend/src/styles/base.css:86`
- `frontend/src/styles/base.css:87`
- `frontend/src/styles/base.css:215`
- `frontend/src/styles/base.css:225`
- `frontend/src/styles/base.css:226`
- `frontend/src/styles/base.css:283`
- `frontend/src/styles/base.css:284`
- `frontend/src/styles/base.css:343`
- `frontend/src/styles/base.css:344`
- `frontend/src/styles/base.css:346`
- `frontend/src/styles/base.css:388`
- `frontend/src/styles/base.css:402`
- `frontend/src/styles/base.css:457`
- `frontend/src/styles/base.css:458`
- `frontend/src/styles/base.css:487`
- `frontend/src/styles/base.css:533`
- `frontend/src/styles/base.css:634`
- `frontend/src/styles/base.css:645`
- `frontend/src/styles/base.css:648`
- `frontend/src/styles/base.css:650`
- `frontend/src/styles/base.css:693`
- `frontend/src/styles/base.css:779`
- `frontend/src/styles/base.css:1044`
- `frontend/src/styles/base.css:1058`
- `frontend/src/styles/base.css:1085`
- `frontend/src/styles/base.css:1173`
- `frontend/src/styles/base.css:1178`
- `frontend/src/styles/base.css:1308`
- `frontend/src/styles/base.css:1446`
- `frontend/src/styles/base.css:1497`
- `frontend/src/styles/base.css:1611`
- `frontend/src/styles/base.css:2024`
- `frontend/src/styles/base.css:2082`
- `frontend/src/styles/base.css:2578`
- `frontend/src/styles/base.css:2611`
- `frontend/src/styles/base.css:2831`
- `frontend/src/styles/base.css:2978`
- `frontend/src/styles/base.css:3351`
- `frontend/src/styles/base.css:3399`

### frontend/src/styles/ops.css (71)

- `frontend/src/styles/ops.css:41`
- `frontend/src/styles/ops.css:42`
- `frontend/src/styles/ops.css:80`
- `frontend/src/styles/ops.css:115`
- `frontend/src/styles/ops.css:163`
- `frontend/src/styles/ops.css:183`
- `frontend/src/styles/ops.css:209`
- `frontend/src/styles/ops.css:210`
- `frontend/src/styles/ops.css:214`
- `frontend/src/styles/ops.css:215`
- `frontend/src/styles/ops.css:219`
- `frontend/src/styles/ops.css:220`
- `frontend/src/styles/ops.css:230`
- `frontend/src/styles/ops.css:237`
- `frontend/src/styles/ops.css:238`
- `frontend/src/styles/ops.css:267`
- `frontend/src/styles/ops.css:284`
- `frontend/src/styles/ops.css:319`
- `frontend/src/styles/ops.css:341`
- `frontend/src/styles/ops.css:347`
- `frontend/src/styles/ops.css:365`
- `frontend/src/styles/ops.css:392`
- `frontend/src/styles/ops.css:393`
- `frontend/src/styles/ops.css:471`
- `frontend/src/styles/ops.css:476`
- `frontend/src/styles/ops.css:530`
- `frontend/src/styles/ops.css:531`
- `frontend/src/styles/ops.css:539`
- `frontend/src/styles/ops.css:540`
- `frontend/src/styles/ops.css:573`
- `frontend/src/styles/ops.css:574`
- `frontend/src/styles/ops.css:580`
- `frontend/src/styles/ops.css:581`
- `frontend/src/styles/ops.css:611`
- `frontend/src/styles/ops.css:633`
- `frontend/src/styles/ops.css:650`
- `frontend/src/styles/ops.css:656`
- `frontend/src/styles/ops.css:676`
- `frontend/src/styles/ops.css:679`
- `frontend/src/styles/ops.css:725`
- `frontend/src/styles/ops.css:742`
- `frontend/src/styles/ops.css:743`
- `frontend/src/styles/ops.css:749`
- `frontend/src/styles/ops.css:768`
- `frontend/src/styles/ops.css:769`
- `frontend/src/styles/ops.css:774`
- `frontend/src/styles/ops.css:775`
- `frontend/src/styles/ops.css:806`
- `frontend/src/styles/ops.css:824`
- `frontend/src/styles/ops.css:825`
- `frontend/src/styles/ops.css:902`
- `frontend/src/styles/ops.css:903`
- `frontend/src/styles/ops.css:961`
- `frontend/src/styles/ops.css:967`
- `frontend/src/styles/ops.css:978`
- `frontend/src/styles/ops.css:979`
- `frontend/src/styles/ops.css:1149`
- `frontend/src/styles/ops.css:1150`
- `frontend/src/styles/ops.css:1229`
- `frontend/src/styles/ops.css:1230`
- `frontend/src/styles/ops.css:1488`
- `frontend/src/styles/ops.css:2060`
- `frontend/src/styles/ops.css:2302`
- `frontend/src/styles/ops.css:2778`
- `frontend/src/styles/ops.css:2779`
- `frontend/src/styles/ops.css:2789`
- `frontend/src/styles/ops.css:2790`
- `frontend/src/styles/ops.css:2795`
- `frontend/src/styles/ops.css:2796`
- `frontend/src/styles/ops.css:2801`
- `frontend/src/styles/ops.css:2802`

### frontend/src/core/icons.ts (62)

- `frontend/src/core/icons.ts:158`
- `frontend/src/core/icons.ts:159`
- `frontend/src/core/icons.ts:160`
- `frontend/src/core/icons.ts:161`
- `frontend/src/core/icons.ts:162`
- `frontend/src/core/icons.ts:163`
- `frontend/src/core/icons.ts:164`
- `frontend/src/core/icons.ts:165`
- `frontend/src/core/icons.ts:166`
- `frontend/src/core/icons.ts:167`
- `frontend/src/core/icons.ts:168`
- `frontend/src/core/icons.ts:169`
- `frontend/src/core/icons.ts:170`
- `frontend/src/core/icons.ts:171`
- `frontend/src/core/icons.ts:172`

### frontend/src/styles/apps.css (50)

- `frontend/src/styles/apps.css:2402`
- `frontend/src/styles/apps.css:2604`
- `frontend/src/styles/apps.css:2648`
- `frontend/src/styles/apps.css:2650`
- `frontend/src/styles/apps.css:2653`
- `frontend/src/styles/apps.css:2654`
- `frontend/src/styles/apps.css:2656`
- `frontend/src/styles/apps.css:2660`
- `frontend/src/styles/apps.css:2677`
- `frontend/src/styles/apps.css:2678`
- `frontend/src/styles/apps.css:2679`
- `frontend/src/styles/apps.css:2694`
- `frontend/src/styles/apps.css:2700`
- `frontend/src/styles/apps.css:2701`
- `frontend/src/styles/apps.css:3610`
- `frontend/src/styles/apps.css:3826`
- `frontend/src/styles/apps.css:4216`
- `frontend/src/styles/apps.css:4217`
- `frontend/src/styles/apps.css:4236`
- `frontend/src/styles/apps.css:4240`
- `frontend/src/styles/apps.css:4250`
- `frontend/src/styles/apps.css:4255`
- `frontend/src/styles/apps.css:4485`
- `frontend/src/styles/apps.css:4499`
- `frontend/src/styles/apps.css:4676`
- `frontend/src/styles/apps.css:4677`
- `frontend/src/styles/apps.css:4686`
- `frontend/src/styles/apps.css:4687`
- `frontend/src/styles/apps.css:4691`
- `frontend/src/styles/apps.css:4695`
- `frontend/src/styles/apps.css:4696`
- `frontend/src/styles/apps.css:4718`
- `frontend/src/styles/apps.css:4726`
- `frontend/src/styles/apps.css:4727`
- `frontend/src/styles/apps.css:4731`
- `frontend/src/styles/apps.css:4732`
- `frontend/src/styles/apps.css:4751`
- `frontend/src/styles/apps.css:4755`
- `frontend/src/styles/apps.css:4761`
- `frontend/src/styles/apps.css:4765`
- `frontend/src/styles/apps.css:4781`
- `frontend/src/styles/apps.css:4788`
- `frontend/src/styles/apps.css:4789`
- `frontend/src/styles/apps.css:4795`
- `frontend/src/styles/apps.css:4796`
- `frontend/src/styles/apps.css:4820`
- `frontend/src/styles/apps.css:4832`
- `frontend/src/styles/apps.css:4839`
- `frontend/src/styles/apps.css:4845`

### frontend/src/core/appearance.ts (21)

- `frontend/src/core/appearance.ts:197`
- `frontend/src/core/appearance.ts:198`
- `frontend/src/core/appearance.ts:199`
- `frontend/src/core/appearance.ts:200`
- `frontend/src/core/appearance.ts:201`
- `frontend/src/core/appearance.ts:202`
- `frontend/src/core/appearance.ts:203`
- `frontend/src/core/appearance.ts:204`
- `frontend/src/core/appearance.ts:205`
- `frontend/src/core/appearance.ts:206`
- `frontend/src/core/appearance.ts:226`

### frontend/src/styles/controls.css (11)

- `frontend/src/styles/controls.css:238`
- `frontend/src/styles/controls.css:518`
- `frontend/src/styles/controls.css:1038`
- `frontend/src/styles/controls.css:1043`
- `frontend/src/styles/controls.css:1086`
- `frontend/src/styles/controls.css:1372`
- `frontend/src/styles/controls.css:1373`
- `frontend/src/styles/controls.css:1472`
- `frontend/src/styles/controls.css:1482`
- `frontend/src/styles/controls.css:1483`
- `frontend/src/styles/controls.css:1487`

### frontend/src/core/appearance-editor.ts (8)

- `frontend/src/core/appearance-editor.ts:68`
- `frontend/src/core/appearance-editor.ts:69`
- `frontend/src/core/appearance-editor.ts:70`
- `frontend/src/core/appearance-editor.ts:71`
- `frontend/src/core/appearance-editor.ts:72`
- `frontend/src/core/appearance-editor.ts:73`
- `frontend/src/core/appearance-editor.ts:74`
- `frontend/src/core/appearance-editor.ts:75`

### frontend/src/shell/brand.ts (6)

- `frontend/src/shell/brand.ts:26`
- `frontend/src/shell/brand.ts:27`
- `frontend/src/shell/brand.ts:55`

### frontend/src/core/wallpaper-crop.ts (1)

- `frontend/src/core/wallpaper-crop.ts:77`
