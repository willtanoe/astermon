# Test Mapping for 0.15.0

## `scripts/e2e/monitor.mjs`

| Old assertion | New assertion | Reason |
| --- | --- | --- |
| `(document.querySelector(".monitor-app")?.textContent \|\| "").includes("CPU")` | `document.querySelectorAll('.monitor-app [role="meter"]').length === 5` plus `aria-label` checks for `CPU:`, `Memory:`, `Swap:`, `Disk:`, `Load:` and `390px` viewport zero horizontal overflow check | Node Resource Monitor summary cards for CPU, Memory, Swap, Disk, and Load were replaced by accessible `[role="meter"]` SVG radial gauges. |
| `(document.querySelector(".monitor-app")?.textContent \|\| "").includes("not reported by this agent version")` | `meters === 5 && (txt.includes("not reported by this agent version") \|\| txt.includes("Offline") \|\| txt.includes("agent_too_old"))` | Legacy `0.9.0` node (`node_pw_old`) now renders 5 radial gauges in `offline`/`agent_too_old` state alongside the Uptime card's absent-metric text. |
