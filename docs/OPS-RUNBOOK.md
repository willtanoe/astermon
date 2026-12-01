# Astermon Hub-Agent Operator Runbook

## 1. Architecture Overview
Astermon operates as a **Hub-Agent** fleet control plane:
- **Hub (`astermon`):** Rust/Axum server owning SQLite state, RBAC (`node_scopes`), Ed25519 Hub signing keypair (`<data_dir>/ops_hub.key`, mode `0600`), WSS node server (`/api/ops/ws`), localhost MCP server (`astermon-tools`), localhost OpenAI-compatible LLM proxy (`127.0.0.1`), and the web desktop UI (`agent`, `approvals`, `fleet`, `audit`).
- **Sidecar (`opencode` `1.19.6`):** Unprivileged process (`deploy/astermon-opencode-sidecar.service`) running with `--pure`, built-in tools disabled, `OPENCODE_DISABLE_*` flags set, and systemd network confinement (`IPAddressDeny=any`, `IPAddressAllow=localhost`). It communicates **only** with the Hub's localhost LLM proxy and localhost MCP server using per-run bearer tokens.
- **Managed Nodes:** Connect outbound to `/api/ops/ws`, enroll with a single-use SHA-256-hashed token (15-minute TTL), authenticate via Ed25519 challenge-response, and execute only allowlisted v1 tools verified against signed `ActionEnvelope` payloads.

## 2. Node Enrollment & Revocation
1. Open **Fleet** in the desktop UI (requires `ops.nodes.manage`) or call `POST /api/ops/enrollment-tokens` with `{ "label": "web-01" }`.
2. Copy the single-use `enr_...` token (expires in 15 minutes) and configure the node agent to connect to `wss://<hub>/api/ops/ws` and send `enroll` followed by `hello` / `proof`.
3. To revoke a compromised or decommissioned node: click **Revoke** in **Fleet** (or `POST /api/ops/nodes/{id}/revoke`). The Hub marks the node `revoked`, deactivates its keys, sends a `revoke` frame, and immediately closes any live WSS session.

## 3. Approvals & High-Risk Re-Authentication
- **Read tools** (`node_overview`, `service_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `firewall_summary`, `fail2ban_status`, `config_read`) execute immediately and are audited.
- **Low-risk mutate tools** (`service_reload`, `fail2ban_unban`) require an `ops.approve` decision (self-approval allowed for the requester if they also hold `ops.approve`).
- **High-risk mutate tools** (`service_restart`, `firewall_block_ip`, `fail2ban_ban`) require:
  1. A **second approver** (`decided_by != requested_by`) with `ops.approve` on that node.
  2. **Account password re-authentication** in the Approvals dialog.
- Pending approvals expire after **10 minutes** and are bound to the canonical `action_hash`. While a run waits for approval, its active-time clock is paused.

## 4. Sidecar & Provider Configuration
Set on the Hub service environment:
- `ASTERMON_LLM_BASE_URL` (default `https://api.deepseek.com/v1`)
- `ASTERMON_LLM_API_KEY` (stored only on Hub, never exposed to sidecar or browser)
- `ASTERMON_LLM_MODEL` (default `deepseek-chat`)
- `ASTERMON_OPENCODE_BIN` (optional path to pinned `opencode` `1.19.6` binary)
- Optional Web Push: `ASTERMON_VAPID_PUBLIC_KEY` (and `POST /api/ops/push/subscribe`)

Install and inspect the sidecar unit template:
```bash
sudo install -m 0644 deploy/astermon-opencode-sidecar.service /etc/systemd/system/
sudo systemctl daemon-reload
systemd-analyze security astermon-opencode-sidecar.service
```

## 5. Audit Verification, External Anchor & Backup Drill
- **Verify chain in UI:** Open **Ops Audit** -> click **Verify Chain** (`GET /api/ops/audit/verify`).
- **Export signed external anchor:** `GET /api/ops/audit/anchor` returns `{ seq, hash, ts, hubPubkeyB64, signatureB64 }` signed by `ops_hub.key`, and `ops::audit::ship_anchor_to_url` can POST anchors to an off-host collector.
- **Residual risk warning:** An anchor signed only by `ops_hub.key` does **not** defend against compromise of the Hub host/process itself (an attacker with access to `ops_hub.key` can forge anchors). To defend against Hub compromise, ship anchors off-host (e.g., remote syslog/WORM HTTP sink) or to a root-owned append-only file (`chattr +a`) that the `astermon` service user cannot truncate or overwrite.
- **Backup & verify drill:**
  1. Create an online SQLite backup (`VACUUM INTO '/var/backups/astermon/astermon.db'` or `astermon-backup.service`).
  2. Restore to a staging path and verify `ops_audit` integrity using the `Verify Chain` endpoint or `cargo test --lib ops::audit`.

## 6. Rate Limits & Eval Gate
- `POST /api/ops/runs`: 20 requests / 5 minutes per user.
- `POST /api/ops/enrollment-tokens`: 10 requests / 5 minutes per user.
- Run the safety & quality eval gate before deploying changes:
  ```bash
  node evals/run_evals.mjs
  ```
