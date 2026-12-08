# Astermon UX Specification

**Status:** Revised Draft for Implementation  
**Target Audience:** Coding agents and engineers implementing the Astermon web UI (`frontend/`), Hub backend (`src/`), and node agent (`crates/astermon-node/`, `crates/astermon-proto/`)  
**Scope:** Information architecture, navigation, Hub/Node separation, telemetry contracts, screen specifications, action security UX, glossary, benchmarks, phased migration, and bug findings. Visual styling (colors, typography, CSS tokens) and implementation code are excluded. Status semantics (`ok`, `warning`, `critical`, `neutral`) are specified where behavior depends on them.

---

## 0. Product Context, Hub vs. Node Separation, and Constraints

### Core Architecture & Trust Root

- **Single-Binary Hub:** Rust/Axum server with embedded web UI, SQLite database, and SSE event stream.
- **Trust Boundary:** The Hub is the trust root and never executes node tools directly. Nodes connect via outbound WebSocket and verify Ed25519-signed action envelopes against an allowlist (`policy.toml`). Approvals are single-use and human-only (`admin` role; `src/auth/mod.rs` defines only `Admin` and `User` roles). Model/MCP tokens can never approve actions.
- **Users:** One primary sysadmin managing a small fleet (currently 2 nodes: the hub host running a local agent, plus one webhost; target: tens of nodes), assisted by an Ops Agent (LLM) that can propose actions.

### Strict Separation: Hub vs. Local Node vs. Managed Fleet

The current UI mixes Hub control-plane health with Hub host OS metrics (via `/api/monitor/snapshot`) and node telemetry. This creates a false parallel telemetry path. Going forward:

1. **Hub Scope (`hub`)** covers **only** Hub process and control-plane health: SQLite status, SSE stream health, Ops Agent LLM sidecar/budget, and Hub release version. **Remove** all machine metrics (OS, CPU, disk, host memory) and `/api/monitor/snapshot` as a parallel source from Hub scope.
2. **Local Node Scope (`node:<local_id>`)** is how the Hub host's machine metrics (CPU, memory, mounts, network, systemd units) are viewed, through its co-located `astermon-node` agent.
3. **Fallback when no local node is enrolled:** Hub scope and Overview display: `"Hub machine metrics unavailable: enroll the local node agent to monitor this host."` Never fall back to a second host-metrics API.
4. **Fleet Scope (`fleet`)** aggregates all enrolled nodes (including the local node on the hub host) and never mixes Hub process metrics into fleet averages.

### Hard Constraints

- Zero external fonts, CDNs, or remote assets.
- Full functionality at **1440x900** (desktop), **1024x768** (compact desktop), and **390x844** (mobile).
- All core tasks must be **keyboard-only operable**.
- Existing core client/server logic (`frontend/src/core/scope.ts`, `frontend/src/core/sse.ts`, approval endpoints, signed Ed25519 envelope flow) must be preserved, not rewritten.
- **Telemetry rules:** Routine metrics arrive via `HeartbeatMetrics` (no signed envelope, no audit row per read). Older agents omitting fields display `"n/a"` (never `0`). Updates come from background release checks. Manual refresh is rate-limited.

---

## 1. Prioritized Jobs-to-be-Done (JTBD)

In an ops tool where an LLM proposes system actions, **Audit (`D`) is part of the core trust model**, not an afterthought. Raising `Updates (E)` above `Audit (D)` would only reflect temporary migration friction while upgrading older agents. The long-term priority order is **`A -> B -> C -> D -> E -> F`**:

| Priority | ID | Job-to-be-Done | Frequency / Urgency | Primary Surface |
| :--- | :--- | :--- | :--- | :--- |
| **P1** | **A** | Know whether the fleet is healthy and what needs action right now (full disk, offline/stale node, failed services, pending approvals, available updates). | Every visit (first 5 seconds) | **Overview** (Landing) & **Fleet** |
| **P2** | **B** | Diagnose a single node (CPU, load/core, memory, swap thrashing, worst real mount, network, failed units, and on-demand deep inspection). | High (on alert or anomaly) | **Monitor (Node Detail)** |
| **P3** | **C** | Ask Ops Agent to investigate or propose a fix, and safely approve or deny actions with deterministic Hub-rendered impact and rollback info. | Medium-High (incident & ops) | **Ops Agent** & **Approvals** |
| **P4** | **D** | Audit actions and verify integrity (inspect what Ops Agent or admin ran, filter by node/tool/event, verify hash chain). | Core trust loop (post-action & incident) | **Audit** |
| **P5** | **E** | Keep Hub and all nodes up to date (check release status, verify helper readiness, execute `node.self_update` safely). | Periodic (weekly / release) | **Updates** |
| **P6** | **F** | Add, rename, or revoke nodes and manage enrollment tokens. | Infrequent (onboarding / decommission) | **Fleet > Add Node** & **Node Actions** |

---

## 2. Evaluation of the Window / Desktop Metaphor & Phased Migration

### Honest Trade-Offs

| Dimension | Desktop / Window Metaphor (Current) | Standard Responsive Ops Shell (Target) |
| :--- | :--- | :--- |
| **Triage Speed (JTBD A)** | **Fails.** Floating windows overlap and hide critical alerts and approval badges behind active windows (observed in `docs/images/resource-monitor.png` and `approvals.png`). | **Fast.** Single primary workspace with persistent navigation badges (pending approvals, critical alerts) always visible. |
| **Viewport Efficiency** | **Poor.** Wallpaper, window titlebars, and taskbar consume ~25-35% of screen area; nested scrollbars appear inside fixed-height windows. | **High.** Full-bleed workspace, single primary scroll container, sticky table headers. |
| **Mobile (390x844)** | **Broken.** Dragging, resizing, desktop icons, and multi-item taskbars fail on touch viewports. | **Native.** Collapsible drawer + bottom navigation bar; tables convert to stacked cards. |
| **Keyboard-Only Ops** | **High friction.** Window focus cycling and z-index stacking break predictable tab order. | **Predictable.** Landmark navigation, `Ctrl+K` / `/` quick jump, linear tab flow. |
| **Mental Model** | **Hub-biased.** Permanent desktop widgets (`System Health`, `CPU & Memory`) are pinned to the Hub host. | **Fleet-first.** Landing is Fleet Overview; Hub is strictly control-plane health. |

### Recommendation & Resolved Design Decisions

1. **Replace** the floating window metaphor completely with a standard responsive ops shell. On desktop (`1440x900`), provide an optional **Ops Agent side drawer** so the user can chat with Ops Agent while viewing Node Detail without overlapping windows.
2. **Default Landing Page:** `/overview` (Attention-First Landing).
3. **SQLite Telemetry Retention:** **7 days** of 1-minute downsampled rollups (auto-pruned).

### Migration Cost & Phased Rollout

Replacing the window shell is **High cost if done as a single big-bang**, because the repository has 8+ Rust E2E integration suites (`tests/*.rs`), window/desktop harness tests (`frontend/tests/window-*.test.ts`, `taskbar.test.ts`, `desktop-space.test.ts`, `widgets.test.ts`, `icon-layout.test.ts`, `boot-splash.test.ts`, `fullscreen.test.ts`), and 100+ unit tests.

**Routing Choice:** Use **Hash routing (`#/overview`, `#/nodes/:id/monitor`)** for the shell migration. History-API routing (`/nodes/:id/monitor`) requires adding an SPA fallback to the Axum static asset handler and risks colliding with API/asset paths; hash routing works immediately with zero Axum static-handler changes and full deep-link support.

**Recommended 3-Stage Rollout:**

- **Stage 1 (Data & Telemetry First):** Add new `HeartbeatMetrics` fields, Hub Attention engine (`[New - Backend]`), deterministic approval templates (`[New - Backend/Frontend]`), Hub health endpoint (`/api/hub/health` `[New - Backend]` covering DB/WAL size, SSE client count, sidecar health), SQLite 1m rollup table (`[New - Backend]`), and Resource Monitor fixes (subtitles, axes, pseudo-fs filtering, data-honesty states) *inside the existing UI*.
- **Stage 2 (Shell & Router Second):** Build the responsive ops shell + hash router, mount existing app views, add the permanent top-bar Hub health indicator, retire `wm.ts` / `desktop*.ts` / `widgets.ts`, and update the window-dependent tests and E2E harnesses.
- **Stage 3 (Visual Polish Third):** Apply typography, spacing, and visual design tokens.

---

## 3. Attention-First Landing View, Navigation & Cross-Screen Context

### Navigation Model

- **Primary Rail (1440x900: expanded 220px; 1024x768: 56px icon rail; 390x844: sticky bottom bar for top 4 + drawer for rest):**
  1. `Overview` (`#/overview`) `[New - Frontend]`
  2. `Fleet` (`#/fleet`, includes `Nodes` & `Node Updates` tabs) `[Exists]`
  3. `Monitor` (`#/monitor`, `#/nodes/:id/monitor`) `[Exists - Reworked]`
  4. `Ops Agent` (`#/agent`) `[Exists]`
  5. `Approvals` (`#/approvals`, with live pending badge) `[Exists]`
  6. `Audit` (`#/audit`) `[Exists]`
  7. `Hub` (`#/hub`, Hub process health + Hub updates) `[New - Frontend]`
  8. `Control Panel` (`#/settings/:section`) `[Exists]`
- **Top Utility Bar:**
  - **Global Scope Selector:** `Fleet` | `Hub` | `Node: <label>`
  - **Permanent Hub Health Indicator:** `Hub: ok` or `Hub: 1 issue` (clickable shortcut directly to `#/hub`), always visible even when default landing is Fleet-scoped so sidecar/DB/Hub-update issues are never hidden. `[New - Frontend]`
  - **Quick Jump (`/` or `Ctrl+K`):** `[New - Frontend]`
  - **Live SSE + Data Age indicator + `Refresh`** (with rate-limit cooldown), User menu.

### Global Scope Behavior on Every Screen

| Screen | `Fleet` | `Node: <id>` | `Hub` |
| :--- | :--- | :--- | :--- |
| **Overview** | Fleet-wide attention queue, online/degraded/offline counts, recent activity. | Node-focused summary, node alerts/approvals, link back to Fleet. | Hub process health ONLY (SQLite/WAL, SSE, LLM sidecar/budget, Hub release) + local-node prompt if un-enrolled. |
| **Fleet** | Full node table (`Nodes` tab) + node update matrix (`Node Updates` tab). | Highlights/filters to `<id>` with `"Clear node filter"` chip. | Redirect/banner: `"Fleet scope is for managed nodes only. Hub health and Hub updates live in #/hub."` |
| **Monitor** | Fleet ranking & comparison (Section 4d). | Full Node Detail telemetry & trends + `Updates` tab (Section 4a-4c). | Redirect/banner pointing to `#/hub` (no OS/disk/mem machine metrics in Hub scope). |
| **Ops Agent** | Read-only fleet queries; mutating proposals require choosing a target node. | Scoped to `<id>` for diagnostics and proposals. | Read-only Hub context; explains Hub executes no node tools. |
| **Approvals** | All pending/recent approvals across fleet. | Pre-filtered to `nodeId = <id>` with `"Show all"` chip. | Notice + `"Switch to Fleet"` link. |
| **Audit** | All fleet audit rows. | Pre-filtered to `nodeId = <id>`. | Hub activity / all rows with filter chip. |
| **Hub (`#/hub`)** | Always Hub-scoped (process health + Hub updates); displays `"Scope: Hub"` badge. | Same explicit `"Hub-only"` badge. | Native scope. |
| **Control Panel** | Displays `"Scope: Hub (global settings)"` badge. | Same `"Hub-only"` badge. | Native scope. |

### Drill-Down & Cross-Screen Context

- **Drill-Down:** `Overview (Attention item)` or `Fleet (Row)` -> `Monitor (#/nodes/:id/monitor)` -> `Deep Inspection Panel` or `Node Updates` tab.
- **Cross-Screen Context:** Selecting Node X exposes one-click jumps updating both hash URL and `scope.ts`: `#/nodes/:id/monitor`, `#/nodes/:id/monitor?tab=updates`, `#/agent?node=:id`, `#/approvals?node=:id`, `#/audit?node=:id`.

### Landing View Text Wireframes (Attention-First)

#### 1440x900 (Desktop)

```text
+-----------------------------------------------------------------------------------+
| ASTERMON  Scope: [ Fleet (All nodes) v ]  [Hub: ok]  [ / Jump to node or view ]   |
|                                          Live (SSE) - Data age: 6s  [Refresh]     |
+------------------+----------------------------------------------------------------+
| > Overview       | FLEET OVERVIEW                                                 |
|   Fleet      (2) |                                                                |
|   Monitor        | +--------------+ +--------------+ +--------------+ +-----------+ |
|   Ops Agent      | | NODES        | | ATTENTION    | | APPROVALS    | | UPDATES   | |
|   Approvals  (1) | | 1 / 2 online | | 2 critical   | | 1 pending    | | Hub: ok   | |
|   Audit          | | 1 offline    | | 0 warning    | | exp 8m 42s   | | Nodes: 1  | |
|   Hub            | +--------------+ +--------------+ +--------------+ +-----------+ |
|   Control Panel  |                                                                |
|                  | NEEDS ATTENTION (sorted: Critical -> Warning -> Action -> Info)|
|                  | +------------------------------------------------------------+ |
|                  | | [CRITICAL] hub-host - Disk / at 98% (0.8 GiB free)         | |
|                  | | Data age: 12s - Threshold >= 90%                           | |
|                  | | [Open Monitor] [Ask Ops Agent]                             | |
|                  | +------------------------------------------------------------+ |
|                  | | [CRITICAL] web-01 - Node offline (last seen 14m ago)       | |
|                  | | Last known: Disk / 64%, 1 failed unit (nginx.service)      | |
|                  | | [Open Monitor] [View Audit]                                | |
|                  | +------------------------------------------------------------+ |
|                  | | [ACTION] web-01 - Pending approval: service_reload (Low)   | |
|                  | | Reload nginx.service - Proposed by Ops Agent - Exp 8m 42s  | |
|                  | | [Review & Decide ->]                                       | |
|                  | +------------------------------------------------------------+ |
|                  | | [INFO] web-01 - Agent update available: v0.10.2 -> v0.10.4 | |
|                  | | Self-update helper: ready - Checked 12m ago                | |
|                  | | [Open Fleet Node Updates ->]                               | |
|                  | +------------------------------------------------------------+ |
|                  |                                                                |
|                  | RECENT ACTIVITY (last 5 events)                                |
|                  | - 2m ago   web-01    Ops Agent proposed service_reload         |
|                  | - 18m ago  hub-host  Disk / crossed 90% threshold              |
+------------------+----------------------------------------------------------------+
```

#### 1024x768 & 390x844

- **1024x768:** Rail collapses to 56px icons; top bar keeps `[Hub: ok/issue]` pill visible; KPI strip wraps 2x2; attention row buttons wrap cleanly without horizontal scroll.
- **390x844:** Top bar with `[=]`, Scope dropdown, `[Hub: ok]` pill, and Refresh; 2x2 KPI grid (Updates card still splits `Hub: ...` and `Nodes: ...` on two labeled lines); stacked attention cards; sticky bottom bar (`Overview`, `Fleet`, `Agent`, `Approvals(1)`).

---

## 4. Resource Monitor & Node Detail (Core Specification)

### 4a. Metric Inventory: Current State vs. Target Linux Telemetry

#### Verified Codebase Findings

- `HeartbeatMetrics` (`crates/astermon-proto/src/protocol.rs`, `crates/astermon-node/src/tools.rs`) currently sends only: `os_short`, `kernel_short`, `arch`, `cores`, `uptime_secs`, `load1`, `load5`, `load15`, `mem_total_kb`, `mem_used_percent`, `swap_total_kb`, `swap_used_kb`, `self_update_helper_ready`.
- `cpu_percent`, `mounts`, `network`, and `failed_units` are **not** in `HeartbeatMetrics`, causing `"not reported by this agent version"` even on `0.10.4`.

#### Prioritized Target Inventory

1. **CPU & Saturation:** Total CPU%, breakdown (`user`, `system`, `iowait`, `steal`), per-core CPU% (detail), `load1/5/15`, and **load per core** (`load1 / cores`).
2. **Memory & Swap:** `used`, `available`, `cache/buffers`, `total`; swap `used`, `total`, and **swap in/out rate** (`si/so` KiB/s from `/proc/vmstat`).
3. **Storage (Real Mounts Only):** Filter out pseudo-filesystems (`efivarfs`, `tmpfs`, `devtmpfs`, `proc`, `sysfs`, `cgroup*`, `squashfs`, `udev`, `overlay` unless configured). Per mount: `mount`, `fs_type`, `used`, `total`, `free`, `used%`, `inode%`, plus `disk_read_bps` / `disk_write_bps`. **Glance metric:** **worst real mount** (highest `used%` among real non-pseudo mounts, not `/` only).
4. **Network (Non-Loopback):** Per interface: `rx_bps`, `tx_bps`, `rx_errors`, `tx_errors`, `rx_drops`, `tx_drops`, link state.
5. **Processes & Systemd:** `process_count`, `zombie_count`, `failed_units` (parsed from plain `systemctl list-units --failed --no-legend --plain`, **never** `--output=json` which is absent on EL8), and configurable **watchlist services** `[New - Backend]`.
6. **Host Identity & Hygiene:** `hostname`, `primary_ip`, `os_short`, `kernel_short`, `arch`, `uptime_secs`, `boot_time_ts`, `reboot_required`, `time_sync_status` (`synced` | `unsynced` | `unknown`). *(Note: `os_updates_pending` is excluded from Heartbeat because `dnf check-update` / `apt` is heavy and requires network; defer or place in Deep on-demand later.)*

### 4b. Telemetry Tiering Matrix

- **Glance:** Always visible in Fleet table, Overview, and Node header.
- **Detail:** Delivered by `HeartbeatMetrics` (no signed envelope, no audit row), shown in Node Detail.
- **Deep:** On-demand read-only signed action (`execute_signed_envelope`), audited, rate-limited, **user-triggered only**.

| Metric | Tier | Unit | Source | Status | Older Agent / Policy Behavior |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Online / Stale / Offline & Last Seen | Glance | enum + age | Hub WS state | `[Exists]` | Always available |
| `cpu_total_percent` | Glance | `%` | Heartbeat (`/proc/stat`) | `[New - Backend]` | `"n/a"` (agent too old) |
| `load1` & `load_per_core` | Glance | float / ratio | Heartbeat (`/proc/loadavg`) | `[Exists]` + derived | `"n/a"` |
| `mem_used_percent` (`used/total`) | Glance | `%` + GiB | Heartbeat (`/proc/meminfo`) | `[Exists]` | `"n/a"` |
| **Worst Real Mount** `used_percent` (+ mount & free) | Glance | `%` + GiB | Heartbeat (`statvfs` filtered) | `[New - Backend]` | `"n/a"` (or cached `disk_usage` with age) |
| `failed_units_count` | Glance | integer | Heartbeat (plain `list-units --failed`) | `[New - Backend]` | `"n/a"` |
| `cpu_breakdown` (`usr/sys/iowait/steal`) | Detail | `%` | Heartbeat (`/proc/stat`) | `[New - Backend]` | Breakdown hidden |
| `cpu_per_core[]` | Detail | `%[]` | Heartbeat (`/proc/stat`) | `[New - Backend]` | Collapsed `"n/a"` |
| `mem_available`, `mem_cached_buffers` | Detail | bytes | Heartbeat (`/proc/meminfo`) | `[New - Backend]` | Show `used/total` only |
| `swap_used/total` + `swap_in/out_bps` | Detail | bytes + KiB/s | Heartbeat (`/proc/meminfo`, `vmstat`) | `[Exists]` + `[New]` | `"n/a"` |
| `mounts[]` (real fs, sizes, `inode%`) | Detail | bytes + `%` | Heartbeat (`statvfs` filtered) | `[New - Backend]` | Fallback to `disk_usage` or `"n/a"` |
| `disk_read_bps` / `disk_write_bps` | Detail | B/s | Heartbeat (`/proc/diskstats`) | `[New - Backend]` | `"n/a"` |
| `net_interfaces[]` (`rx/tx_bps`, `err`, `drop`) | Detail | B/s + count | Heartbeat (`/proc/net/dev`) | `[New - Backend]` | `"n/a"` |
| `uptime_secs` + `boot_time_ts` | Detail | duration + ISO | Heartbeat (`/proc/uptime`, `stat`) | `[Exists]` + `[New]` | `"n/a"` |
| `process_count` + `zombie_count` | Detail | count | Heartbeat (`/proc`) | `[New - Backend]` | `"n/a"` |
| `failed_units[]` (`name`, `since_ts`) | Detail | list | Heartbeat (plain `systemctl`) | `[New - Backend]` | Fallback to `failed_units` tool or `"n/a"` |
| `watchlist_services[]` | Detail | list | Heartbeat (configured units) | `[New - Backend]` | Hidden if unconfigured |
| `reboot_required`, `time_sync_status` | Detail | bool / enum | Heartbeat (`/var/run/reboot-required`, `timedatectl`) | `[New - Backend]` | `"n/a"` |
| `top_processes` | **Deep** | table | Signed `top_processes` tool | `[Exists]` | Distinguish **not supported** vs **not allowed by node policy** |
| `listening_ports` | **Deep** | table | Signed `listening_ports` tool | `[Exists]` | Distinguish **not supported** vs **not allowed by node policy** |
| `journal_read` / `service_status` / `pm2_status` | **Deep** | logs / table | Signed tools | `[Exists]` | Distinguish **not supported** vs **not allowed by node policy** |

**Deep Tool Policy State:** Because `astermon-node --upgrade-only` preserves the existing `policy.toml`, an upgraded node may support `top_processes` or `listening_ports` in binary while blocking them in `policy.toml`. UI must distinguish:

1. **Not supported by agent version:** `"Requires agent vX.Y+ (current: v0.9.x)."`
2. **Not allowed by this node's policy:** `"Blocked by node policy.toml. Add '<tool>' to allowed_tools on the node and restart astermon-node."`

### 4c. Trends, Charts & Retention

- **Chart Spec:** Time range selector (`15m` | `1h` | `6h` | `24h` | `7d`), Y-axis with units/scale (`0-100%` fixed for CPU/Mem/Disk; auto-scaled for Load/IO/Net), X-axis local timestamps, dashed threshold lines, current value marker, and `Now / Min / Avg / Max` readout. CPU chart binds strictly to `cpu_percent` (never mirroring Load).
- **Retention Decision:** The current 60-sample in-memory ring buffer (~5-15 min) is wiped on Hub restart. Keep the 60-sample RAM ring for live `15m` charts, and add a **`node_metric_rollups` SQLite table** `[New - Backend]` storing 1-minute buckets (avg/max) for **7 days** (~35 MB for 30 nodes) to power `1h / 6h / 24h / 7d` trends.

### 4d. Fleet Scope: Ranking, Comparison & Outliers

When Monitor is in `Fleet` scope:

- **Summary Strip:** Online/offline counts, Fleet Avg CPU, Fleet Memory (`used/total`), Peak Disk (worst real mount), Nodes with Failed Services.
- **Quick Cards:** **Top 5 by Memory** and **Mounts > 80%**.
- **Sortable Table:** `Node`, `Status`, `CPU%`, `Load/Core`, `Memory% (Used/Total)`, `Worst Mount% (Mount + Free)`, `Net Rx+Tx`, `Failed Units`, `Data Age`. Outliers (`>=80%` / `>=90%` / `load_per_core >= 1.0`) are highlighted with severity badges.

### 4e. Data Honesty & Data Age

- **Four Absent States (Never rendered as `0`):**
  1. **Agent too old:** `"n/a"` (tooltip: `"Not reported by agent v0.9.x"`).
  2. **Not collected on this OS:** `"n/a"` (tooltip: `"Not supported on <OS>"`).
  3. **Collection failed:** `"err"` (tooltip: `"Collector error: <msg>"`).
  4. **No data yet:** `"pending"` (awaiting first heartbeat).
- **Data Age:** Every tile and node header shows `Updated Xs ago` (or `Cached (14m ago)` when stale/offline).

### 4f. Thresholds & Severity (Release 1: Hard-Coded Table)

In Release 1, thresholds are **hard-coded in a single backend/shared table** (Attention engine `[New - Backend]`). Configurable `Control Panel > Alerts` UI is deferred to a later release.

| Metric | Warning | Critical |
| :--- | :--- | :--- |
| **Disk Mount Used %** | `>= 80%` (or `< 2 GiB` free on non-boot mounts `>= 20 GiB`) | `>= 90%` |
| **Inode Used %** | `>= 80%` | `>= 90%` |
| **Memory Used %** | `>= 85%` | `>= 95%` |
| **Swap Thrashing** | `used >= 50%` | **`swap in + out >= 1 MiB/s` (5-min avg)** |
| **CPU Total %** | `>= 85%` (5-min avg) | `>= 95%` (5-min avg) |
| **Load per Core** | `>= 1.0x` | `>= 2.0x` |
| **Failed Systemd Units** | `>= 1` | Watchlist service down |
| **Heartbeat Stale / Offline** | `> 45s` (`stale`) | **`> 90s` (`offline`)** |

### 4g. Data Requirements for Engineers

All new `HeartbeatMetrics` fields must be `#[serde(default)]` `Option<T>`:
`cpu_percent: Option<f32>`, `cpu_breakdown: Option<CpuBreakdown>`, `cpu_per_core: Option<Vec<f32>>`, `mem_available_kb: Option<u64>`, `mem_cached_buffers_kb: Option<u64>`, `swap_in_bps: Option<u64>`, `swap_out_bps: Option<u64>`, `mounts: Option<Vec<MountMetric>>`, `disk_read_bps: Option<u64>`, `disk_write_bps: Option<u64>`, `net_interfaces: Option<Vec<NetMetric>>`, `boot_time_ts: Option<i64>`, `process_count: Option<u32>`, `zombie_count: Option<u32>`, `failed_units: Option<Vec<FailedUnit>>`, `watchlist_services: Option<Vec<ServiceState>>`, `reboot_required: Option<bool>`, `time_sync_status: Option<String>`, `metric_errors: Option<HashMap<String, String>>`.

---

## 5. Specifications for All Other Screens

### 5.1 Fleet (`#/fleet`) `[Exists - Reworked]`

- **Primary Question:** *"What servers are in my fleet, what is their status and worst-case capacity, and how do I enroll or manage one?"*
- **3-5 Facts:** (1) Status (`online`/`stale`/`offline`), (2) Worst real mount `%` & free space + failed units, (3) CPU%, Load/core, Memory%, (4) Agent version vs latest + OS/Kernel, (5) Last seen age.
- **Actions:** Primary: `Add Node` (drawer/modal), `Monitor`. Secondary: `Ask Ops Agent`, `Rename`, `Updates`, `Copy ID`, `Revoke`.
- **States:** `loading` (skeleton rows), `empty` (`"No nodes enrolled yet."` + `Add Node`), `partial/n-a`, `stale`/`offline` (dimmed + cached age), `error` (retry banner), `permission denied` (`User` role sees read-only table; admin actions hidden).
- **Omitted:** Per-mount lists, historical charts, inline `node.self_update` button.
- **Wireframe (1440x900):**

```text
FLEET (2 nodes)                                        [Auto-refresh: 30s v] [Refresh] [+ Add Node]
Filters: [All 2] [Online 1] [Offline 1] [Stale 0] [Outdated 1] [Failed Svcs 1] [Pending Apprv 1]
Search:  [ Filter by label or ID... ]

Node        Status           CPU   Load/Core  Mem    Worst Mount     Failed  Agent    Seen   Actions
-----------------------------------------------------------------------------------------------------
hub-host    ONLINE           23%   0.22x      8%     / 98% (0.8G)    0       v0.10.4  6s     [Monitor] [...]
web-01      OFFLINE (14m)    n/a   n/a        n/a    / 64% (18G)     1       v0.10.2! 14m    [Monitor] [...]
```

### 5.2 Approvals (`#/approvals`) `[Exists]`

- **Primary Question:** *"What actions are waiting for my human approval, and is each one safe to run?"*
- **3-5 Facts:** (1) Risk level, (2) Deterministic Hub summary + exact tool/params, (3) Target node + proposer, (4) Expiry countdown, (5) Execution outcome.
- **Actions:** Primary: `Approve`, `Deny`. Secondary: Tabs (`Pending`, `Decided & Expired`, `All`), Node filter, Push Alerts toggle.
- **States:** `loading`, `empty` (`"No pending approvals."`), `offline` (target node offline warning), `error`, `permission denied` (`User` role: decision buttons disabled with `"Admin role required. Model tokens cannot approve."`).
- **Omitted:** Raw JSON envelope by default (under `"Technical details"`).
- **Wireframe:**

```text
APPROVALS  Policy: Human admin approval required. Model/MCP tokens can never approve.
Tabs: [Pending (1)] [Decided & Expired] [All]   Node: [All nodes v]   [Refresh]
+-----------------------------------------------------------------------------------+
| [LOW RISK] web-01 (online) - Expires in 8m 42s                                    |
| Summary: Reload systemd unit nginx.service without dropping active connections.   |
| Command: service_reload (unit: "nginx.service")                                   |
| Effect:  Brief config reload (~1s).                                               |
| Rollback: Restore previous config file and run service_reload again.              |
| Proposed by: Ops Agent (for demo)                                                 |
| > Model explanation (unverified): "Nginx config changed; reload applies it."      |
| [Approve]  [Deny]                                       [Technical details v]     |
+-----------------------------------------------------------------------------------+
```

### 5.3 Audit (`#/audit`) `[Exists]`

- **Primary Question:** *"What actions were proposed, approved, denied, or executed, and is the hash chain intact?"*
- **3-5 Facts:** (1) Timestamp + Node, (2) Tool + deterministic summary, (3) Actor (proposer + approver), (4) Outcome, (5) Chain verification status.
- **Actions:** Primary: Filter (Node / Tool / Event), `Verify Chain`. Secondary: Inspect row drawer.
- **States:** `loading`, `empty`, `error` (broken hash chain = Critical banner), `permission denied`.
- **Omitted:** Heartbeat metric reads.
- **Wireframe:**

```text
OPS AUDIT                                             [Verify Chain]  Status: Verified (42 rows)
Filters: [Node: All v] [Tool: All v] [Event: All v]   [Apply]
Time          Node      Action / Tool          Actor            Outcome   Details
----------------------------------------------------------------------------------------
19:21:04      web-01    service_reload         demo (approved)  ok        [Inspect]
19:20:51      web-01    service_reload         Ops Agent        proposed  [Inspect]
```

### 5.4 Ops Agent (`#/agent`) `[Exists]`

- **Primary Question:** *"Can the AI help me investigate this issue and propose a safe, reviewable fix?"*
- **3-5 Facts:** (1) Target scope + node online/offline state, (2) Chat list, (3) Read-only tool evidence, (4) Deterministic Approval Card for mutations, (5) Daily token/cost budget.
- **Actions:** Primary: Send prompt, Approve/Deny inline card. Secondary: `+ New Chat`, Switch scope, `Stop`.
- **States:** `loading` (streaming), `empty` (starter prompts), `offline` (banner: live tools unavailable), `error` (LLM/sidecar error), `permission denied` (budget/role).
- **Omitted:** Global Hub settings and other nodes' approval queues.

### 5.5 Hub (`#/hub`) `[New - Frontend]`

- **Primary Question:** *"Is the Hub control plane healthy, and is a Hub software update available?"*
- **Zero Machine Metrics:** Hub screen never shows OS, CPU, host memory, or host disk. If no co-located local node is enrolled, display: `"Hub machine metrics unavailable: enroll the local node agent to monitor this host."`
- **Data Inventory (`[Exists]` vs `[New - Backend]`):**
  - **Hub Version & Release Check** (current version, latest release, release channel, manual upgrade command, `Check Now`): `/api/system/updates` `[Exists]`
  - **LLM Daily Token & Cost Budget:** `/api/ops/usage`, `/api/ops/usage/budgets` `[Exists]`
  - **Internal Components Summary:** `/api/system/components` `[Exists]`
  - **Hub Process Uptime:** `/api/hub/health` `[New - Backend]`
  - **SQLite DB Size & WAL Size:** `/api/hub/health` `[New - Backend]`
  - **Active SSE Client Count:** `/api/hub/health` `[New - Backend]`
  - **LLM Sidecar Health (reachable / latency / last error):** `/api/hub/health` `[New - Backend]`
- **Actions:** Primary: `Check for Hub Updates`. Secondary: `Copy Upgrade Command`, `Open Local Node Monitor` (if enrolled).
- **States:** `loading`, `error` (sidecar down or DB error reflected in top-bar `Hub: N issue(s)` indicator), `permission denied`.

### 5.1b Fleet > Node Updates Tab (`#/fleet?tab=updates`) & Node Detail Updates (`#/nodes/:id/monitor?tab=updates`) `[Exists - Moved]`

- **Primary Question:** *"Which nodes are running outdated agents, and which are ready for `node.self_update`?"*
- **Facts:** Per-node current vs. latest version, readiness state (`up_to_date`, `policy_disabled`, `helper_missing`, `helper_unknown`, `ready`, `in_progress`, `failed`), canary rollout order, last release check age.
- **Actions:** `Trigger Update` (opens High-risk `node.self_update` confirmation), `Check Node Releases`.

### 5.6 Control Panel (`#/settings/:section`) `[Exists - Scope Clarified]`

- **Primary Question:** *"How do I manage Hub users, security policies, profile, and Hub logs?"*
- **Sections:** `Users` (`Admin`/`User` roles only; remove `Groups`/`Operator` if unused), `Security`, `Profile`, `Appearance` (minimal light/dark only after desktop retirement), `Hub Logs` (`/api/logs`). *(Note: `Control Panel > Alerts` is deferred until thresholds become configurable post-Release 1.)*
- **States:** `loading`, `empty`, `error`, `permission denied` (`User` role sees `Profile` only).

### 5.7 Login & Setup (`#/login`, `#/setup`) `[Exists]`

- **Primary Question:** *"How do I sign in securely or bootstrap the first admin account?"*
- **Facts:** Hub instance label, username/password, rate-limit/error feedback.
- **Actions:** `Sign In` / `Create Admin Account`.
- **States:** `loading`, `error` (with retry-after), `empty` (first-boot setup).
- **Omitted:** Any fleet or node data before authentication.

---

## 6. Action Security UX

### Mandatory Pre-Approval Visibility (Zero Extra Clicks)

The Hub **must** render all 7 fields deterministically from `(tool, params)` using a per-tool template `[New - Backend/Frontend]`. Never rely on LLM-generated prose for safety facts:

1. **Plain-Language Summary:** Hub-rendered from tool template (e.g., `"Reload systemd unit <unit> on <node>."`).
2. **Exact Command & Parameters:** Tool name + exact parameters (`service_reload`, `unit = "nginx.service"`).
3. **Target Node:** Label + live status (`web-01 (online)`).
4. **Risk Level:** `Low` | `Medium` | `High` (`High` requires a second confirmation dialog).
5. **Proposer:** `Ops Agent (via <user>)` or `<user>`.
6. **Expiry Countdown:** Live remaining time (`Expires in 8m 42s`).
7. **Expected Effect & Rollback Path:** Hub-rendered from tool template.

If the model provides commentary, display it in a separate block labeled **"Model explanation (unverified)"**.

### Policy Banner

Always visible on Approvals and Ops Agent proposals:  
**"Human admin approval required. Model and MCP tokens can never approve actions. Approvals are single-use."**

### Post-Decision & Update Flows

- **Denied / Expired / Failed / Rolled Back:** Cards lock with explicit actor, timestamp, exit code + `stderr` (if failed), and link to follow-up rollback audit row if applicable.
- **Node Self-Update (`node.self_update`, High Risk):**
  - If helper state is `helper_unknown` (offline or legacy agent), disable one-click update and instruct admin to verify `astermon-node-update.service` on the host.
  - Confirmation dialog states: target node, version jump, expected ~5-15s reconnect, and rollback steps (automatic helper revert on failed health check, or manual reinstall).
  - Progress tracks via SSE: `Approval Pending` -> `Streaming Tarball` -> `Applying & Restarting` -> `Reconnected (vX.Y.Z)`.

---

## 7. Glossary, Status Vocabulary & Formatting Rules

### Single-Name Glossary (Forbidden Internal Jargon)

Never surface `envelope`, `nonce`, `action_hash`, `jti`, or `payload_sha256` as primary UI copy (keep only inside collapsed `"Technical details"`).

| Concept | Canonical UI Term | Forbidden Jargon |
| :--- | :--- | :--- |
| Ed25519-signed command packet | **Signed Action** | Envelope |
| Cryptographic action digest | **Action ID** | `action_hash` |
| Anti-replay token | *(Internal only, omit from UI)* | `nonce` |
| `astermon-node` daemon | **Node Agent** | Client / Worker |
| Human-gated execution request | **Approval** | Ticket / Gate |
| Onboarding secret | **Enrollment Token** | Invite / Bootstrap key |

### Status Vocabulary & Exact Thresholds

| Status | Applies To | Exact Condition |
| :--- | :--- | :--- |
| `ok` | Node / Metric | Online, heartbeat `<= 45s`, no Warning/Critical breaches, `0` failed units |
| `degraded` | Node | Online, with `>= 1` Warning/Critical breach or `>= 1` failed unit |
| `stale` | Node | Connected/known, last heartbeat `> 45s` and `<= 90s` ago |
| `offline` | Node | Disconnected or last heartbeat `> 90s` ago (**Critical** severity) |
| `unknown` | Metric / Helper | Field absent (`null`), collector error, or policy-blocked |

### Formatting & Microcopy Rules

- **Numbers:** CPU/Mem `%` 1 decimal (`48.2%`), Disk `%` 0 decimals (`98%`), Bytes in IEC (`KiB/MiB/GiB/TiB`, 1 decimal), Load 2 decimals (`1.12`, `0.28x`).
- **Time:** Relative age (`6s ago`, `14m ago`) with exact local timestamp on hover/focus.
- **Empty:** State what is absent + next action (`"No nodes enrolled yet. Add a node to begin."`).
- **Error:** State what failed + whether cached data is shown + retry (`"Refresh rate-limited (retry in 12s). Showing cached data from 1m ago."`).
- **Confirm:** Name target + consequence (`"Revoke web-01? The agent disconnects immediately and requires a new enrollment token to rejoin."`).

---

## 8. UX Benchmarks (12 Real Tasks)

| # | Task | Target Steps | Visible Without Extra Action |
| :--- | :--- | :--- | :--- |
| 1 | Know if the fleet is healthy on login | **0 clicks** | Overview shows online/offline counts and Needs Attention queue. |
| 2 | Spot a node with critical disk usage (98%) | **0 clicks** | Critical disk alert pinned at top of Needs Attention with mount and free space. |
| 3 | Find which node has the smallest free disk space | **1 click** | `Monitor` (Fleet) `Worst Mount (Free)` column shows it directly or via 1-click sort. |
| 4 | Check if node X's memory rose over the last hour | **2 clicks** | Click node X -> `Monitor` (`1h` SQLite rollup chart) shows Memory trend + Min/Avg/Max. |
| 5 | Diagnose why node X is `degraded` | **1 click** | Click node X from Needs Attention -> Node Detail banner + highlighted metric/unit. |
| 6 | Distinguish swap thrashing from idle swap | **1 click** | Node Detail Swap card shows `si/so` KiB/s alongside `used/total`. |
| 7 | Run `top_processes` on node X safely | **2 clicks** | Node Detail -> `Run Top Processes` (or clear `"Blocked by node policy.toml"` state). |
| 8 | Ask Ops Agent to inspect a node and approve a Low-risk fix | **2-3 clicks** | `Ask Ops Agent` -> prompt -> `Approve` on deterministic inline card. |
| 9 | Reject an expired or risky Ops Agent proposal | **1 click** | Click `Deny` directly on the Approval Card. |
| 10a | Check Hub version and release status | **1 click** | Open `Hub` (`#/hub`) or click top-bar `Hub` indicator -> version, channel, upgrade command visible. |
| 10b | Check each node's agent version and update readiness | **1-2 clicks** | Open `Fleet > Node Updates` tab -> per-node version and helper readiness matrix visible. |
| 11 | Verify the Ops Audit hash chain | **1-2 clicks** | Open `Audit` -> `Verify Chain` -> verified row count banner. |
| 12 | Enroll a new Linux node | **3 clicks** | `Fleet` -> `Add Node` -> label + copy install command. |

---

## 9. Engineer Investigation: Bug & Anomaly Findings

1. **CPU% shows `"not reported by this agent version"` on `0.10.4`:** Confirmed in `crates/astermon-proto/src/protocol.rs` and `crates/astermon-node/src/tools.rs` that `HeartbeatMetrics` does not yet collect or serialize `cpu_percent`.
2. **CPU and Load sparklines appear identical / lack scale:** Observed in `docs/images/resource-monitor.png` and `frontend/src/apps/monitor/index.ts`; sparklines have no Y-axis scale, X-axis time span, or empty-series guard when `cpu_percent` is `null`.
3. **Mismatched card subtitles in Resource Monitor:** `Load` card displays `osShort`, `Swap` displays `arch`, and `Uptime` displays `agentVersion` (`frontend/src/apps/monitor/index.ts:805-827`).
4. **Storage Mounts unfiltered and unstyled:** `df` output mixes pseudo-filesystems (`efivarfs`), Fleet summary has surfaced `/boot` instead of `/`, and a 98% full disk renders without Warning/Critical severity.
5. **Overlapping windows hide active alerts:** Observed in `docs/images/resource-monitor.png` and `ops-audit.png` where open windows obscure Fleet, Approvals, and Ops Agent behind them.
