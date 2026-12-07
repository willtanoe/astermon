# Phase 1 Step 0: Verified Claims from `UX.md`

Verified directly against the codebase at `v0.11.1` (`76c4ae3`) before implementing Phase 1.

## 1. `HeartbeatMetrics` Fields (`crates/astermon-proto/src/protocol.rs:61-88`)

`HeartbeatMetrics` uses `#[serde(rename_all = "camelCase")]` with `#[serde(default)]` on every field. Currently it contains only 13 `Option<T>` fields:

- `os_short: Option<String>`
- `kernel_short: Option<String>`
- `arch: Option<String>`
- `cores: Option<u64>`
- `uptime_secs: Option<u64>`
- `load1: Option<f64>`
- `load5: Option<f64>`
- `load15: Option<f64>`
- `mem_total_kb: Option<u64>`
- `mem_used_percent: Option<f64>`
- `swap_total_kb: Option<u64>`
- `swap_used_kb: Option<u64>`
- `self_update_helper_ready: Option<bool>`

Confirmed: `cpu_percent`, `mounts`, `network`, and `failed_units` are absent from `HeartbeatMetrics`.

## 2. How Mounts and Failed Units Reach Monitor, and Envelope / Audit Behavior

- Opening Monitor (`frontend/src/apps/monitor/index.ts:404`) calls `fetchFleetSummaries(this.ctx.api, false)` (`GET /api/ops/fleet/summaries`, `refresh=false`), plus `GET /api/monitor/snapshot` for the legacy host widget (`frontend/src/apps/monitor/index.ts:442`).
- In `src/ops/fleet_status.rs:556-560`, `refresh=false` reads only the in-memory `cache()` and `history_cache()`. It sends **0** signed envelopes and writes **0** `ops_audit` rows.
- Mounts (`disk`) and failed units (`failed_units`) only populate `cache()` when:
  1. `fetch_node_status(..., refresh=true)` runs (`src/ops/fleet_status.rs:282-290`), which dispatches 7 signed Ed25519 `ActionEnvelope`s via `execute_signed_envelope` (`node_overview`, `disk_usage`, `services_list`, `top_processes`, `listening_ports`, `failed_units`, `pm2_status`), OR
  2. The background `alerts.rs` loop (`src/ops/alerts.rs:759-770`) calls `execute_signed_envelope` for `node_overview`, `disk_usage`, and `failed_units`.
- Note: `fleet_status::run_read` (`src/ops/fleet_status.rs:190-217`) calls `execute_signed_envelope` directly rather than `dispatch_read`, so it creates signed envelopes on the wire without writing `ops_audit` rows (`record_read_audit` is only in `src/ops/dispatch.rs:105`). If neither `refresh=true` nor the alert sampler has populated `cache()` yet, `disk` and `failed_units` are `None` and Monitor displays `"not reported by this agent version"`.

## 3. Real `HEARTBEAT_SECS`, Stale, and Offline Thresholds

- Node heartbeat interval: `const HEARTBEAT_SECS: u64 = 15;` in `crates/astermon-node/src/client.rs:24`.
- Hub `fleet_status.rs` (`src/ops/fleet_status.rs:26, 605-617`): `STALE_AFTER_MS = 90_000` (90s). A node with an open WebSocket (`node.online == true`) and `now - last_seen_at > 90_000` is marked `"stale"`; a disconnected node (`node.online == false`) is marked `"offline"`. There is currently no `45s` stale threshold in `fleet_status.rs`.
- Hub `alerts.rs` (`src/ops/alerts.rs:58`): default `offline_secs = 180.0` (180s).
- Therefore, Phase 1 must align the attention engine to the `UX.md` thresholds (`> 45s` stale / Warning, `> 90s` offline / Critical).

## 4. Swapped Monitor Subtitles and Identical CPU / Load Sparklines

- **Swapped subtitles confirmed** in `frontend/src/apps/monitor/index.ts:800-828`:
  - `Load (1m / 5m / 15m)` card subtitle renders `node.osShort` (`line 805`).
  - `Swap` card subtitle renders `node.arch` (`line 821`).
  - `Uptime` card subtitle renders `Agent ${node.agentVersion}` (`line 826`).
- **Identical CPU and Load sparklines confirmed** in `src/ops/fleet_status.rs:481-489`:
  - `ingest_heartbeat_metrics` sets `NodeMetricSample.cpu_percent` to `m.load1.zip(m.cores).map(|(l1, c)| ((l1 / (c.max(1) as f64)) * 100.0).min(100.0))` (`lines 483-486`), which is a linear scaling of `load1`.
  - Consequently, `cpuHist` (`frontend/src/apps/monitor/index.ts:787`) and `loadHist` (`line 789`) plot the exact same curve shape while the CPU card value shows `"not reported by this agent version"` because `ov` has no `cpuPercent`.

## 5. Serde Unknown-Field Behavior Between Old and New Heartbeat

- `HeartbeatMetrics` (`crates/astermon-proto/src/protocol.rs:59-88`) and `NodeInbound::Heartbeat` (`crates/astermon-proto/src/protocol.rs:14-18`) do **not** have `#[serde(deny_unknown_fields)]`.
- **Old node -> New hub:** Old nodes omit new fields; `#[serde(default)]` on `Option<T>` deserializes missing fields as `None`.
- **New node -> Old hub:** Serde's default behavior without `deny_unknown_fields` silently ignores unknown JSON keys, so an old `v0.11.0`/`v0.11.1` hub deserializes a new node's `HeartbeatMetrics` without error.

## 6. Existing Node Tools vs. `policy.toml`

- `crates/astermon-proto/src/envelope.rs:60` (`tool_spec`) defines all known read and mutate tools (`node_overview`, `service_status`, `services_list`, `pm2_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `firewall_summary`, `fail2ban_status`, `config_read`, plus mutate tools).
- `crates/astermon-node/src/policy.rs:34` uses `#[serde(deny_unknown_fields)]` on `PolicyFile` and validates `allowed_tools` against `tool_spec(tool).is_some()` (`policy.rs:172`).
- `crates/astermon-node/src/client.rs:182` sends `supported_tools: policy.allowed_tools_list()` on `Hello` / `Proof`, which stores `supported_tools` on the hub node record (`src/ops/fleet_status.rs:704`).
- `deploy/policy.toml.example:5-28` already includes `top_processes`, `listening_ports`, `journal_read`, `service_status`, `pm2_status` in the default `allowed_tools` template and already defines `status_services` for watchlist services. However, because `astermon-node --upgrade-only` preserves an existing `policy.toml`, a node can support a tool in its binary while blocking it in `policy.toml` (`"tool '<name>' denied by local policy.toml"` at `crates/astermon-node/src/tools.rs:105`), which is distinct from an older agent binary lacking the tool.
