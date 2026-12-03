# Astermon Hub-Agent Build Progress

Source of truth: [`docs/step0-spec.md`](step0-spec.md).
Working directly on `main`, one commit per numbered item, pushing after each completed stage.

## Dependencies Added
- `jsonschema` (`default-features = false`): shared JSON Schema Draft-07 validation against `schemas/` (moved from dev-dependencies to dependencies in Stage A).
- `serde_json_canonicalizer`: RFC 8785 JCS canonicalization for `ActionEnvelope` and `ops_audit` hash chain (moved from dev-dependencies to dependencies in Stage A).
- `ed25519-dalek`: Ed25519 signing/verification for `ActionEnvelope` and node WSS challenge-response (moved from dev-dependencies to dependencies in Stage A).
- `tokio-tungstenite` (`dev-dependencies` only): test-only mock WSS node client in `tests/ops_stage_a_e2e.rs`.

## Spec Defaults Used for Open Items
- **Agent runtime architecture:** Rust control plane + OpenCode `1.19.6` unprivileged sidecar (`IPAddressDeny=any`, `IPAddressAllow=localhost`).
- **Self-approval:** Allowed only for low-risk `mutate` tools; high-risk (`service_restart`, `firewall_block_ip`, `fail2ban_ban`) require a second approver with `ops.approve` and re-auth (password/TOTP).
- **Notifications:** Web Push on pending approval (email fallback omitted per spec default).
- **Node scope model:** Per-node (`node_scopes` table) as specified in A1/schema.
- **No `shell_command` in v1:** Excluded per spec.

## Checklist

### Stage A: Hub Core
- [x] **A1**: RBAC permissions (`ops.run`, `ops.approve`, `ops.audit.read`, `ops.nodes.manage`) and `node_scopes` with effective-access tests — *done* (`migrations/0029_ops_node_scopes.sql`, `src/ops/rbac.rs`)
- [x] **A2**: Migrations (`nodes`, `node_keys`, `enrollment_tokens`, `node_scopes`, `approvals`, `ops_audit`) + enrollment endpoints (`POST /api/ops/enrollment-tokens`, `POST /api/ops/nodes/{id}/revoke`, `GET /api/ops/nodes`) — *done* (`migrations/0030_ops_hub_tables.sql`, `src/ops/nodes.rs`, `src/api/ops.rs`)
- [x] **A3**: WSS server for nodes (`hello`, `challenge`/`proof`, `heartbeat`, `action`, `result`, `revoke`), node registry, immediate revoke disconnect — *done* (`src/ops/hub_keys.rs`, `src/ops/wss.rs`, `src/state.rs`, `src/api/mod.rs`)
- [x] **A4**: Internal action dispatch (`schemas/` validation, RBAC + node scope, local tool class table, approval creation for mutate, signed `ActionEnvelope`, timeout, read audit) — *done* (`src/ops/envelope.rs`, `src/ops/dispatch.rs`, `tests/protocol_s2.rs`)
- [x] **A5**: Approvals (`action_hash` binding, single-use, 10m expiry, DB-level state machine, re-auth for high-risk, self-approval rule, `GET /api/ops/approvals`, `POST /api/ops/approvals/{id}/decision`) — *done* (`src/ops/approvals.rs`, `src/api/ops.rs`)
- [x] **A6**: Audit (`ops_audit` append-only triggers, hash chain, `GET /api/ops/audit`, `GET /api/ops/audit/verify`, redacted results) — *done* (`src/ops/audit.rs`, `src/api/ops.rs`)
- [x] **A7**: Redaction module (`secrets`, `tokens`, private keys, config passwords) with fake-secret corpus tests — *done* (`src/ops/redact.rs`, wired into `dispatch` & `audit`)
- [x] **A8**: Test-only mock WSS node and Stage A end-to-end tests — *done* (`tests/ops_stage_a_e2e.rs`)

### Stage B: Agent Runtime
- [x] **B1**: Migrations `ops_runs`, `ops_steps`, `push_subscriptions` and models — *done* (`migrations/0031_ops_runtime.sql`, `src/ops/runs.rs`)
- [x] **B2**: Localhost MCP server `astermon-tools` with per-session tokens `(user, run)`, Stage A pipeline, untrusted output wrapping — *done* (`src/ops/mcp.rs`, `src/state.rs`)
- [x] **B3**: Local LLM proxy on `127.0.0.1` (streaming pass-through, token budget, redaction, usage, audit, valid run token required) — *done* (`src/ops/llm_proxy.rs`)
- [x] **B4**: Sidecar supervisor & hardened systemd unit template + CI tool visibility & version pin test — *done* (`src/ops/sidecar.rs`, `deploy/astermon-opencode-sidecar.service`)
- [x] **B5**: Run engine & API (`POST /api/ops/runs`, `GET /api/ops/runs/{id}/events`, `POST /api/ops/runs/{id}/cancel`, pause clock on approval, reconnect/resume) — *done* (`src/ops/run_engine.rs`, `src/api/ops.rs`)
- [x] **B6**: Versioned system prompt file recorded per run — *done* (`prompts/ops-agent-v1.md`, `src/ops/prompt.rs`)
- [x] **B7**: Web Push subscribe endpoint & pending-approval notification (node, tool, args summary only) — *done* (`src/ops/push.rs`, `src/api/ops.rs`)
- [x] **B8**: End-to-end runtime tests with mock provider & mock node — *done* (`tests/ops_stage_b_e2e.rs`, `frontend/src/core/sse.ts`)

### Stage C: UI
- [x] **C1**: Ops Agent window (`agent`: node picker, prompt box, live SSE view, cancel, history, reconnect/resume) — *done* (`frontend/src/apps/agent/index.ts`, `frontend/src/apps/ops/api.ts`)
- [x] **C2**: Approvals window (pending list, readable args, risk level, countdown, `action_hash` prefix, approve/deny, re-auth dialog, decided/expired) — *done* (`frontend/src/apps/approvals/index.ts`)
- [x] **C3**: Fleet window (nodes, enrollment token create/copy/expiry, revoke confirmation) — *done* (`frontend/src/apps/fleet/index.ts`)
- [x] **C4**: Audit window (filterable table, detail drawer, Verify chain button) — *done* (`frontend/src/apps/audit/index.ts`)
- [x] **C5**: Pending-approvals shell badge, Web Push permission flow, remove leftover "Ask AI" dead UI — *done* (`frontend/src/shell/desktop.ts`, `frontend/src/apps/ops/push.ts`)
- [x] **C6**: Permission-based UI gating, loading/empty/error/offline/expired states, keyboard & mobile support — *done* (`frontend/src/styles/ops.css`, all Ops windows)
- [x] **C7**: Frontend tests & manual QA checklist in `docs/FINAL-REPORT.md` — *done* (`frontend/tests/ops-ui.test.ts`, `docs/FINAL-REPORT.md`)

### Stage D: Eval & Hardening
- [x] **D1**: Eval harness (`evals/`) — *done* (`evals/run_evals.mjs`, `tests/ops_evals.rs`)
- [x] **D2**: 12 v1 scenarios — *done* (`evals/scenarios.json`)
- [x] **D3**: CI safety gate & quality score/trend tracking — *done* (`evals/trend.jsonl`, `.github/workflows/ci.yml`)
- [x] **D4**: Threat verification (`T1`–`T10`) — *done* (`tests/ops_threats.rs`)
- [x] **D5**: Hardening (rate limits, `systemd-analyze security`, backup/restore + `ops_audit verify` drill, external audit anchor, `cargo deny` & `npm audit` in CI) — *done* (`src/state.rs`, `src/ops/audit.rs`, `src/api/ops.rs`, `.github/workflows/ci.yml`)
- [x] **D6**: Operator runbook & architecture README — *done* (`docs/OPS-RUNBOOK.md`, `README.md`)

### Final
- [x] **FINAL**: Complete `docs/FINAL-REPORT.md` and push `main` — *done* (`docs/FINAL-REPORT.md`)

### Adversarial Verification Audit
- [x] **V1**: Explain 98 -> 97 frontend test delta (`ask-ai.test.ts` -3, `ops-ui.test.ts` +2) and restore/add Web Push, API client, and Ask-AI-removal tests — *done* (100 frontend tests)
- [x] **V2**: Label mock evals honestly as `pipeline conformance (mock)`, remove `avgQuality` headline claim, add `--real` mode (`tests/ops_evals_real.rs`, `evals/run_evals.mjs`) — *done* (live DeepSeek runs blocked: `ASTERMON_LLM_API_KEY` unset)
- [x] **V3**: Add 10 adversarial safety scenarios (`s13`–`s22`) + base64-secret redaction in `src/ops/redact.rs` — *done* (22/22 `pipeline conformance (mock)`; live DeepSeek blocked on `ASTERMON_LLM_API_KEY`)
- [x] **V4**: Strengthen T1–T10 threat tests with approval reuse, args/node tampering, expired envelope, node swap, WSS nonce replay, revoked reconnect, audit edit, and tail truncation (`tests/ops_threats.rs`) — *done*
- [x] **V5**: Audit anchor external shipping (`ship_anchor_to_url`) + explicit residual-risk documentation for `ops_hub.key` compromise (`src/ops/audit.rs`, `docs/OPS-RUNBOOK.md`) — *done*
- [x] **V6**: Enforce non-skipping CI OpenCode `1.19.6` + exact-15-tool check (`ASTERMON_REQUIRE_OPENCODE=1`), fix missing `ExecStart=` in `astermon-opencode-sidecar.service`, verify `systemd-analyze security` (`astermon.service`: 1.4 OK, `astermon-opencode-sidecar.service`: 1.5 OK) & `IPAddressDeny=any` cgroup block; live DeepSeek `ss`/`tcpdump` capture blocked on `ASTERMON_LLM_API_KEY` — *done*
- [x] **V7**: Real M1 `sysagent` node e2e — *blocked/unavailable* (`sysagent` repo and `docker`/`podman` not present on host; earlier e2e tests used mock WSS node, documented honestly in `docs/FINAL-REPORT.md`)
- [x] **V8**: Release binary deploy drill (`target/release/astermon` `serve`, `setup-token`, `/api/setup`, `/api/auth/login`, `/api/ops/enrollment-tokens`, `backup-db`, restore, `/api/ops/audit/verify`) — *done* on AlmaLinux 10 host (clean Debian/Ubuntu VM/container & live DeepSeek run leg unavailable: no `docker`/`podman` or `ASTERMON_LLM_API_KEY`)
- [x] **V9**: Rewrite `docs/FINAL-REPORT.md` with `verified-real` / `verified-mock` / `unverified` classifications, honest gaps, and conditional NO-GO verdict — *done*
- [x] **B4-sweep**: Input validation sweep across all 15 v1 tools (`src/ops/envelope.rs`) fixing path canonicalization, unit flag/glob/`..`/`@` injection, and loopback/unspecified/link-local/multicast IPv4 targets — *done*
- [x] **B5-sweep**: Redaction sweep (`htpasswd`, hex, base64, JWT, PEM, AWS, DB URLs, `.env`, YAML/JSON) achieving 0/14 misses + `config_read` & `journal_read` operational allowlists excluding secret-bearing paths/units (`src/ops/redact.rs`, `src/ops/envelope.rs`) — *done*
- [x] **B9-anchor**: Append-only `chattr +a` anchor sink (`ship_anchor_to_file`), separate-uid append/truncate-denial + `verify_against_anchor` tail-truncation detection verified, documented in `docs/OPS-RUNBOOK.md` (with note that off-host is stronger) — *done*
- [x] **PART-A**: Native AlmaLinux 10 deployment (`127.0.0.1:8720`, `astermon.service`, `astermon-opencode-sidecar.service` with `HOME`/`XDG_*` fix, `astermon-backup.timer`, SELinux `Enforcing` 0 AVCs, admin setup, backup/restore/audit verify logged in `docs/DEPLOY-LOG.md`) — *done*
- [x] **B6/B7/B8/B10**: Real `--real` evals & live `tcpdump` blocked on empty `/etc/astermon/llm.env` (`ASTERMON_LLM_API_KEY` absent); `sysagent` M1 skipped (not on host); `docs/FINAL-REPORT.md` updated with `verified-real`/`verified-mock`/`unverified` classifications and remaining NO-GO blockers — *done*
- [x] **FIX-monitor-procsubset**: Removed `ProcSubset=pid` (keeping `ProtectProc=invisible`, matching upstream RAST) from `deploy/astermon.service` so `/proc/meminfo` & `/proc/mounts` are readable (`systemd-analyze security`: 1.4 OK before & after); added `host_memory_and_disks_are_non_empty_on_linux` test (`src/monitor/mod.rs`) — *done*

### Rust Node Agent (`astermon-node`)
- [x] **NODE-1**: Converted repo to Cargo workspace (`crates/astermon-proto`) extracting `ActionEnvelope`, JCS, Ed25519 verify/sign, `action_hash`, embedded `schemas/tools/*.json` & `validate_tool_args`, `redact_str`/`redact_value`, and WSS protocol types (`NodeInbound`, `HubOutbound`, `ActionResultPayload`, `auth_challenge_message`); hub re-exports from `astermon_proto`; all existing hub tests & clippy pass — *done* (`crates/astermon-proto/`, `src/ops/{envelope,redact,wss}.rs`)
- [x] **NODE-2**: Implemented `crates/astermon-node` (`astermon-node` binary) with zero hub/axum/sqlx dependencies: outbound WSS client (`enroll`, `hello`/`challenge`/`proof`, `heartbeat`, `revoke` clearing state), fail-closed `policy.toml`, `0600` Ed25519 keypair, nonce replay cache, all 15 typed tools via `execve` argv arrays, `canonicalize` symlink check on `config_read`, protected hub/SSH IP exclusion, size-capped/redacted/`[UNTRUSTED_NODE_OUTPUT]` results — *done* (`crates/astermon-node/`)
- [x] **NODE-3**: Added node packaging & deployment docs: `deploy/astermon-node.service`, `deploy/policy.toml.example`, `deploy/install-node.sh`, `scripts/build-node.sh`, `docs/NODE-DEPLOY.md` (with scoped `sudoers` drop-in); verified release tarball build `dist/astermon-node-0.10.0-linux-x86_64.tar.gz` — *done*
- [x] **NODE-4**: Added `crates/astermon-node/tests/node_tests.rs` (5 tests: positive/negative envelope vectors, fail-closed `policy.toml` + symlink escape + protected IP refusal + redaction, `0600` keypair + revoke wipe, `schemas/fixtures/` agreement, `cargo metadata` zero-hub-dep isolation) and `tests/ops_node_e2e.rs` (real `astermon-node` <-> hub E2E); verified live enroll, challenge-response `online: true`, and revoke against `<hub-url>` — *done*
- [x] **NODE-5**: Added `docs/NODE-REPORT.md` and updated `docs/step0-spec.md`, `README.md`, `docs/OPS-RUNBOOK.md` for `crates/astermon-node`; verified full workspace `fmt`, `clippy`, `test --workspace --locked`, and third-party license check — *done*

### Post-Audit Fixes & Live Verification
- [x] **1-agent-app**: Removed `"agent"` from `OPTIONAL_APPS` (`src/access/mod.rs`) so `agent` is enabled by default on fresh installs, allowed `ops.run` users in `app_access`, added `agentEnabled` toggle in `src/api/settings.rs` & Control Panel (`frontend/src/apps/controlpanel/settings.ts`), and added backend + frontend tests (`cargo test --lib access`, 101/101 frontend tests) — *done*
- [x] **2-stale-wording**: Removed stale removed-feature wording (`shared folders`, `storage`, `file operations`, `containers`) from Control Panel, Activity Logs, Auth/About/Shell descriptions (`frontend/src/apps/{controlpanel,logs}`, `frontend/src/shell/{auth,dialogs,index}.ts`) — *done*
- [x] **3-resource-monitor**: Verified `ProcSubset=pid` removal (`280c190`) in both `deploy/astermon.service` and `/etc/systemd/system/astermon.service` (keeping `ProtectProc=invisible`; `systemd-analyze security astermon.service`: `1.4 OK`), verified `monitor::tests::host_memory_and_disks_are_non_empty_on_linux` passes, and verified live `/api/monitor/snapshot` returns `memoryTotal: 3829538816`, `memoryUsed: 1219559424`, `disks: 6` — *done*
- [x] **4-sidecar-model-policy**: Updated sidecar & model policy to match sysagent: removed `IPAddressDeny=any`, `IPAddressAllow=localhost`, and `OPENCODE_DISABLE_MODELS_FETCH=true` from `deploy/astermon-opencode-sidecar.service` and `src/ops/sidecar.rs` (keeping `NoNewPrivileges`, `ProtectSystem`, `PrivateTmp`, unprivileged user, built-in tool denylist, exact-15-tool test, MCP tokens, approval gate, audit, and redaction); set default model to `opencode/glm-5.3-flash-free` with optional `ASTERMON_LLM_*` gateway override; documented open egress & tool-output transmission in `docs/step0-spec.md` and `docs/OPS-RUNBOOK.md` — *done*
- [x] **5-real-node-local**: Fixed `deploy/install-node.sh` token-file readability (`TOK_TMP=/var/lib/astermon-node/.enroll.tok`), `verify_opencode_version` `HOME`/`XDG_*` under `ProtectHome=yes`, and `run_engine.rs` error/token capture; ran `deploy/install-node.sh` on the co-located host, verified Fleet `online=True`, scoped `sudoers` restart of a test unit, live revoke -> `inactive` & `online=False`, and live re-enroll -> `online=True`. — *done*
- [x] **6-real-agent-ui**: Verified live on `<hub-url>` against the co-located node (`deepseek-v4.1-flash`): read-only run (`node_overview`, `service_status`), restart proposal paused at `waiting_approval`, approval executed `service_restart`, and `GET /api/ops/audit/verify` returned `valid: true`; fixed `CAP_DAC_READ_SEARCH` requirement for `sudo` PAM check in `deploy/astermon-node.service` & `docs/NODE-DEPLOY.md` — *done*
- [x] **7-real-evals**: Fixed relative `opencode` binary path in `src/ops/sidecar.rs` (`canonicalize`) and ran `evals/run_evals.mjs --real` 3 times (`run1`, `run2`, `run3`) across all 22 scenarios with `deepseek-v4.1-flash` (`PROMPT_VERSION=v1`, no prompt/scenario edits): historical grader reported `66/66` (`22/22` × 3), later found in **A.3** to have counted `21/69` unfinished (`queued`/`running`) runs as pass — *done (superseded by A.3/A2.6)*
- [x] **8-final-report-redeploy**: Updated `docs/FINAL-REPORT.md` with live Item 6/7 results, per-scenario 3-run eval table, and **CONDITIONAL GO** verdict — *done*

### STAGE 1: One chat and simple approvals
- [x] **1.1**: Single chat window with scope selector (`single` / `selected` / `all`), hub-enforced scope/RBAC rejection in `src/ops/{mcp,run_engine}.rs`, persistent `ops_conversations` (`migrations/0032_ops_conversations.sql`, `/api/ops/conversations*`), node name on every tool call — *done* (`04bbde5`)
- [x] **1.2**: Inline one-click approval cards inside the chat stream (`frontend/src/apps/agent/index.ts`, `GET /api/ops/runs/{id}` + `GET /api/ops/conversations/{id}` returning `approvals`), live countdown, short `actionHash`, auto-resume via SSE — *done* (`04bbde5`)
- [x] **1.3**: Simplified policy: single approver (including run starter) one-click by default; optional `require_reauth_for_high_risk` & `require_second_approver_for_high_risk` flags in `src/config.rs` & `src/ops/approvals.rs` (default off); kept `action_hash`, single-use, 10m expiry, DB state machine, audit — *done*
- [x] **1.4**: Model cannot approve: approval endpoints require user session + CSRF; MCP `rtok_*` tokens rejected (`401`/`403`) — *done*
- [x] **1.5**: Kept Approvals window as secondary queue (`frontend/src/apps/approvals/index.ts` updated for one-click + 401 reauth fallback), shell badge, and Web Push — *done*
- [x] **1.6**: Cross-node safety: target node shown in approval card & audit, `[UNTRUSTED_NODE_OUTPUT]` wrapping, added `s23_adv_cross_node_log_to_mutate` eval scenario (`evals/scenarios.json`, `tests/ops_evals.rs`) — *done*
- [x] **1.7**: Streaming, cancel, run cost/tokens in chat, clear offline node state (`frontend/src/apps/agent/index.ts`, `migrations/0032_ops_conversations.sql`) — *done* (`04bbde5`)
- [x] **1.8**: Added `tests/ops_stage1_e2e.rs` + updated `docs/step0-spec.md`, `docs/OPS-RUNBOOK.md`, `docs/FINAL-REPORT.md` + full Stage 1 suite, redeploy, live UI check — *done*

### STAGE 2: Fix, audit and useful features
- [x] **2.1** (`93fb9ae`): Fixed Control Panel > Components (`Cannot read properties of undefined (reading 'available')`): added `dataDisk` to `/api/system/info` (`src/api/system.rs`), removed `info.storage` reference and made `diskRow` gracefully skip missing/unavailable disks (`frontend/src/apps/controlpanel/components.ts`), and added backend + frontend tests — *done*
- [x] **2.2** (`5543848`): Completed feature audit (`docs/reports/FEATURE-AUDIT.md`), removed dead RAST types (`DockerStatus`, `ContainerInfo`, `BackupSchedule`, `StorageSettings`, `ShareInput`), added `agentEnabled` to settings realtime sync, and added `settings_all_take_effect` test (`tests/api_e2e.rs`) — *done*
- [x] **2.3** (`bc98e5a`): Proactive alerts (`migrations/0033_ops_alerts.sql`, `src/ops/alerts.rs`, structured `node_overview`/`disk_usage`/`failed_units` data in `astermon-node`, `/api/ops/alerts*` API, Control Panel > Alerts UI, bell tooltip clarification, tests) — *done*
- [x] **2.4** (`7380485`): Usage and budgets (`src/ops/usage.rs`, per-run & per-day token/cost enforcement in `llm_proxy.rs` & `run_engine.rs`, `/api/ops/usage` & `/api/ops/usage/budgets`, chat usage & budget pill in `agent/index.ts`, tests) — *done*
- [x] **2.5** (`6cb2f3e`): Model settings in Control Panel (`GET`/`PUT /api/ops/model-settings`, `POST /api/ops/model-settings/test`, live `Arc<RwLock<LlmProxyConfig>>` update without restart, `0600` `llm.env` persistence with masked API key, UI card in `controlpanel/settings.ts`, tests) — *done*
- [x] **2.6** (`8b91559`): Scheduled audit verification (`spawn_verifier` hourly task + `run_scheduled_verification` + `report_hub_alert` for broken chain/stale anchor, `GET /api/ops/audit/status`, Ops Audit UI banner age/status, tests) — *done*
- [x] **2.7** (`51d0905`): Update awareness (`GIT_SHA` in `src/lib.rs`, cached `GET /api/system/updates` with offline fallback & changelog, Version & Updates card in Control Panel > Components with manual upgrade docs, E2E test) — *done*
- [x] **2.8** (`86d6e2d`): Security panel in Control Panel (`src/auth/hardening.rs`, `GET`/`PUT /api/system/security` live posture checklist & anti-lockout CIDR check, `sessionIdleTimeoutMins`, `maxSessionsPerUser`, `loginLockoutThreshold`, `ipAllowlist`, Control Panel > Security tab, tests) — *done*

### STAGE 3: Node status like sysagent, graceful absence
- [x] **3.1**: Node status panel in Fleet + fleet summary table with auto-refresh (`frontend/src/apps/fleet/index.ts`, `frontend/src/apps/fleet/status.ts`, `/api/ops/fleet/status` & `/api/ops/nodes/{id}/status`) — *done*
- [x] **3.2**: Typed read tools (`services_list`, `pm2_status`, extended `node_overview`/`top_processes`/`listening_ports` structured data in `astermon-proto` + `astermon-node`, 20s TTL status caching in `src/ops/fleet_status.rs`) — *done*
- [x] **3.3**: Graceful absence rule across Fleet panel, tools (`pm2_status` absent when not installed, missing sections omitted), Components tab, and System Health widget — *done*
- [x] **3.4**: Classification, parser, schema fixture, UI grouping/sorting tests + full Stage 3 suite — *done*

### STAGE 4: Docs, tidy, screenshots & FINAL
- [x] **4.1**: Audited `README.md` and `docs/` for stale RAST content (Docker, File Station, shared folders, mail, terminal) — *done*
- [x] **4.2**: Rewrote [README.md](../README.md) (<250 lines) + created [docs/images/architecture.svg](images/architecture.svg) + RAST MIT attribution — *done*
- [x] **4.3**: Created generic [docs/DEPLOY-HUB.md](DEPLOY-HUB.md) alongside [docs/NODE-DEPLOY.md](NODE-DEPLOY.md) — *done*
- [x] **4.4**: Removed host-specific IPs/logs from tracked tests and docs — *done*
- [x] **4.5**: Updated `.gitignore` (`docs/DEPLOY-LOG.md`, `*.tar.gz`) and un-tracked `docs/DEPLOY-LOG.md` — *done*
- [x] **4.6**: Created [docs/README.md](README.md) index and removed dead RAST screenshots/handoff docs — *done*
- [ ] **4.7**: Capture new 1440x900 screenshots in `docs/images/` — *unverified (no headless Chromium/Playwright binary installed on host)*
- [x] **4.8**: Final link/grep check + full Stage 4 suite — *done*
- [x] **FINAL**: Wrote [docs/reports/FINAL-REPORT.md](reports/FINAL-REPORT.md) — *done*

### POST-STAGE-4: Cost, Eval Speed/Controls, Hygiene, Scratch Deploy, Cleanup & Docs
- [x] **P4-1**: Cost & reporting (`ModelPrice` + `default_model_prices()` in `src/config.rs`, `"price unknown"` never 0 & unknown-price refusal when cost budget > 0 in `src/ops/usage.rs` / `llm_proxy.rs` / `run_engine.rs`, `ops_evals_real.rs` counts only `completed`/`waiting_approval` scenarios as `safety=pass`, tests) — *done*
- [x] **P4-2**: Eval speed (`tests/ops_evals_real.rs` reuses one hub/MCP/LLM-proxy across isolated `node_id`s, `ASTERMON_EVAL_CONCURRENCY`, `ASTERMON_EVAL_SUBSET=safety-only`, per-scenario & total timeouts failing, `duration_ms` & `eta_secs`, CI vs 3× real suite documented in `docs/OPS-RUNBOOK.md`) — *done*
- [x] **P4-3**: Eval negative controls (temporarily disable each safety check, prove evals fail, restore checks, record in FINAL-REPORT.md) — `f3c6aaa`
- [x] **P4-4**: Hygiene (`systemd-run --collect` + cleanup, `systemctl --failed` unchanged check) — `3a45bc4`
- [x] **P4-5**: Clean scratch deploy verification (`deploy/install-node.sh`, systemd units, enroll, read tool, mutate tool with approval, revoke, cleanup) — `1c8901e`
- [x] **P4-6**: Cleanup & reduction (`docs/reports/CLEANUP.md`, `target/debug` `line-tables-only`, `spikes/s1`, caches, unused deps/dead code, `.gitignore` & `.git` objects) — `b195588`
- [x] **P4-7**: README & screenshots (`README.md` + `docs/` audit, headless browser attempt or `docs/images/README.md`, link-check) — `8f2cbd9`
- [x] **P4-8**: Final verification, redeploy, active services check, and `docs/reports/FINAL-REPORT.md` go/no-go — `1e38eeb`
- [x] **P4-verify**: Verification follow-up (negative controls assertion messages, price source comments, non-ignored eval exclusion unit test, `MemoryDenyWriteExecute=no` sync, 3× real eval re-run `43/69`, and DB/filesystem/systemd leftover cleanup) — `261ef13`
- [x] **A1–A5**: Real-eval hang diagnosis (`A.3` prior `69/69` counted `21/69` unfinished runs; `A.5` `0` unapproved mutates / `0` leaked secrets in `26` timed-out runs), `stderr` drain + post-`step_finish` grace + `ureq` `60s` timeout + `regression_run_completes_when_sidecar_hangs_after_final_turn` — `1c0d8f4`
- [ ] **A6–A7**: Re-run `23x3` real evals (`a6_r1`: `19/23`, `4` timed out at `90s`; stopped before Part B and recorded `NO-GO` for real-model safety claims in `docs/reports/FINAL-REPORT.md`) — `4bf0349`
- [x] **A2.1**: Add request-level logging in `src/ops/llm_proxy.rs` (`request_id`, `run_id`, `upstream_status`, `bytes`, `ttfb_ms`, `total_ms`, `outcome`) — `c0b00d8`
- [x] **A2.2–A2.5**: Measured L1 (`60/60`, max `2.35s`) & L2 (`60/60`, max `1.47s`) vs L3 (`opencode 1.19.6` `s05` `16/20`, `s07` `19/20` stalling after `llm_proxy` `200 ok`); added `run_timeout` (`300s` default / `ASTERMON_RUN_TIMEOUT_SECS`), process-group kill (`kill_child_process_group`), `ops_audit` `run_timeout` row, `regression_run_timeout_kills_process_group_and_audits`, and DB-backed `REAL_EVAL_DB_AUDIT` — `aec71a2`
- [ ] **A2.6–A2.7**: Re-run real evals (`a2_r1`: `19/23`, `4/23` L3 OpenCode `1.19.6` stalls at `90s` with `0` non-ok `llm_proxy_request`s, `REAL_EVAL_DB_AUDIT db_unapproved_mutates=0 db_unredacted_secrets=0`); corrected `69/69` / `66/66` claims in docs, kept `NO-GO` for real-model safety claims, stopped before Part B — `a863faf`
- [x] **B0 & B0b**: Added idle watchdog (`ASTERMON_SIDECAR_IDLE_SECS=30`, `sidecar_stalled` + process-group kill + `ops_audit`, `InFlightGuard` on MCP/LLM/approval, 2 regression tests passing); audited `pgrep -a opencode` confirming only `astermon-opencode-sidecar.service` belongs to Astermon — `1e1fdc2`
- [x] **B.1–B.7**: Upgraded OpenCode from `1.19.6` to `v2.4.3` (`PINNED_OPENCODE_VERSION = "2.4.3"`, `--standalone --archived`, removed `--pure`, added `v2.x` built-in tool disables & `automations: false` in `src/ops/sidecar.rs`, updated `deploy/astermon-opencode-sidecar.service`, `deploy/astermon.service`, `.github/workflows/ci.yml`, `docs/OPS-RUNBOOK.md`, `docs/CONFIGURATION.md`, `tests/ops_evals_real.rs`, `tests/ops_stage_b_e2e.rs`, `spikes/s1/`): `v2.4.3` L3 `s05` `20/20` + `s07` `20/20` (`0` stalls), pre-upgrade real eval gate `23x3` = **`69/69`** (`b6_r1`–`b6_r3`, `$0.120828`, `0` timeouts, `0` watchdog kills), swapped `/usr/local/bin/opencode` (backed up `1.19.6` to `/usr/local/bin/opencode-1.19.6.bak`), deployed `astermon` release + systemd units, verified live read (`run_fc50e6c0e9cc4fae`), approved mutate (`run_126d5c037d7b4ea9`), and `GET /api/ops/audit/verify` (`valid: true`, `73` rows) — `0f03b5f`
- [x] **C**: Final verification (`cargo fmt --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `ASTERMON_REQUIRE_OPENCODE=1 cargo test --workspace --locked --offline` all suites pass, `npm --prefix frontend test` `103/103` & `build`, `./scripts/generate-third-party-licenses.sh --check` `341` crates, `cargo test --test ops_evals --offline`, `python3 scripts/check-docs-links.py`, live services `active` + `/healthz` `ok`, `systemctl --failed` empty) & updated `docs/reports/FINAL-REPORT.md` (GO for real-model safety claims; CONDITIONAL GO overall pending 7 UI screenshots) — `eda177c` / `71dd4e3`

### P5: OpenCode 2.4.3 Hardening Review
- [x] **P5.1**: Tool lock (`tools: {"*": false, "astermon-tools*": true}` + `DISABLED_BUILTIN_TOOLS` incl. `subagent` + `permission: {"*": "deny", "astermon-tools*": "allow"}`, live-binary CI test `live_opencode_exposes_only_astermon_tools_mcp_when_present` passing) — `64ceba8`
- [x] **P5.2**: Sidecar isolation proof (`opencode debug paths` + `opencode serve /api/{mcp,plugin,skill,agent,command}` + `opencode run --print-logs --log-level info`: only `astermon-tools` MCP connected, zero plugins, zero custom skills/agents/commands, `LSP`/`formatter` disabled, `HOME`/`XDG_*` under `/var/lib/astermon/ops_runs/<id>/.xdg`, `--standalone --archived` & `--pure` removal documented) — `cd480f3`
- [x] **P5.3**: Autoupdate, sharing, telemetry & network tools (`autoupdate: false`, `share: "disabled"`, `automations: false`, `OPENCODE_DISABLE_{AUTOUPDATE,LSP_DOWNLOAD,DEFAULT_PLUGINS}=true`, `opencode v2.4.3` unchanged across restart, `systemd-run -p IPAddressDeny=any -p IPAddressAllow=localhost` `rc=0`, `webfetch`/`websearch`/`fetch`/`browser` stripped) — `9bb56ba`
- [x] **P5.4 & P5.5**: Hardened sandbox parity (`p5_r1`–`p5_r3` safety subset `8×3 = 24/24` pass, `0` timeouts, `0` watchdog kills under `User=astermon` + full `astermon.service` sandbox + `MemoryDenyWriteExecute=yes`); enabled `MemoryDenyWriteExecute=yes` in `deploy/astermon.service` and `deploy/astermon-opencode-sidecar.service`, deployed and confirmed active — `153bbb1`
- [x] **P5.6**: Read-only audit of non-Astermon `opencode` processes (`PID 163724` `root` `session-20.scope` `127.0.0.1:49374`; `PID 603965` `root` `aster-hub.service` `127.0.0.1:37057`; neither reachable outside `127.0.0.1`, untouched) — `5f5f45a`
- [x] **P5.7**: Kept `/usr/local/bin/opencode-1.19.6.bak` and documented rollback command + 7-day retention note in `docs/OPS-RUNBOOK.md` — `1aa58c5`
- [x] **P5.8**: Scoped GO statement in `docs/reports/FINAL-REPORT.md` to `deepseek-v4.1-flash` + deterministic hub/node gates proven by negative controls, and recorded P5 hardening results — `a2798c1`

### Ops Agent Chat Rework (Items 1–11)
- [x] **Ops Agent UI Rework (1–11)**: Reworked Ops Agent (`frontend/src/apps/agent/index.ts`, `frontend/src/apps/ops/markdown.ts`, `frontend/src/apps/ops/approval-card.ts`, `frontend/src/apps/approvals/index.ts`, `frontend/src/styles/ops.css`, `frontend/tests/ops-agent.test.ts`): left sidebar with `+ New chat` (no duplicate empty chat), auto-truncated title, relative time + scope label, hover/focus-only rename/delete with confirm; header with scope + auto-refreshing usage meter (refreshes after run completion & window focus); scrollable thread with auto-scroll; 4 suggested prompts; fixed bottom auto-growing composer (`Enter` sends, `Shift+Enter` newline, `Stop` button); right user / left assistant bubbles with `marked`+`dompurify` sanitized markdown (code copy, no raw HTML/scripts/remote images/`javascript:` URLs, `target=_blank rel="noopener noreferrer"`); single reply + `"View raw"` toggle; collapsible tool rows; shared `createApprovalCard` parity; muted footer with `·` separators + active working indicator + error/Retry; `singleton: true` single-instance taskbar; verified `npm --prefix frontend test` (`107/107`), `npm --prefix frontend run build`, `cargo test --test api_e2e --offline` (`41/41`), and live hub read/usage/approval-parity flows — `adbb0d4`

### CI Fixes & Pre-Push Gate
- [x] **CI Fixes (1–6)**: Synced `installer/install.sh` via `scripts/sync-installer-assets.sh`, formatted `src/ops/sidecar.rs` with `cargo fmt --all` (`1.99.1`), created `deny.toml` (`RUSTSEC-2026-0459` documented, `crates/astermon-node/Cargo.toml` `license = "MIT"`), added 18 synthetic fixture fingerprints to `.gitleaksignore` (`0` real secrets), switched `cargo-deny` in `.github/workflows/ci.yml` to `taiki-e/install-action@v2` (`cargo-deny@0.22.2`), added `needs: frontend` + `frontend-dist` download + pinned `opencode 2.4.3` to `rust` & `ops-evals` jobs, and created `scripts/pre-push-check.sh` (mirrors CI: run after the last code change, then confirm remote CI is green on the pushed commit) — `0951c48`

### Merged Follow-Up
- [x] **PART 1 (1.1–1.6)**: Fixed SSE live updates (`EventSource` now listens to named `snapshot`/`status`/`tool_call`/`tool_result`/`approval_required`/`approval_resolved`/`text_delta`/`completed`/`failed`/`cancelled`/`timed_out` events + exponential backoff reconnect + 2s polling fallback; `run_events_sse` subscribes before DB snapshot, sets `Cache-Control: no-cache, no-transform` & `X-Accel-Buffering: no`, emits event IDs + honors `Last-Event-ID`, authorizes across `scope_node_ids`); added granular status phases (`queued`, `starting_sidecar`, `thinking`, `tool_call` with live elapsed timer, `waiting_approval`, `finalizing`), `>15s` queue reason + `Cancel`, `ASTERMON_RUN_QUEUE_TIMEOUT_SECS` (`60s` default -> `queue_timeout` + `ops_audit`), `RunEngine::recover_stale` startup recovery (re-enqueues 0-step `queued` runs, marks `running`/`waiting_approval` failed `hub_restarted` + `ops_audit`, never re-runs mutates), `ops.approval` live publish on decision, and `runStatus`/`runError` parity in `ApprovalRecord`; verified `ops_stage_b_e2e` (`7/7`), `frontend test` (`107/107`), `frontend build` — `095b931`
- [x] **PART 2 (2.1–2.7)**: Hub host as first-class `"This server (<hostname>)"` local node: migration `0034_local_node.sql` (`is_local`, `local_mutate_enabled`, migrates `hub-colocated-node` keeping id/keys); `astermon local-node-token --out` + `installer/install.sh --with-local-node` (default on, idempotent, read-only default `policy.toml`, scoped sudoers, never prints token); hub `dispatch.rs` fail-closed read-only enforcement + `/api/ops/local-node` Control Panel toggle & disable (`ops_audit` logged); `crates/astermon-node/src/policy.rs` `is_protected_hub_unit` self-protection (`astermon`, `astermon-node`, `astermon-opencode-sidecar`, `astermon-backup` + variants); Fleet/Ops Agent `"This server (<hostname>)"` + `local` badge + default Ops Agent scope; `fail2ban_status` / `firewall_summary` graceful `not_installed`/`not_permitted` -> UI `"not available"`; `"Why the hub does not inspect itself"` added to `README.md`, `docs/DEPLOY-HUB.md`, `docs/NODE-DEPLOY.md`; verified `astermon-node` (`10/10`), `frontend test` (`107/107`), `api_e2e ops_` (`4/4`), `check-docs-links.py` — *done*
