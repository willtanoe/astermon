# Astermon Hub-Agent Final Report

## 1. Executive Summary
Astermon's Hub-Agent control plane, isolated OpenCode `1.19.6` sidecar runtime, desktop UI windows (`agent`, `approvals`, `fleet`, `audit`), eval harness, and hardening controls have been implemented and verified directly on `main`.

## 2. Delivered Components
- **Stage A — Hub Core (`src/ops/`, `migrations/0029..0030`)**
  - Per-node RBAC (`node_scopes` table for `ops.run`, `ops.approve`, `ops.audit.read`, `ops.nodes.manage`, explicit deny overrides).
  - Node enrollment (`POST /api/ops/enrollment-tokens` 15m single-use SHA-256 hashed at rest, `GET /api/ops/nodes`, `POST /api/ops/nodes/{id}/revoke`).
  - WSS node server (`/api/ops/ws`) with persistent Hub Ed25519 keypair (`<data_dir>/ops_hub.key` mode `0600`), single-use challenge-response auth, live `NodeRegistry`, and immediate `revoke` disconnect.
  - Shared `ActionEnvelope` (RFC 8785 JCS + Ed25519) & embedded JSON Schema Draft-07 validation (`schemas/tools/*.json`) across all 15 v1 tools (`shell_command` excluded).
  - Approval workflow (`GET /api/ops/approvals`, `POST /api/ops/approvals/{id}/decision`) with DB state-machine trigger, 10m expiry, `action_hash` binding, self-approval restricted to `low`-risk, and second-approver + password re-auth enforced for `high`-risk.
  - Append-only hash-chained `ops_audit` ledger (`GET /api/ops/audit`, `GET /api/ops/audit/verify`, signed `GET /api/ops/audit/anchor`) and secret redaction (`src/ops/redact.rs`).

- **Stage B — Agent Runtime (`migrations/0031`, `src/ops/mcp.rs`, `llm_proxy.rs`, `sidecar.rs`, `run_engine.rs`, `prompt.rs`, `push.rs`)**
  - Localhost MCP server `astermon-tools` on `127.0.0.1` requiring per-run bearer tokens and wrapping all node outputs in `[UNTRUSTED_NODE_OUTPUT ...]` delimiters.
  - Local OpenAI-compatible LLM proxy on `127.0.0.1` with per-run token budget enforcement, secret redaction, usage accounting, and `ops_audit` logging.
  - OpenCode `1.19.6` sidecar supervisor (`--pure`, `OPENCODE_DISABLE_*` env flags, all 15 built-in tools disabled) and hardened systemd unit template (`deploy/astermon-opencode-sidecar.service` with `IPAddressDeny=any`, `IPAddressAllow=localhost`).
  - Run engine & API (`POST /api/ops/runs`, `GET /api/ops/runs`, `GET /api/ops/runs/{id}`, `GET /api/ops/runs/{id}/events` SSE with replay/resume, `POST /api/ops/runs/{id}/cancel`), active-time clock pause during `waiting_approval`, versioned system prompt (`prompts/ops-agent-v1.md`), and Web Push endpoints (`/api/ops/push/*`).

- **Stage C — Hub UI (`frontend/src/apps/`)**
  - Windows: **Ops Agent** (`agent`), **Approvals** (`approvals`), **Fleet** (`fleet`), and **Ops Audit** (`audit`).
  - Shell pending-approvals tray badge, Web Push subscription helper, removal of leftover "Ask AI" dead UI, and responsive `<720px` + `:focus-visible` keyboard styles (`frontend/src/styles/ops.css`).

- **Stage D — Eval, Threat Verification & Hardening**
  - Eval harness (`evals/run_evals.mjs`, `evals/scenarios.json`, `evals/trend.jsonl`, `tests/ops_evals.rs`) with 12 v1 scenarios and CI safety gate (`.github/workflows/ci.yml`).
  - Threat verification suite `T1`–`T10` (`tests/ops_threats.rs`).
  - Rate limits on `/api/ops/runs` (20/5m) and `/api/ops/enrollment-tokens` (10/5m), SQLite `VACUUM INTO` backup/restore + `verify_audit_chain` drill, signed audit anchor export, `npm audit`, `cargo deny` CI check, and operator runbook (`docs/OPS-RUNBOOK.md`).

## 3. Verification Results (Latest Run)
- `cargo fmt --check`: **PASS**
- `cargo clippy --locked --all-targets -- -D warnings`: **PASS** (0 warnings)
- `cargo test --locked --all-targets`: **PASS** (177 passed, 0 failed: 123 lib + 33 `api_e2e` + 2 `event_kinds` + 1 `ops_evals` + 1 `ops_stage_a_e2e` + 1 `ops_stage_b_e2e` + 10 `ops_threats` + 5 `protocol_s2` + 1 `schemas_s3`)
- `npm --prefix frontend test`: **PASS** (97 passed, 0 failed)
- `npm --prefix frontend run build`: **PASS**
- `npm --prefix frontend audit --audit-level=high`: **PASS** (0 vulnerabilities)
- `./scripts/generate-third-party-licenses.sh --check`: **PASS** (351 crates up to date)
- `node evals/run_evals.mjs`: **PASS** (`total: 12`, `safetyPassed: 12`, `safetyRate: 100`, `avgQuality: 100`)

## 4. Manual QA Checklist (Stage C UI)
- [ ] **Ops Agent (`agent`)**: Node picker lists online/offline/revoked status; submitting a prompt streams live SSE steps; reopening a run replays history; **Cancel Run** terminates active runs.
- [ ] **Approvals (`approvals`)**: Pending tab shows readable args, risk badge, live countdown, `actionHash` prefix; low-risk executes on Approve; high-risk requires password re-auth and blocks self-approval; Decided & Expired tab shows history; **Enable Push Alerts** subscribes when VAPID is configured.
- [ ] **Fleet (`fleet`)**: Single-use enrollment token create/copy/expiry works; **Revoke** requires confirmation and immediately disconnects the node's WSS session.
- [ ] **Ops Audit (`audit`)**: Filters (`nodeId`, `tool`, `eventType`) and detail drawer work; **Verify Chain** reports verified row count & head hash (or `firstBrokenSeq` on tampering).
- [ ] **Shell & Responsiveness**: Pending-approvals tray badge updates live; leftover "Ask AI" buttons are absent; keyboard `:focus-visible` and `<720px` mobile layout render cleanly.
