# Astermon Feature Audit (Stage 2.2)

Every Control Panel tab, setting, window, API route, and background job was audited. Dead types and stale references from removed RAST features (`files`, `shares`, `storage`, `docker`, `backup`, `terminal`, `mail`) were removed.

## 1. Windows & Shell Surface

| Window / Shell Item | Status | Evidence |
| --- | --- | --- |
| **Applications** (`launcher`) | `working` | Lists permitted installed apps (`frontend/src/apps/launcher/index.ts`). |
| **Ops Agent** (`agent`) | `working` | Single chat window, multi-node scope, persistent conversations, inline one-click approvals (`frontend/src/apps/agent/index.ts`, `/api/ops/conversations*`, `/api/ops/runs*`). |
| **Approvals** (`approvals`) + tray badge | `working` | Secondary approval queue + Web Push subscription + live badge (`frontend/src/apps/approvals/index.ts`, `frontend/src/shell/desktop.ts`). |
| **Fleet** (`fleet`) | `working` | Enrolled nodes, single-use enrollment tokens, live revoke (`frontend/src/apps/fleet/index.ts`, `/api/ops/nodes*`). |
| **Ops Audit** (`audit`) | `working` | Filterable hash-chained `ops_audit` table + `/api/ops/audit/verify` (`frontend/src/apps/audit/index.ts`). |
| **Resource Monitor** (`monitor`) | `working` | Live host CPU/memory/disks/network (`/api/monitor/snapshot`, `/api/monitor/history`). |
| **Activity Logs** (`logs`) | `working` | Auth & admin audit trail (`/api/logs*`). |
| **Control Panel** (`controlpanel`) | `working` | Profile, Appearance, Users & Groups, Components, Settings (plus Alerts, Security in Stage 2). |

## 2. Control Panel Tabs & Settings

| Tab / Setting | Status | Effect Verified |
| --- | --- | --- |
| `profile` (display name, password, TOTP, sessions) | `working` | Updates `users`, revokes sessions, manages TOTP (`/api/auth/password`, `/api/auth/sessions*`). |
| `appearance` (theme, wallpaper, widgets, taskbar pins) | `working` | Persists per-user appearance & desktop session (`/api/appearance*`, `/api/desktop/session`). |
| `users` (users, groups, effective access, `node_scopes`) | `working` | CRUD users/groups/app rules/node scopes (`/api/users*`, `/api/groups*`). |
| `components` | `working` | Fixed in 2.1 (`/api/system/info` `dataDisk` + `/api/system/components`). |
| `settings`: `siteName` | `working` | Returned by `/api/bootstrap` & `/api/settings`, updates browser title. |
| `settings`: `loginMessage` | `working` | Displayed on login screen (`POST /api/auth/login` page / `/api/bootstrap`). |
| `settings`: `auditRetentionDays` | `working` | Prunes `audit_log` rows older than N days in background loop (`src/state.rs`). |
| `settings`: `agentEnabled` | `working` | Toggles `apps.removed` (`set_app_installed("agent", ...)`), hiding/restoring `agent` in `/api/auth/me`. |

## 3. API Routes & Background Jobs

| Route / Job Group | Status | Evidence |
| --- | --- | --- |
| `/healthz`, `/api/bootstrap`, `/api/setup*`, `/api/auth/*`, `/api/events` | `working` | Core auth, setup, and SSE bus (`src/api/{mod,auth,events}.rs`). |
| `/api/users*`, `/api/groups*`, `/api/access/me`, `/api/logs*`, `/api/notifications*` | `working` | Account/RBAC/audit/notification APIs. |
| `/api/monitor/*`, `/api/system/*`, `/api/settings` | `working` | Monitoring, host info, and preferences. |
| `/api/ops/*` (`/ws`, `nodes`, `enrollment-tokens`, `conversations`, `runs`, `approvals`, `audit`, `push`) | `working` | Full Hub-Agent control plane (`src/api/ops.rs`, `src/ops/`). |
| `/api/jobs*` (`src/api/jobs.rs`) | `working` | Tracked background job runner & status polling (`frontend/src/components/jobs.ts`). |
| Background jobs (`src/state.rs`: monitor sampler, audit retention prune, session cleanup) | `working` | Spawned at startup in `AppState::new`. |

## 4. Removed Dead Artifacts

- Removed unused dead TS types from `frontend/src/core/types.ts`: `DockerStatus`, `ContainerInfo`, `Backup`, `BackupSchedule`, `StorageSettings`, `ShareInput`, and `SystemInfo.storage`.
