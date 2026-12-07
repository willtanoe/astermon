# Hub Component Rename Map: `astermon` to `astermon-hub`

This document records the planned rename of the hub component from `astermon` to `astermon-hub`, consistent with `astermon-node`, before any edits are executed.

## 1. Identifiers Being Renamed

Counts reflect tracked files matched via `git grep` prior to the rename.

| Category | Old Identifier | New Identifier | Files Affected |
| --- | --- | --- | --- |
| Cargo package, lib, and binary | `name = "astermon"` / `astermon::` | `name = "astermon-hub"` (`lib` `astermon_hub`) / `astermon_hub::` | 19 |
| CLI binary and commands | `astermon` (`serve`, `doctor`, `status`, `update`, `user`, `setup-token`, `backup-db`) | `astermon-hub` | 25 |
| Target build binary path | `target/debug/astermon`, `target/release/astermon` | `target/debug/astermon-hub`, `target/release/astermon-hub` | 12 |
| systemd hub unit | `astermon.service` (including `deploy/astermon.service`) | `astermon-hub.service` (`deploy/astermon-hub.service`) | 22 |
| systemd backup service | `astermon-backup.service` (including `deploy/astermon-backup.service`) | `astermon-hub-backup.service` (`deploy/astermon-hub-backup.service`) | 9 |
| systemd backup timer | `astermon-backup.timer` (including `deploy/astermon-backup.timer`) | `astermon-hub-backup.timer` (`deploy/astermon-hub-backup.timer`) | 7 |
| systemd drop-in file | `10-astermon-paths.conf` | `10-astermon-hub-paths.conf` | 3 |
| Installed hub binary path | `/usr/local/bin/astermon` | `/usr/local/bin/astermon-hub` | 12 |
| Installed hub rollback lib dir | `/usr/local/lib/astermon` | `/usr/local/lib/astermon-hub` | 4 |
| Hub configuration directory | `/etc/astermon` | `/etc/astermon-hub` | 33 |
| Hub configuration file | `astermon.toml` | `astermon-hub.toml` | 29 |
| Hub example configuration | `astermon.toml.example` | `astermon-hub.toml.example` | 9 |
| Hub environment file | `astermon.env` | `astermon-hub.env` | 12 |
| Hub data directory | `/var/lib/astermon` | `/var/lib/astermon-hub` | 31 |
| Hub SQLite database file | `astermon.db` | `astermon-hub.db` | 12 |
| Hub backup filename prefix | `astermon-db-` | `astermon-hub-db-` | 5 |
| Hub runtime socket directory | `/run/astermon` | `/run/astermon-hub` | 3 |
| Hub system user and group | `astermon` (hub service account) | `astermon-hub` | 13 |
| Hub release asset names | `astermon-linux-x86_64`, `astermon-linux-aarch64` | `astermon-hub-linux-x86_64`, `astermon-hub-linux-aarch64` | 12 |
| Hub self-protection unit match | `"astermon"`, `"astermon-backup"` in `astermon-node` policy | `"astermon-hub"`, `"astermon-hub-backup"` | 2 |

## 2. Identifiers Deliberately Kept

| Identifier | Reason Kept |
| --- | --- |
| `Astermon` (product name) | Product-wide brand name in UI, docs, and titles. |
| `willtanoe/astermon` (GitHub repo) | Repository slug and release URLs remain unchanged. |
| `ASTERMON_*` (environment variables) | Product-wide environment variable prefix (`ASTERMON_CONFIG`, `ASTERMON_DATA_DIR`, etc.). |
| `astermon-proto` / `astermon_proto` | Shared protocol crate used by both hub and node. |
| `astermon-node` and its paths/units | Node agent component is already named `astermon-node` (`/opt/astermon-node`, `/etc/astermon-node`, `/var/lib/astermon-node`, `astermon-node.service`, `astermon-node-update.*`). |
| `astermon-opencode-sidecar.service` | OpenCode sidecar unit name stays unchanged (only its `After=` and `Requires=` update to `astermon-hub.service`). |
| `astermon-agent` | Service account and `/var/lib/astermon-agent` for the OpenCode sidecar. |
| `astermon-anchor` | Dedicated service account and `/var/log/astermon-anchor` for append-only audit anchors. |
| `astermon-worker.service` | Legacy/removed Docker worker unit name referenced in historical docs and `src/update.rs`. |
| `astermon_session`, `astermon_session_id` | HTTP session cookie names. |
| `X-Astermon-Desktop` | Custom HTTP header for desktop window origin tracking. |
| `astermon-stage`, `astermon-spin`, `astermon-skeleton` | Frontend CSS container and animation identifiers. |
| `astermon.splash.v1`, `astermon.recentApps` | Frontend `localStorage` keys. |
| `astermon-frontend` | Frontend npm package name. |
| `astermon-tools`, `astermon-local` | Internal MCP server name and local LLM proxy provider ID. |
| `astermon-activity-logs.csv` | Downloaded activity log export filename. |
| `astermon-subkey-v1`, `astermon-audit-anchor:v1:...` | Cryptographic domain-separation strings (must remain stable for existing keys/anchors). |
| `astermon_setup_` | Setup token prefix. |
