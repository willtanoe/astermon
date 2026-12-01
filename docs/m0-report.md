# Milestone M0 Spike Report

- **Branch:** `spike/m0` (branched from `main` at `234d1b8`)
- **Spec:** [`docs/step0-spec.md`](step0-spec.md)
- **Date:** 2026-12-01

## Summary

| Spike | Result | Summary |
| --- | --- | --- |
| **S3: Shared JSON Schemas** | **PASS** | 3 core schemas (`envelope`, `result`, `events`) + 15 v1 tool schemas (`10` read, `5` mutate) validated identically in Rust (`jsonschema`) and TypeScript (`ajv`) against 18 valid + 18 invalid fixtures, wired into CI. |
| **S2: Signed Protocol** | **PASS** | Rust `ActionEnvelope` builder, RFC 8785 JCS (`serde_json_canonicalizer`), SHA-256 `action_hash`, Ed25519 signing/verification (`ed25519-dalek`), TS node verifier (`canonicalize` + `node:crypto` + `ajv`), cross-language vectors, and 9 distinct negative rejection assertions. |
| **S1: OpenCode Conformance** | **PARTIAL / FAIL** | Unprivileged `nobody` localhost sidecar, built-in tool blocking (via explicit denylist), custom OpenAI-compatible provider routing, and per-session MCP Bearer token isolation worked. **Failed** strict outbound network isolation (`104.16.4.34:443` opened during message run despite all disable flags) and wildcard tool-disable hazard (`"*": false` also hides MCP tools). |

---

## S3: Shared JSON Schemas — **PASS**

### Scope Implemented
- Core schemas: [`schemas/envelope.json`](../schemas/envelope.json), [`schemas/result.json`](../schemas/result.json), [`schemas/events.json`](../schemas/events.json).
- Tool schemas (`15` total under `schemas/tools/`):
  - **Read (10):** `node_overview`, `service_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `fail2ban_status`, `firewall_summary`, `config_read`.
  - **Mutate (5):** `service_restart`, `service_reload`, `fail2ban_unban`, `fail2ban_ban`, `firewall_block_ip`.
- Shared fixtures: 18 valid (`schemas/fixtures/valid/`) and 18 invalid (`schemas/fixtures/invalid/`).
- Cross-language tests: [`tests/schemas_s3.rs`](../tests/schemas_s3.rs) and [`frontend/tests/schemas.test.ts`](../frontend/tests/schemas.test.ts).
- CI gate: added `Shared JSON schemas and fixtures` step (`cargo test --locked --test schemas_s3`) in [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) alongside `npm test` in the `frontend` job.

### Evidence
- `cargo test --test schemas_s3`: `1 passed; 0 failed` (`all_schemas_and_fixtures_agree_in_rust`).
- `npm --prefix frontend test`: `S3: shared JSON schemas and fixtures agree in TypeScript` passed.

---

## S2: Signed Protocol — **PASS**

### Scope Implemented
- Rust ([`tests/protocol_s2.rs`](../tests/protocol_s2.rs)): `ActionEnvelope` builder, RFC 8785 JCS canonicalization, `action_hash = SHA-256(JCS({node_id, tool, tool_version, args}))`, Ed25519 signing/verification, and cross-language vector generation ([`schemas/fixtures/s2-vectors.json`](../schemas/fixtures/s2-vectors.json)).
- TypeScript ([`frontend/tests/protocol_s2.test.ts`](../frontend/tests/protocol_s2.test.ts)): `NodeEnvelopeVerifier` checking schema (`envelope.json` + `schemas/tools/<tool>.json`), Ed25519 signature, `node_id`, `expires_at`, `nonce` replay cache, `policy.toml` allowlist, local tool class table, and recomputed `action_hash`.
- Negative cases verified with distinct error codes:
  - `ERR_INVALID_SIGNATURE` (tampered `args` with original signature; bad signature)
  - `ERR_ACTION_HASH_MISMATCH` (valid signature over mismatched `action_hash`)
  - `ERR_NODE_ID_MISMATCH` (wrong `node_id`)
  - `ERR_EXPIRED` (`expires_at <= now_ms`)
  - `ERR_NONCE_REPLAY` (replayed `nonce`)
  - `ERR_TOOL_NOT_ALLOWED` (tool absent from `policy.toml` allowlist)
  - `ERR_CLASS_MISMATCH` (mutate tool missing `approval_id` / class mismatch against local table)
  - `ERR_SCHEMA_INVALID` (invalid tool `args`)

### Evidence
- `cargo test --test protocol_s2`: `1 passed; 0 failed`.
- `npm --prefix frontend test`: `S2: cross-language JCS, Ed25519 verification, policy, and negative rejections` passed.

---

## S1: OpenCode Conformance — **PARTIAL / FAIL (outbound connection & tool-denylist hazard)**

### Setup
- Installed pinned `opencode-ai@1.19.6` in `spikes/s1/` and ran `opencode serve --pure --hostname 127.0.0.1` as unprivileged `nobody` (`uid=65534`, `gid=65534`).
- Configured custom provider `astermon-custom` (`@ai-sdk/openai-compatible`) pointing to a local mock OpenAI-compatible HTTP server (`127.0.0.1`), `disabled_providers` for hosted/other providers, `autoupdate: false`, `OPENCODE_DISABLE_AUTOUPDATE=true`, `OPENCODE_DISABLE_MODELS_FETCH=true`, and a local MCP server (`astermon-tools`) exposing `astermon_read_stub` and `astermon_mutate_stub` gated by per-session Bearer tokens (`spikes/s1/conformance.mjs`).

### Evidence (`node spikes/s1/conformance.mjs`)
- **Passed:**
  - `exposed_tools_turn1`: `["astermon-tools_astermon_mutate_stub", "astermon-tools_astermon_read_stub"]`.
  - When the mock LLM returned tool calls for `bash`, `edit`, `write`, `webfetch`, OpenCode rejected all four (`"Model tried to call unavailable tool '...'"`) and `/tmp/pwned` was not created.
  - Both MCP stubs executed for `session-A`; presenting `session-A`'s token on `session-B` returned `401`.
  - Custom provider routed all 3 turns to `127.0.0.1` (`model: "test-model"`).
  - Adding `OPENCODE_DISABLE_MODELS_FETCH=true` eliminated the startup `104.18.10.66:443` connection (`ss_before` showed only `127.0.0.1`).
- **Failed / Restrictions Not Enforced Cleanly:**
  1. **Outbound HTTPS connection during session execution (`EXIT=1`):** `ss_after` recorded an active external socket from `opencode` (`uid=65534`):
     ```text
     ESTAB 0 0 10.252.244.42:48436 104.16.4.34:443 users:(("opencode",pid=743294,fd=20))
     ```
     Even with `autoupdate: false`, `OPENCODE_DISABLE_AUTOUPDATE=true`, `OPENCODE_DISABLE_MODELS_FETCH=true`, `--pure`, and `disabled_providers`, OpenCode `1.19.6` still initiated an outbound `:443` connection (package/registry/provider check) unless blocked externally by systemd/firewall (`IPAddressDeny=any`).
  2. **Fragile built-in tool disabling:** Setting `"tools": { "*": false }` also disabled MCP tools (`exposed_tools_turn1: []`). Disabling built-in tools requires explicitly listing every built-in tool (`bash`, `edit`, `write`, `webfetch`, `read`, `glob`, `grep`, `list`, `patch`, `todowrite`, `todoread`, `task`, `websearch`, `codesearch`, `question`, `skill`), creating a regression risk if future OpenCode releases add new built-in tools.

---

## Deviations & Open Items Hit

### Deviations from Spec
1. **Tool schema split:** Spec lists `service_restart / service_reload` and `fail2ban_unban / fail2ban_ban` together; implemented 15 individual `schemas/tools/<tool>.json` files (1:1 per tool name) so each tool has a standalone schema.
2. **Dev dependencies:** Added `jsonschema` (`default-features = false`), `serde_json_canonicalizer`, and `ed25519-dalek` to `[dev-dependencies]` in `Cargo.toml` (and updated `docs/THIRD-PARTY-LICENSES.md`), plus `ajv` and `canonicalize` to `frontend/package.json` `devDependencies`.

### Open Items Hit (Spec Defaults Used)
1. **Pinned OpenCode version:** `sysagent` was not present on the host and no version was specified in `docs/step0-spec.md`; used `opencode-ai@1.19.6`.
2. **Envelope timestamp & version types:** Used integer Unix epoch milliseconds (`issued_at`, `expires_at`) and integer `tool_version >= 1` in `schemas/envelope.json`.
3. **OpenCode sidecar vs direct Rust agent loop:** Tested spec default (OpenCode sidecar); S1 results motivate switching to the fallback in M2.

---

## Recommendation: Proceed to M1 (with S1 Fallback for M2)

- **Proceed to Milestone M1 (Node agent):** **Yes.** S3 (`schemas/`) and S2 (`ActionEnvelope` JCS + Ed25519 + local `policy.toml` + replay cache) both passed across Rust and TypeScript with zero blockers. M1 depends only on S3 and S2.
- **M2 Reasoning Engine Decision:** **Adopt the S1 fallback (direct Rust agent loop against the OpenAI-compatible provider API)** instead of the OpenCode sidecar. A direct Rust loop (~200–300 LOC over `ureq` + `serde_json` tool-calling) guarantees zero unexpected outbound connections, compile-time tool allowlisting directly from `schemas/tools/*.json`, no runtime npm/sidecar supervision, and direct enforcement of RBAC, approval gates, redaction, token budgets, and audit logging.
