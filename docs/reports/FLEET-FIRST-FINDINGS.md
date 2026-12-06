# Step 0 Findings and Part A0 Desktop Inventory

This note records the existing hub/node telemetry, read-only tools, update flow, and desktop window/API inventory inspected before implementing the fleet-first UI, shared node summary layer, Resource Monitor updates, Fleet redesign, and Control Panel Updates section.

## Step 0: Existing Hub and Node Telemetry, Tools, and Update Flow

- **WebSocket Protocol (`crates/astermon-proto/src/protocol.rs`, `src/ops/wss.rs`):**
  - `NodeInbound::Hello` sends `node_id`, `agent_version`, and `supported_tools`.
  - `NodeInbound::Heartbeat` sends `ts: Option<i64>`; `src/ops/wss.rs` updates `last_seen_at` and replies with `HubOutbound::HeartbeatAck { ts }`.
  - `NodeInbound::Result` returns `action_id`, `ok`, `exit_code`, `stdout`, `stderr`, `data`, `error`, and `duration_ms`.
- **Existing Read-Only Node Tools (`schemas/tools/`, `crates/astermon-node/src/tools.rs`):**
  - `node_overview`: reads `/proc/uptime`, `/proc/loadavg`, `/proc/meminfo`, `/proc/sys/kernel/hostname`, `/etc/os-release`, and runs `uname -a` and `uname -r`.
  - `disk_usage`: disk mount usage (`df`).
  - `services_list` and `failed_units`: `systemctl list-units` and `systemctl --failed`, plus `service_status`, `top_processes`, `listening_ports`, `pm2_status`, `journal_read`, `config_read`, `fail2ban_status`, and `firewall_summary`.
  - All read-only status calls go through `execute_signed_envelope` (`src/ops/dispatch.rs`) with Ed25519 signatures verified against the pinned hub key on the node.
- **Existing Hub Node, Fleet, and Audit Endpoints (`src/api/ops.rs`, `src/ops/fleet_status.rs`):**
  - `GET /api/ops/nodes` (`list_nodes`), `GET /api/ops/local-node` (`get_local_node`), `GET /api/ops/nodes/{id}/status` (`get_node_status`, 20s in-memory TTL cache in `STATUS_CACHE`), `GET /api/ops/fleet/status` (`get_fleet_status`).
  - `POST /api/ops/enrollment-tokens`, `POST /api/ops/nodes/{id}/revoke`, `GET /api/ops/approvals`, `POST /api/ops/approvals/{id}/decision`, `GET /api/ops/audit`, `GET /api/ops/audit/verify`, `GET /api/ops/audit/status`.
  - Currently there is no node rename endpoint (`PATCH /api/ops/nodes/{id}`), and `FleetSummaryRow` only exposes `load1`, `memUsedPercent`, `maxDiskPercent`, `servicesActive`, and `servicesFailed`.
- **Resource Monitor Data Source (`src/api/monitor.rs`, `frontend/src/apps/monitor/index.ts`):**
  - Currently reads only hub host metrics via `GET /api/monitor/snapshot`, `GET /api/monitor/history?metric=cpu|mem|net&points=...`, and `GET /api/system/components`.
- **Current Update Flow (`src/ops/node_updates.rs`, `src/api/system.rs`, `frontend/src/apps/fleet/index.ts`):**
  - Hub update check uses `GET /api/system/updates` (read-only).
  - Node updates use `GET /api/ops/nodes/updates/latest`, which caches GitHub Release metadata and verifies node tarballs against `SHA256SUMS`.
  - The node update button currently lives in `Fleet` (`frontend/src/apps/fleet/index.ts`) and creates a High-risk, approval-gated `node.self_update` action (`version`, `sha256`, no URL) streamed over the authenticated WebSocket via `RequestUpdateTarball` and `UpdateTarballChunk`.

## Part A0: Desktop Windows, Widgets, and API Inventory

| Surface / Endpoint | Current Scope | Classification | Target Behavior |
| --- | --- | --- | --- |
| `Ops Agent` (`agent`), `/api/ops/conversations`, `/api/ops/runs` | Single node | Already node-aware | Supports shared scope (`Fleet` for read-only prompts; single node required for mutations) |
| `Approvals` (`approvals`), `/api/ops/approvals`, `/api/ops/approvals/{id}/decision` | All nodes | Already node-aware | Reads shared scope, adds node filter/column, supports Fleet overview links |
| `Fleet` (`fleet`), `/api/ops/nodes`, `/api/ops/fleet/status`, `/api/ops/nodes/{id}/status` | All nodes | Already node-aware | Redesigned around typed node summary model, header filter counts, sorting, row actions, add-node steps; update action moved to Control Panel |
| `Ops Audit` (`audit`), `/api/ops/audit`, `/api/ops/audit/verify`, `/api/ops/audit/status` | All nodes | Already node-aware | Reads shared scope for node filtering and deep-links |
| `Control Panel > Profile` (`/api/auth/me`, `/api/auth/password`, `/api/auth/sessions`) | Hub user | Hub-only by nature | Unchanged (hub-only) |
| `Control Panel > Appearance` (`/api/appearance`) | Hub user | Hub-only by nature | Unchanged (hub-only) |
| `Control Panel > Users & Groups` (`/api/users`, `/api/groups`, `/api/access/me`) | Hub RBAC | Hub-only by nature | Unchanged (hub-only) |
| `Control Panel > Components` (`/api/system/components`, `/api/system/summary`) | Hub host | Hub-only by nature | Unchanged (hub-only) |
| `Control Panel > Alerts`, `Security`, `Settings` (`/api/system/security`, `/api/settings`) | Hub host | Hub-only by nature | Unchanged (hub-only) |
| `Activity Logs` (`logs`), `/api/logs`, `/api/logs/actions`, `/api/logs/export` | Hub audit log | Hub-only by nature | Unchanged (hub-only) |
| `Launcher` (`launcher`) | App catalog | Hub-only by nature | Unchanged (hub-only) |
| `Notifications` (`/api/notifications*`), `Jobs` (`/api/jobs*`), `Auth` (`/api/auth/*`, `/api/bootstrap`, `/healthz`) | Hub session | Hub-only by nature | Unchanged (hub-only) |
| `Resource Monitor` (`monitor`), `/api/monitor/snapshot`, `/api/monitor/history` | Hub host only | Hub-bound, make fleet-aware | Reads shared scope (`Fleet` aggregate + ranked list, single node metrics + cached history, or `Hub`) |
| `Desktop Shell` (taskbar / status bar + landing overview) | Hub-centric | Hub-bound, make fleet-aware | Adds shared scope selector (`Fleet`, single node, `Hub`) and read-only Fleet Overview landing view |
| `Desktop Widgets` (`health`, `cpu-memory`, `storage`, `network`) | Hub host only | Hub-bound, label/scope-aware | Shows clear Hub scope label or follows shared scope cleanly without mixing hub/node data |
| `Control Panel > Updates` (`/api/system/updates`, `/api/ops/nodes/updates/latest`, `node.self_update`) | Split (hub read-only vs Fleet button) | Consolidate into Control Panel | Single `Updates` section for hub read-only status + all node updates, compatibility checks, and canary rollout |
