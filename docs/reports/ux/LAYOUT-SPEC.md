# Astermon 0.16.1 Layout Specification

## 1. Entities and Vocabulary

All navigation labels, headers, and copy use three distinct entity words:

* **Hub**: The control-plane server process only (database, SSE stream, Ops Agent runtime, release check). Never displays host OS metrics.
* **Node**: A managed server running `astermon-node`, including the co-located local node on the Hub host.
* **Fleet**: All enrolled nodes aggregated together. Never mixes Hub process metrics into fleet totals.

## 2. Grid, Spacing, and Type Scale

Tokens are defined in `frontend/src/styles/tokens.css` (no external fonts, CDNs, or remote assets):

* **Spacing scale (4 px base):** `--space-1` (4 px), `--space-2` (8 px), `--space-3` (12 px), `--space-4` (16 px), `--space-5` (20 px), `--space-6` (24 px), `--space-8` (32 px).
* **Type scale:** `--font-sans` (`system-ui`, `-apple-system`, `BlinkMacSystemFont`, `"Segoe UI"`, `Roboto`, `sans-serif`), `--font-mono`, `--font-size` (14 px), `--font-size-sm` (13 px), `--font-size-xs` (12 px). Page titles `18 px` (600), section titles `14 px` (600), stat values `22 px` (700, `tabular-nums`). The floor is 12 px: no text is smaller in either theme.
* **Grid:**
  * Shell: 3-region layout (`48 px` top utility bar, collapsible left navigation rail, scrollable `#ops-main` workspace max-width `1360 px`).
  * Stat tiles: `repeat(auto-fit, minmax(175px, 1fr))` with `--space-3` gap.
  * Radial gauges: `repeat(auto-fit, minmax(175px, 1fr))` on desktop, `2` columns (`minmax(0, 1fr)`) at `<= 480 px`.
  * Card grids (Hub, Overview): `repeat(auto-fit, minmax(260px, 1fr))`.

## 2a. Proportion and Inset Rules

These rules are checked by `scripts/e2e/visual-sanity.mjs` at 390, 768, 1024 and 1440 px in both themes. They are never relaxed to make a run pass; the CSS or markup is fixed instead.

* **Text inset:** text keeps at least 8 px to every clipped edge of its container. Panels, table cells and buttons use an 8 px inset on all sides.
* **Inline gap:** inline text pieces (badge, icon and label) stay at least 4 px apart.
* **Line-height:** wrapped text uses `line-height` of at least 1.4. Stat values are set to 1.4 so a wrapped value does not crowd the line above.
* **Card rows:** cards in one row share a height (`align-items: stretch`), so a taller tile does not leave a ragged row.
* **Control height:** `--control-h` is 36 px and `--control-h-sm` is 36 px; on mobile every control is at least 44 px.
* **Truncation:** a cell that must stay one line uses `text-overflow: ellipsis` and a `max-width` (`220px` for `.ops-truncate`). Text never clips without an ellipsis.
* **Documented deviations:** indicator dots and icons under 32 px use the 4 px inset (decorative marks, not text); inline prose links are exempt from the 44 px touch target (WCAG 2.5.8). Both are recorded in `DEVIATIONS.md`.

## 2b. Colour Tokens and Theme Parity

* Colour lives in `frontend/src/styles/theme.css` and `tokens.css`. Both themes define every semantic token; there is no token that only one theme defines.
* Status foreground tokens, per theme: `--ok-fg` (light `#1c7a42`, dark `#5cd692`), `--warning-fg` (light `#7a5300`, dark `#f0c46a`), `--danger-fg` (light `#b02f2f`, dark `#f08a8a`). Each reaches at least 4.5:1 on its badge background.
* Accent: `--accent` and `--accent-fg` have defaults for both themes, so a fresh profile never renders an unstyled accent.
* Theme parity is verified by toggling `data-theme` on the same DOM (no reload) and comparing geometry, DOM and accessible names between light and dark. Accessible names are normalised so live telemetry digits do not look like a change.
* Colour literal debt: 653 literals outside `tokens.css` remain in 11 files (`node scripts/lint-tokens.mjs`). They are tracked in `AUDIT-0.16.1.md` and are not yet wired to CI.

## 3. Breakpoints

* **390 px (mobile):** Left rail hidden behind drawer toggle (`Menu`); sticky bottom navigation bar (`Overview`, `Fleet`, `Ops Agent`, `Approvals`); minimum `44 px` touch targets on interactive controls; zero horizontal overflow; tables wrap or scroll inside `.ui-table-wrap`.
* **768 px (tablet):** Left rail hidden behind drawer toggle or compact rail; 2-column card grids.
* **1024 px (compact desktop):** Icon-only `60 px` left rail (`216 px` expanded above `1024 px`).
* **1440 px (desktop):** Full `216 px` left rail, top bar with Hub health pill, Quick Jump (`/`) and Refresh, optional `380 px` Ops Agent side drawer.

## 4. Component Anatomy and States

Reusable foundation components live in `frontend/src/ui/`:

* **Page Header (`.ui-page-header`):** Title (`h1`), optional entity/scope pill, 1-line subtitle, and right-aligned action buttons.
* **Card (`.ui-card`):** `1px solid var(--border)` on `--surface`, `--radius-lg` (`10 px`), `--space-4` padding, optional header row (`title` + status pill / actions).
* **Stat Tile (`.ui-stat-tile`):** Label with optional hover/focus tooltip (`title` / `aria-describedby`), primary `tabular-nums` value, secondary detail line, optional semantic status tint.
* **Section (`.ui-section`):** Sentence-case `h2` heading, 1-line description, and content slot.
* **Segmented Control (`.ui-segmented`):** `role="tablist"` / `radiogroup` with `aria-pressed` / `aria-selected` buttons, `44 px` min-height on mobile.
* **Tabs (`.ui-tabs`):** Keyboard-navigable `role="tablist"` with `ArrowLeft` / `ArrowRight` support and active underline indicator.
* **Drawer (`.ui-drawer`):** Slide-in right panel with backdrop, `Escape` to close, focus restoration, `role="dialog"`, `aria-modal="true"`.
* **Row Action Menu (`.ui-row-menu`):** Trigger button (`...`) opening a positioned menu (`role="menu"`) with `Escape` and outside-click dismissal.
* **Empty State (`.ui-empty`), Inline Notice Banner (`.ui-banner`), Status Pill (`.ui-pill`):** Status pills always pair an icon or text label with color (never color alone).
* **Skeleton (`.ui-skeleton`) & Toast (`.ui-toast`):** Shimmer placeholder and bottom-right polite live-region notifications.

**State Rules:**

* **Loading:** Render `.ui-skeleton` placeholders matching final card geometry (no layout jump).
* **Empty:** Render `.ui-empty` with plain-language explanation and primary action when applicable.
* **Error:** Render `.ui-banner` (`danger`) with actual error reason and a Retry button.
* **Stale:** Render `.ui-banner` (`warning`) with `Updated N ago`; stale gauges show a dashed track and `Stale` badge.

## 5. Route-Derived Scope and Single Refresh Policy

* Scope is derived strictly from the URL hash (`#/overview`, `#/fleet`, `#/nodes/:id`, `#/nodes/:id/monitor`, `#/hub`, `#/agent`, `#/approvals`, `#/audit`, `#/settings/:section`). No independent taskbar scope selector can disagree with the active route.
* A single shell-level refresh controller coordinates SSE updates and polling, displaying `"Updated N seconds ago"` in the top bar (no per-widget competing timers).

## 6. Per-Screen Wireframes

### Overview (`#/overview`)

```text
+------------------------------------------------------------------+
| Overview                              Updated 4s ago | [Refresh] |
+------------------------------------------------------------------+
| [ Online: 2 ]  [ Attention: 1 ]  [ Offline: 0 ]  [ Approvals: 1 ] |
+------------------------------------------------------------------+
| Attention (sorted by severity)                                   |
| [Warning] web-01: Memory at 86% (threshold 85%)  -> [Inspect]    |
+------------------------------------------------------------------+
| Recent Activity                                                  |
| * 2m ago  admin approved service.restart on web-01               |
+------------------------------------------------------------------+
```

### Fleet (`#/fleet`)

```text
+------------------------------------------------------------------+
| Fleet                                             [+ Add Node]   |
| Managed servers running astermon-node and sending heartbeats.    |
+------------------------------------------------------------------+
| [i] Nodes send signed heartbeats every 15s. Stale >45s, Off >90s.|
| [ All (3) | Online (2) | Attention (1) | Offline (0) ] [Search ] |
+------------------------------------------------------------------+
| Node     | Status  | CPU | Mem | Disk      | Version | Actions   |
| web-01   | Online  | 14% | 52% | / 41%     | 0.15.1  | [...]     |
+------------------------------------------------------------------+
```

Clicking a row navigates to `#/nodes/:id`. Clicking `+ Add Node` opens the enrollment drawer.

### Node Detail (`#/nodes/:id` and `#/nodes/:id/monitor`)

```text
+------------------------------------------------------------------+
| <- Fleet   web-01 [Online]                  v0.15.1 | [Actions]  |
| [Overview] [Monitor] [Services] [Approvals] [Activity] [Settings]|
+------------------------------------------------------------------+
| (Monitor tab: 5 backend-driven radial gauges + history rollups)  |
| [CPU] [Memory] [Swap] [Disk] [Load]                              |
+------------------------------------------------------------------+
```

### Hub (`#/hub`)

```text
+------------------------------------------------------------------+
| Hub Control Plane                                                |
| Control plane process only (not a managed node).                 |
+------------------------------------------------------------------+
| [Local Node Banner -> Open Local Node]                           |
| [Hub Health] [Database & WAL] [SSE & Rollups] [LLM Sidecar]      |
| [Public URL & TLS] [Release Status & Upgrade Instructions]       |
+------------------------------------------------------------------+
```

### Ops Agent (`#/agent`)

```text
+------------------------------------------------------------------+
| Ops Agent                                   Model: deepseek-chat |
| Read-only inspection runs directly; mutations require approval.  |
+------------------------------------------------------------------+
| Conversations | Thread + Prompt input (with visible labels)      |
|               | Example prompts | Safety & Approval Rules card   |
+------------------------------------------------------------------+
```

### Audit (`#/audit`)

```text
+------------------------------------------------------------------+
| Audit Log                                                        |
+------------------------------------------------------------------+
| Chain integrity: [Verified / Not verified / Unavailable + reason]|
| Filters: [Actor v] [Action v] [Node v] [Time Range v] [Apply]    |
| Event table (Timestamp | Actor | Action | Node | Outcome)        |
+------------------------------------------------------------------+
```

### Approvals (`#/approvals`) and Settings (`#/settings/:section`)

Standard `.ui-page-header`, `.ui-segmented` filter, `.ui-card` list/forms, and `.ui-empty` / `.ui-banner` states.

## 7. Motion

* Subtle CSS-only transitions (`150 ms` to `250 ms` ease-out) for route fade-in, drawer slide, toast entrance, gauge arc `stroke-dashoffset` easing, skeleton shimmer, and button hover/focus.
* `@media (prefers-reduced-motion: reduce)` disables all non-essential transitions and animations.
