# Phase 3 Visual Design Notes (`0.14.0`)

## Reference

- **Source:** `https://github.com/heydamir/unslop` (shallow clone outside repo, read-only reference; no scripts executed, no files copied).
- **Commit SHA:** `8091f22aaf303843caf45528541f746b4767e3de`

## Direction (Derived from `docs/reports/ux/UX.md`)

- **Product:** Self-hosted hub-and-node operations console for monitoring fleets, diagnosing incidents, and approving signed node actions.
- **Character:** Calm, exact, legible under incident pressure.
- **World:** Technical instruments and shift handoff logs (graphite/slate neutrals with a single quiet accent and restrained semantic status colors).
- **Moments:** Fleet Overview attention queue and Node Monitor telemetry charts/gauges.
- **Signature:** Live status dot (`online`, `stale`, `offline`) paired with explicit data age (`Updated Xs ago` / `Cached Xm ago`).

## Audit Findings in Current Frontend Styles

1. **Unresolved token fallbacks in `frontend/src/styles/ops.css`:**
   - References `var(--panel, #ffffff)` which is not defined in `tokens.css` (`--surface` is the canonical card/panel token).
   - Hardcoded dark-only or light-only hex colors (`#2785d8`, `#dc2626`, `#d97706`, `#93c5fd`, `#86efac`, `#fcd34d`) in `.ops-node-badge`, `.fleet-overview-stat.*`, `.ops-attn--*`, `.ops-tab.is-active`, `.ops-jump-item`, and `.ops-status-dot.*` cause low contrast in light mode or bypass theme switching.
2. **Missing explicit scale tokens in `frontend/src/styles/tokens.css`:**
   - Added `--space-1` through `--space-8` (4px grid), `--font-sans` and `--font-mono` (system-only, zero external fonts), and `--motion-fast` / `--motion-normal` (with `prefers-reduced-motion: reduce`).
3. **Typography and chrome polish:**
   - `.ops-section-title` used uppercase + `opacity: 0.75`; switched to sentence case with `color: var(--text-faint)` for crisp contrast.
   - Added explicit `:focus-visible` outlines (`2px solid var(--focus-ring)`) on all shell navigation items, tabs, bottom nav items, and jump-list items.
   - Standardized empty, loading, error, stale, and offline state surfaces using semantic tokens (`--surface-inset`, `--warning-soft`, `--danger-soft`, `--border`).

## Bundle Size Budget

- **Baseline (`0.13.0`):** `index.html` `4.14 kB` (`1.92 kB` gzip), CSS `214.95 kB` (`40.17 kB` gzip), JS `456.43 kB` (`133.62 kB` gzip).
- **After Phase 3 (`0.14.0`):** `index.html` `4.14 kB` (`1.92 kB` gzip), CSS `216.12 kB` (`40.30 kB` gzip, `+0.13 kB` gzip), JS `456.43 kB` (`133.62 kB` gzip, `+0 B`).
