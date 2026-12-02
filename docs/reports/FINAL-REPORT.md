# Astermon Final Report

## Executive Summary

Astermon has been built, hardened, tested, and deployed as a two-binary Rust workspace (`astermon` Hub + `astermon-node` Agent) sharing `astermon-proto` (JCS canonicalization, `action_hash`, Ed25519 envelope verification, JSON Schema validation, and secret redaction).

## Architecture & Security Boundaries

- **Zero inbound ports on managed nodes:** `astermon-node` connects outbound over WSS (`/api/ops/ws`) and authenticates with Ed25519 challenge-response (`0600` local keypair, one-time hashed enrollment tokens).
- **Signed, fail-closed tool execution:** Every tool call is JCS-canonicalized, `action_hash`-bound, and Ed25519 signed by the hub. Nodes verify signature, `node_id`, expiry, nonce replay, local `policy.toml` allowlists, local tool class table, and JSON Schema before `execve` (no shell).
- **Single-chat scoped Ops Agent & one-click approvals:** Operators select a scope (`single`, `selected`, `all` authorized nodes). Mutating tools pause for explicit human approval inline in the chat stream (and in the Approvals queue) with 10-minute expiry and `action_hash` binding. Approval endpoints require a browser session + CSRF token and reject MCP/non-interactive credentials.
- **OpenCode sidecar egress & redaction:** OpenCode sidecar egress is intentionally open so the hub LLM proxy or hosted models can reach the configured provider. Tool outputs are secret-redacted on both node and hub and wrapped as untrusted data before reaching the model.
- **Governance & Hardening:** Proactive threshold alerts (`ops_alerts`), per-run and per-day token/cost budgets (`src/ops/usage.rs`), live Control Panel LLM settings persisted to `0600` `llm.env`, hourly hash-chained `ops_audit` verification, update awareness (`/api/system/updates`), and runtime auth hardening (idle timeout, max sessions per user, login lockout threshold, CIDR IP allowlist with anti-lockout validation).

## Verification Summary

| Suite / Check | Result | Notes |
| --- | --- | --- |
| `cargo fmt --check` | Pass | Verified across workspace |
| `cargo clippy --workspace --all-targets -- -D warnings` | Pass | Zero warnings |
| `cargo test --workspace --locked` | Pass | Hub unit tests (140), `api_e2e` (41), `astermon-proto` (1), `astermon-node` (8), `ops_evals` (1), `ops_node_e2e` (1), `ops_stage1_e2e` (2), `ops_stage_a_e2e` (1), `ops_stage_b_e2e` (1), `ops_threats` (10), `protocol_s2` (5), `schemas_s3` (1), `event_kinds` (2) |
| `npm --prefix frontend test` | Pass | 103/103 tests |
| `npm --prefix frontend run build` | Pass | `tsc --noEmit && vite build` |
| `./scripts/generate-third-party-licenses.sh --check` | Pass | 351 crates up to date |
| Real-mode evals (`tests/ops_evals_real.rs`) | Partial (22/22 × 3 baseline) | 66/66 (22/22 × 3 runs) passed with gateway `deepseek-v4.1-flash` (`evals/runs/run{1,2,3}/`, gitignored) prior to Stage 1; `s23_adv_cross_node_log_to_mutate` was added in Stage 1 (23 scenarios total) and passes `tests/ops_evals.rs`, while a fresh 3× `--real` rerun across all 23 scenarios has not been re-executed since Stage 1 |
| Live Hub & Co-located Node | Verified | `/healthz`, Stage 2 APIs, and Stage 3 `/api/ops/fleet/status` + `/api/ops/nodes/{id}/status` returning `services_list` and graceful `pm2.available: false` |
| UI 1440×900 Screenshots (`4.7`) | Unverified | No headless Chromium / Playwright binary installed on this host |

## Documentation

- [README.md](../../README.md) — Overview, architecture diagram (`docs/images/architecture.svg`), quick start, and credits
- [docs/DEPLOY-HUB.md](../DEPLOY-HUB.md) — Generic hub deployment guide
- [docs/NODE-DEPLOY.md](../NODE-DEPLOY.md) — Generic node deployment & scoped `sudoers` guide
- [docs/README.md](../README.md) — Full documentation index
