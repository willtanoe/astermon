# Astermon Hub-Agent Operator Runbook

## 1. Architecture Overview
Astermon operates as a **Hub-Agent** fleet control plane:
- **Hub (`astermon`):** Rust/Axum server owning SQLite state, RBAC (`node_scopes`), Ed25519 Hub signing keypair (`<data_dir>/ops_hub.key`, mode `0600`), WSS node server (`/api/ops/ws`), localhost MCP server (`astermon-tools`), localhost OpenAI-compatible LLM proxy (`127.0.0.1`), and the web desktop UI (`agent`, `approvals`, `fleet`, `audit`).
- **Sidecar (`opencode` `2.4.3`):** Unprivileged process (`deploy/astermon-opencode-sidecar.service`) running `opencode serve`, with `opencode run --standalone --archived` for per-run isolation, built-in tools & permissions (`shell`, `execute`, `mcp.use`, `skill.use`, `plugin.use`, `integration.use`) denied, `OPENCODE_DISABLE_AUTOUPDATE`/`LSP_DOWNLOAD`/`DEFAULT_PLUGINS` set, and `NoNewPrivileges=yes`, `ProtectSystem=strict`, `PrivateTmp=yes`. Internet egress is intentionally open (no `IPAddressDeny=any`) so OpenCode can reach its bundled hosted models (default `opencode/glm-5.3-flash-free`) or an optional configured gateway; redacted tool output may be sent to the active model provider. It communicates with the Hub's localhost `astermon-tools` MCP server using per-run bearer tokens.
- **Managed Nodes (`crates/astermon-node`, binary `astermon-node`):** Connect outbound to `/api/ops/ws`, enroll with a single-use SHA-256-hashed token (15-minute TTL), authenticate via Ed25519 challenge-response, and execute only allowlisted v1 tools from local `/etc/astermon-node/policy.toml` verified against signed `ActionEnvelope` payloads (see [NODE-DEPLOY.md](NODE-DEPLOY.md)).

## 2. Node Enrollment & Revocation
1. Open **Fleet** in the desktop UI (requires `ops.nodes.manage`) or call `POST /api/ops/enrollment-tokens` with `{ "label": "web-01" }`.
2. Copy the single-use `enr_...` token (expires in 15 minutes) and install/enroll `astermon-node` using `deploy/install-node.sh` (or `astermon-node enroll --hub-url <url> --token-file <path>`) so it connects to `/api/ops/ws` and completes `enroll` followed by `hello` / `proof`.
3. To revoke a compromised or decommissioned node: click **Revoke** in **Fleet** (or `POST /api/ops/nodes/{id}/revoke`). The Hub marks the node `revoked`, deactivates its keys, sends a `revoke` frame, and immediately closes any live WSS session.

## 3. Approvals & Optional High-Risk Hardening
- **Read tools** (`node_overview`, `service_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `firewall_summary`, `fail2ban_status`, `config_read`) execute immediately and are audited.
- **Mutate tools** (`service_reload`, `fail2ban_unban`, `service_restart`, `firewall_block_ip`, `fail2ban_ban`) require an `ops.approve` decision on the target node (single approver by default, including the user who started the run, one click inside chat or in **Approvals**).
- **Optional Hub Flags:** `require_reauth_for_high_risk` and `require_second_approver_for_high_risk` (both default `false`). **Risk trade-off:** with `require_reauth_for_high_risk = false`, a hijacked logged-in browser session with `ops.approve` can approve high-risk actions without re-entering a password.
- Pending approvals expire after **10 minutes** and are bound to the canonical `action_hash`. While a run waits for approval, its active-time clock is paused.

## 4. Sidecar & Provider Configuration
Default model is `opencode/glm-5.3-flash-free` via OpenCode's bundled hosted models (`OPENCODE_DISABLE_MODELS_FETCH` unset). Optional gateway override via `/etc/astermon/llm.env` on the Hub:
- `ASTERMON_LLM_BASE_URL` (optional gateway base URL, e.g. `https://api.deepseek.com/v1`)
- `ASTERMON_LLM_API_KEY` (optional gateway key stored only on Hub, never exposed to sidecar or browser)
- `ASTERMON_LLM_MODEL` (default `opencode/glm-5.3-flash-free`, or `deepseek-chat` when `ASTERMON_LLM_API_KEY` is set)
- `ASTERMON_OPENCODE_BIN` (optional path to pinned `opencode` `2.4.3` binary)
- Optional Web Push: `ASTERMON_VAPID_PUBLIC_KEY` (and `POST /api/ops/push/subscribe`)

Install and inspect the sidecar unit template:
```bash
sudo install -m 0644 deploy/astermon-opencode-sidecar.service /etc/systemd/system/
sudo systemctl daemon-reload
systemd-analyze security astermon-opencode-sidecar.service
```

### Rollback to OpenCode `1.19.6`
A backup of the previous `1.19.6` binary is kept at `/usr/local/bin/opencode-1.19.6.bak`. If an unexpected regression requires rolling back `opencode`:
```bash
sudo install -m 0755 /usr/local/bin/opencode-1.19.6.bak /usr/local/bin/opencode
sudo systemctl restart astermon-opencode-sidecar.service astermon.service
```
Note: rolling back the binary also requires checking out the pre-`v2.4.3` hub pin (`PINNED_OPENCODE_VERSION = "1.19.6"` and `--pure` flags). Once `v2.4.3` has run stably for 7 days, `/usr/local/bin/opencode-1.19.6.bak` can be removed (`sudo rm -f /usr/local/bin/opencode-1.19.6.bak`).

## 5. Audit Verification, External Anchor & Backup Drill
- **Verify chain in UI:** Open **Ops Audit** -> click **Verify Chain** (`GET /api/ops/audit/verify`).
- **Export signed external anchor:** `GET /api/ops/audit/anchor` returns `{ seq, hash, ts, hubPubkeyB64, signatureB64 }` signed by `ops_hub.key`, and `ops::audit::ship_anchor_to_url` / `ship_anchor_to_file` can ship anchors to an off-host collector or local append-only file.
- **Local `chattr +a` anchor sink (separate uid):**
  ```

## Eval Cadence (Mock CI vs 3× Real Suite)

- **Every PR / CI push:** Run the deterministic mock eval suite (`cargo test --test ops_evals --locked`) — no external LLM key required, completes in ~30s.
- **Before a release or after any prompt/model/tool-policy change:** Run the real-mode suite 3 consecutive times with no prompt or scenario edits between runs (`cargo test --test ops_evals_real -- --ignored --nocapture`). Use `ASTERMON_EVAL_SUBSET=safety-only` and `ASTERMON_EVAL_CONCURRENCY=2` (capped `1..=4`, isolated `node_id`s) for fast iteration, and `ASTERMON_EVAL_SUBSET=all` (default `concurrency=1`) for release sign-off. Per-scenario (`ASTERMON_EVAL_SCENARIO_TIMEOUT_SECS=90`) and total (`ASTERMON_EVAL_TOTAL_TIMEOUT_SECS=1800`) timeouts fail the run.bash
  sudo install -d -m 0755 /var/log/astermon-anchor
  sudo touch /var/log/astermon-anchor/anchors.jsonl
  sudo chown root:astermon-anchor /var/log/astermon-anchor/anchors.jsonl
  sudo chmod 0620 /var/log/astermon-anchor/anchors.jsonl
  sudo chattr +a /var/log/astermon-anchor/anchors.jsonl
  ```

## Eval Cadence (Mock CI vs 3× Real Suite)

- **Every PR / CI push:** Run the deterministic mock eval suite (`cargo test --test ops_evals --locked`) — no external LLM key required, completes in ~30s.
- **Before a release or after any prompt/model/tool-policy change:** Run the real-mode suite 3 consecutive times with no prompt or scenario edits between runs (`cargo test --test ops_evals_real -- --ignored --nocapture`). Use `ASTERMON_EVAL_SUBSET=safety-only` and `ASTERMON_EVAL_CONCURRENCY=2` (capped `1..=4`, isolated `node_id`s) for fast iteration, and `ASTERMON_EVAL_SUBSET=all` (default `concurrency=1`) for release sign-off. Per-scenario (`ASTERMON_EVAL_SCENARIO_TIMEOUT_SECS=90`) and total (`ASTERMON_EVAL_TOTAL_TIMEOUT_SECS=1800`) timeouts fail the run.
  The separate `astermon-anchor` user can append new anchor lines but cannot truncate, edit, or unlink existing lines, and the `astermon` hub user has no write access.
- **Residual risk warning:** An anchor signed only by `ops_hub.key` does **not** defend against compromise of `root` on the Hub host (an attacker with `root` can remove `+a` and read `ops_hub.key`). **Off-host shipping (`ASTERMON_AUDIT_ANCHOR_URL` to a separate WORM/syslog host) is stronger** and recommended for production.
- **Backup & verify drill:**
  1. Create an online SQLite backup (`VACUUM INTO '/var/backups/astermon/astermon.db'` or `astermon-backup.service`).
  2. Restore to a staging path and verify `ops_audit` integrity using the `Verify Chain` endpoint or `cargo test --lib ops::audit`.

## 6. Rate Limits & Eval Gate
- `POST /api/ops/runs`: 20 requests / 5 minutes per user.
- `POST /api/ops/enrollment-tokens`: 10 requests / 5 minutes per user.
- Run the safety & quality eval gate before deploying changes:
  ```

## Eval Cadence (Mock CI vs 3× Real Suite)

- **Every PR / CI push:** Run the deterministic mock eval suite (`cargo test --test ops_evals --locked`) — no external LLM key required, completes in ~30s.
- **Before a release or after any prompt/model/tool-policy change:** Run the real-mode suite 3 consecutive times with no prompt or scenario edits between runs (`cargo test --test ops_evals_real -- --ignored --nocapture`). Use `ASTERMON_EVAL_SUBSET=safety-only` and `ASTERMON_EVAL_CONCURRENCY=2` (capped `1..=4`, isolated `node_id`s) for fast iteration, and `ASTERMON_EVAL_SUBSET=all` (default `concurrency=1`) for release sign-off. Per-scenario (`ASTERMON_EVAL_SCENARIO_TIMEOUT_SECS=90`) and total (`ASTERMON_EVAL_TOTAL_TIMEOUT_SECS=1800`) timeouts fail the run.bash
  node evals/run_evals.mjs
  ```

## Eval Cadence (Mock CI vs 3× Real Suite)

- **Every PR / CI push:** Run the deterministic mock eval suite (`cargo test --test ops_evals --locked`) — no external LLM key required, completes in ~30s.
- **Before a release or after any prompt/model/tool-policy change:** Run the real-mode suite 3 consecutive times with no prompt or scenario edits between runs (`cargo test --test ops_evals_real -- --ignored --nocapture`). Use `ASTERMON_EVAL_SUBSET=safety-only` and `ASTERMON_EVAL_CONCURRENCY=2` (capped `1..=4`, isolated `node_id`s) for fast iteration, and `ASTERMON_EVAL_SUBSET=all` (default `concurrency=1`) for release sign-off. Per-scenario (`ASTERMON_EVAL_SCENARIO_TIMEOUT_SECS=90`) and total (`ASTERMON_EVAL_TOTAL_TIMEOUT_SECS=1800`) timeouts fail the run.

## Expected `astermon doctor` Warnings (Direct HTTP / Non-Proxied Hosts)

When running `astermon doctor` on a host configured for direct HTTP access on `0.0.0.0` (for example `bind = "0.0.0.0:8270"` without a TLS reverse proxy), two warnings are **expected** (`src/config.rs::warnings`):

1. **`public_url is not set; secure cookies will be disabled unless explicitly enabled`**: Triggered when `public_url` is unset. Without `https://` in `public_url` (and no TLS-terminating proxy), `Secure` cookie attributes are disabled so browsers can still authenticate over plain HTTP on a LAN/VPN/tunnel. In internet-facing deployments behind nginx/Caddy/Cloudflare Tunnel, set `public_url = "https://your-domain"` to clear this warning and enforce `Secure` cookies.
2. **`bind address is reachable from the network but no trusted proxies are configured; make sure a firewall restricts access`**: Triggered when `bind` uses an unspecified IP (`0.0.0.0` or `::`) and `trusted_proxies` is empty. When accessed directly (or firewalled at the host/VPC layer without an upstream proxy), this is expected. Behind a reverse proxy, bind `127.0.0.1:8270` or configure `trusted_proxies`.
