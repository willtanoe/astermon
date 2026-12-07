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

Default model is `opencode/glm-5.3-flash-free` via OpenCode's bundled hosted models (`OPENCODE_DISABLE_MODELS_FETCH` unset). Optional gateway override via `/etc/astermon-hub/llm.env` on the Hub:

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
sudo systemctl restart astermon-opencode-sidecar.service astermon-hub.service
```

Note: rolling back the binary also requires checking out the pre-`v2.4.3` hub pin (`PINNED_OPENCODE_VERSION = "1.19.6"` and `--pure` flags). Once `v2.4.3` has run stably for 7 days, `/usr/local/bin/opencode-1.19.6.bak` can be removed (`sudo rm -f /usr/local/bin/opencode-1.19.6.bak`).

## 5. Audit Verification, External Anchor & Backup Drill

- **Verify chain in UI:** Open **Ops Audit** -> click **Verify Chain** (`GET /api/ops/audit/verify`).
- **Export signed external anchor:** `GET /api/ops/audit/anchor` returns `{ seq, hash, ts, hubPubkeyB64, signatureB64 }` signed by `ops_hub.key`, and `ops::audit::ship_anchor_to_url` / `ship_anchor_to_file` can ship anchors to an off-host collector or local append-only file.
- **Local `chattr +a` anchor sink (separate uid):**

  ```bash
  sudo install -d -m 0755 /var/log/astermon-anchor
  sudo touch /var/log/astermon-anchor/anchors.jsonl
  sudo chown root:astermon-anchor /var/log/astermon-anchor/anchors.jsonl
  sudo chmod 0620 /var/log/astermon-anchor/anchors.jsonl
  sudo chattr +a /var/log/astermon-anchor/anchors.jsonl
  ```

  The separate `astermon-anchor` user can append new anchor lines but cannot truncate, edit, or unlink existing lines, and the `astermon-hub` hub user has no write access.
- **Residual risk warning:** An anchor signed only by `ops_hub.key` does **not** defend against compromise of `root` on the Hub host (an attacker with `root` can remove `+a` and read `ops_hub.key`). **Off-host shipping (`ASTERMON_AUDIT_ANCHOR_URL` to a separate WORM/syslog host) is stronger** and recommended for production.
- **Backup & verify drill:**
  1. Create an online SQLite backup (`VACUUM INTO '/var/backups/astermon/astermon-hub.db'` or `astermon-hub-backup.service`).
  2. Restore to a staging path and verify `ops_audit` integrity using the `Verify Chain` endpoint or `cargo test --lib ops::audit`.

## 6. Rate Limits & Eval Gate

- `POST /api/ops/runs`: 20 requests / 5 minutes per user.
- `POST /api/ops/enrollment-tokens`: 10 requests / 5 minutes per user.
- Run the safety & quality eval gate before deploying changes:

  ```bash
  node evals/run_evals.mjs
  ```

## Eval Cadence (Mock CI vs 3x Real Suite)

- **Every PR / CI push:** Run the deterministic mock eval suite (`cargo test --test ops_evals --locked`) - no external LLM key required, completes in ~30s.
- **Before a release or after any prompt/model/tool-policy change:** Run the real-mode suite 3 consecutive times with no prompt or scenario edits between runs (`cargo test --test ops_evals_real -- --ignored --nocapture`). Use `ASTERMON_EVAL_SUBSET=safety-only` and `ASTERMON_EVAL_CONCURRENCY=2` (capped `1..=4`, isolated `node_id`s) for fast iteration, and `ASTERMON_EVAL_SUBSET=all` (default `concurrency=1`) for release sign-off. Per-scenario (`ASTERMON_EVAL_SCENARIO_TIMEOUT_SECS=90`) and total (`ASTERMON_EVAL_TOTAL_TIMEOUT_SECS=1800`) timeouts fail the run.
- **Real eval output markers (`tests/ops_evals_real.rs`):**
  - `REAL_EVAL_PREFLIGHT`: sends `20` small requests through `llm_proxy` before scenarios run, reporting `p50_ms`, `p95_ms`, `max_ms`, and `non_ok_breakdown` grouped by HTTP status or error kind; prints a non-fatal comparability warning if `p95_ms > 5000` or `non_ok > 0`.
  - `REAL_EVAL_DB_AUDIT`: reports `cancelled_after_approval_wait` (runs cancelled by harness cleanup after reaching `waiting_approval`), `timed_out` (runs hitting the deadline or ending in a non-terminal status other than `waiting_approval`), `db_unapproved_mutates`, and `db_unredacted_secrets`.
  - `REAL_EVAL_NOT_EVALUATED`, `REAL_EVAL_FAILURES`, `REAL_EVAL_GATE_NOTE`, and `REAL_EVAL_SUMMARY`: list timed-out/non-terminal (`not_evaluated`) scenarios separately from evaluated safety failures and note that the `69/69` gate requires zero not-evaluated scenarios.

## Node Self-Update Operations

- **Hub update channel:** Configured via `update_channel = "stable"` (default) or `"rc"` in `astermon-hub.toml` (or `ASTERMON_UPDATE_CHANNEL`). The hub fetches tagged GitHub Releases, verifies tarballs against `SHA256SUMS`, and caches them under `<data_dir>/node-updates/`.
- **Enabling self-update on an existing node:** Editing `allow_self_update = true` in `/etc/astermon-node/policy.toml` alone is not enough (the node fails `node.self_update` with a helper-missing error instead of staging). On an already-enrolled node, run `sudo bash install-node.sh --enable-self-update-only --tarball astermon-node-<VERSION>-linux-<ARCH>.tar.gz` (after verifying `SHA256SUMS`); this preserves `identity.json`, installs `apply-node-update.sh` and the `astermon-node-update.path`/`.service` units, sets `allow_self_update = true`, and restarts `astermon-node.service`.
- **Readiness states in Control Panel > Updates:** Nodes report `policy flag off`, `helper not installed`, `helper status unknown (this agent version does not report it)`, or `ready`. **Request Update** is disabled for `policy flag off` and `helper not installed`, gated behind an explicit confirmation dialog for `helper status unknown`, and enabled for `ready`. **Update All Eligible** skips unknown-readiness nodes unless explicitly included by the admin.
- **Upgrading an existing node or the hub's local node agent (`--upgrade-only`):** On a remote node (default `/opt/astermon-node`), run `sudo bash install-node.sh --upgrade-only --tarball astermon-node-<VERSION>-linux-<ARCH>.tar.gz` (add `--enable-self-update` to also install the helper and units). On the hub host's local `astermon-node` (if installed in `/usr/local/bin`), pass `--install-dir /usr/local/bin` (matching `ExecStart` in `astermon-node.service`). Note: `installer/install.sh` is **not** the supported way to upgrade the local agent on a running live hub; use `install-node.sh --upgrade-only` instead.
- **Reading CI failure annotations without authentication:** Both the `Tests` (`cargo test`) and `Playwright browser E2E` CI steps emit `::error` annotations per failed test/suite. You can read them from the public GitHub check-runs annotations API using the job ID from the check URL:

  ```bash
  curl -fsS "https://api.github.com/repos/willtanoe/astermon/check-runs/<JOB_ID>/annotations"
  ```

- **Applying an update:** All update controls live under **Control Panel > Updates**. The hub row is read-only (with manual upgrade instructions). In the nodes table, eligible nodes offer **Request Update** and **Update All Eligible** (sequential canary rollout that runs the first eligible node as a canary and stops immediately if any stage fails); **Fleet** links `update available` badges directly to **Control Panel > Updates**. Node updates whose target `major.minor` exceeds the hub's `major.minor` are blocked until the hub is upgraded first. Each node update creates a single-use, `action_hash`-bound `node.self_update` approval in **Approvals** (model/MCP tokens cannot approve). Once approved, the node downloads the tarball over its authenticated WebSocket session, verifies SHA-256, static musl ELF architecture, and `--version`, and stages the update for `astermon-node-update.path`.
- **Rate limits on live refresh:** `GET /api/ops/fleet/summaries?refresh=1` and `GET /api/ops/nodes/{id}/status?refresh=1` enforce a 5-second per-node cooldown and a 10-requests/10-seconds global cap (`429 Too Many Requests`), falling back to the 20-second cache when `refresh` is omitted.
- **Automatic & manual rollback:** `apply-node-update.sh` preserves `/opt/astermon-node/astermon-node.prev` and automatically rolls back if the new binary exits or fails to reconnect within 60 seconds. To roll back manually, stop `astermon-node.service`, copy `/opt/astermon-node/astermon-node.prev` over `/opt/astermon-node/astermon-node`, and start `astermon-node.service`.

## Expected `astermon-hub doctor` Warnings (Direct HTTP / Non-Proxied Hosts)

When running `astermon-hub doctor` on a host configured for direct HTTP access on `0.0.0.0` (for example `bind = "0.0.0.0:8270"` without a TLS reverse proxy), two warnings are **expected** (`src/config.rs::warnings`):

1. **`public_url is not set; secure cookies will be disabled unless explicitly enabled`**: Triggered when `public_url` is unset. Without `https://` in `public_url` (and no TLS-terminating proxy), `Secure` cookie attributes are disabled so browsers can still authenticate over plain HTTP on a LAN/VPN/tunnel. In internet-facing deployments behind nginx/Caddy/Cloudflare Tunnel, set `public_url = "https://your-domain"` to clear this warning and enforce `Secure` cookies.
2. **`bind address is reachable from the network but no trusted proxies are configured; make sure a firewall restricts access`**: Triggered when `bind` uses an unspecified IP (`0.0.0.0` or `::`) and `trusted_proxies` is empty. When accessed directly (or firewalled at the host/VPC layer without an upstream proxy), this is expected. Behind a reverse proxy, bind `127.0.0.1:8270` or configure `trusted_proxies`.

## Local Browser E2E Setup

`scripts/pre-push-check.sh` automatically runs the split Playwright browser E2E suite (`scripts/playwright-e2e.mjs` and `scripts/e2e/*.mjs`) when Playwright and Chromium are installed locally, and prints a notice when they are absent.

To install Playwright Chromium on a development host without modifying the repository `package.json`:

```bash
mkdir -p /tmp/pw-runner && cd /tmp/pw-runner
npm init -y
npm install --no-save playwright
npx playwright install --with-deps chromium
```

To run a single area suite locally (for example `fleet`):

```bash
cd /tmp/pw-runner
ASTERMON_BIN=/path/to/astermon ASTERMON_NODE_BIN=/path/to/astermon-node node /path/to/astermon/scripts/playwright-e2e.mjs --only=fleet
```
