# Milestone M0 Spike Report

- **Branch:** `spike/m0` (branched from `main` at `234d1b8`)
- **Spec:** [`docs/step0-spec.md`](step0-spec.md)
- **Date:** 2026-12-01

## Summary

| Spike | Result | Summary |
| --- | --- | --- |
| **S3: Shared JSON Schemas** | **PASS** | 3 core schemas (`envelope`, `result`, `events`) + 15 v1 tool schemas (`10` read, `5` mutate) validated identically in Rust (`jsonschema`) and TypeScript (`ajv`) against 18 valid + 18 invalid fixtures, wired into CI. |
| **S2: Signed Protocol** | **PASS** | Rust `ActionEnvelope` builder, RFC 8785 JCS (`serde_json_canonicalizer`), SHA-256 `action_hash`, Ed25519 signing/verification (`ed25519-dalek`, 5 unit tests), TS node verifier (`canonicalize` + `node:crypto` + `ajv`), cross-language vectors, and 9 negative cases across 8 distinct error codes. |
| **S1: OpenCode Conformance** | **PASS (with OS egress deny + tool visibility gate)** | Root cause of `104.16.x.34:443` identified as `registry.npmjs.org` on first message (`@ai-sdk/openai-compatible` lookup). Under `systemd` `IPAddressDeny=any` + `IPAddressAllow=localhost`, OpenCode `1.19.6` starts, completes sessions, calls both MCP stub tools, blocks `bash`/`edit`/`write`/`webfetch`, enforces exact tool visibility, and rejects cross-session, expired, and post-run MCP tokens. |

---

## S3: Shared JSON Schemas — **PASS**

### Scope Implemented
- Core schemas: [`schemas/envelope.json`](../schemas/envelope.json), [`schemas/result.json`](../schemas/result.json), [`schemas/events.json`](../schemas/events.json).
- Tool schemas (`15` total under `schemas/tools/`):
  - **Read (10):** `node_overview`, `service_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `fail2ban_status`, `firewall_summary`, `config_read`.
  - **Mutate (5):** `service_restart`, `service_reload`, `fail2ban_unban`, `fail2ban_ban`, `firewall_block_ip`.
- Shared fixtures: 18 valid (`schemas/fixtures/valid/`) and 18 invalid (`schemas/fixtures/invalid/`).
- Cross-language tests: [`tests/schemas_s3.rs`](../tests/schemas_s3.rs) and [`frontend/tests/schemas.test.ts`](../frontend/tests/schemas.test.ts).
- CI gate: `Shared JSON schemas and fixtures` step (`cargo test --locked --test schemas_s3`) in [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) alongside `npm test` in the `frontend` job.

### Evidence
- `cargo test --test schemas_s3`: `1 passed; 0 failed` (`all_schemas_and_fixtures_agree_in_rust`).
- `npm --prefix frontend test`: `S3: shared JSON schemas and fixtures agree in TypeScript` passed.

---

## S2: Signed Protocol — **PASS**

### Scope Implemented
- Rust ([`tests/protocol_s2.rs`](../tests/protocol_s2.rs), 5 tests — one per vector):
  - `s2_read_envelope_signs_and_verifies`
  - `s2_mutate_envelope_signs_and_verifies`
  - `s2_bad_hash_signed_envelope_is_rejected`
  - `s2_jcs_canonicalization_matches_shared_vector`
  - `s2_shared_vectors_file_matches_rust_output`
- TypeScript ([`frontend/tests/protocol_s2.test.ts`](../frontend/tests/protocol_s2.test.ts)): `NodeEnvelopeVerifier` checking schema (`envelope.json` + `schemas/tools/<tool>.json`), Ed25519 signature, `node_id`, `expires_at`, `nonce` replay cache, `policy.toml` allowlist, local tool class table, and recomputed `action_hash` against [`schemas/fixtures/s2-vectors.json`](../schemas/fixtures/s2-vectors.json).

### Negative Test Case Mapping (9 cases -> 8 error codes)

> **Discrepancy reconciled:** There are **9** negative test cases and **8** distinct error codes because two cases (`1` and `2`) both fail Ed25519 signature verification (`ERR_INVALID_SIGNATURE`, which runs before `action_hash` recomputation), while case `3` tests a valid signature over a mismatched `action_hash` (`ERR_ACTION_HASH_MISMATCH`).

| # | Negative Test Case | Error Code |
| --- | --- | --- |
| 1 | Tampered `args` with original signature | `ERR_INVALID_SIGNATURE` |
| 2 | Bad / forged Ed25519 signature | `ERR_INVALID_SIGNATURE` |
| 3 | Compromised hub: valid signature over mismatched `action_hash` | `ERR_ACTION_HASH_MISMATCH` |
| 4 | Replayed `nonce` (duplicate within expiry window) | `ERR_NONCE_REPLAY` |
| 5 | Expired envelope (`expires_at <= now_ms`) | `ERR_EXPIRED` |
| 6 | Wrong `node_id` | `ERR_NODE_ID_MISMATCH` |
| 7 | Tool absent from `policy.toml` allowlist | `ERR_TOOL_NOT_ALLOWED` |
| 8 | Class mismatch / mutate tool missing `approval_id` against local table | `ERR_CLASS_MISMATCH` |
| 9 | Invalid tool `args` against `schemas/tools/<tool>.json` | `ERR_SCHEMA_INVALID` |

### Evidence
- `cargo test --test protocol_s2`: `5 passed; 0 failed`.
- `npm --prefix frontend test`: `S2: cross-language JCS, Ed25519 verification, policy, and negative rejections` passed.

---

## S1: OpenCode Conformance — **PASS (with OS-level egress deny + tool visibility gate)**

### 1. Root Cause of Outbound Connection (`strace`, `ss`, `tcpdump`/`tshark`)
Using [`spikes/s1/trace-outbound.mjs`](../spikes/s1/trace-outbound.mjs) (`strace -u nobody -f -e trace=connect`, `tcpdump -i any -U -w trace.pcap 'port 53 or port 443'`, `tshark` DNS + TLS SNI extraction, and `ss -tnp`):

| Mode | Settings Toggled | Startup Sockets (`ssStartup`) | Message Sockets (`ssMessage`) | DNS & TLS SNI (`tshark`) |
| --- | --- | --- | --- | --- |
| `allow-models-fetch` | `OPENCODE_DISABLE_MODELS_FETCH` unset | `104.18.11.66:443` | `104.18.11.66:443`, `104.16.9.34:443` | `models.opencode.ai` (`t=1.50s` startup), `registry.npmjs.org` (`t=1.75s` message) |
| `baseline` | `OPENCODE_DISABLE_MODELS_FETCH=true`, `OPENCODE_DISABLE_AUTOUPDATE=true`, `autoupdate: false`, `--pure` | *(none)* | `104.16.7.34:443` | `registry.npmjs.org` (`t=1.73s` DNS, `t=1.79s` TLS SNI during first `POST /session/:id/message`) |
| `isolated-extra` | `baseline` + `share: "disabled"`, `OPENCODE_DISABLE_LSP_DOWNLOAD=true`, `OPENCODE_DISABLE_DEFAULT_PLUGINS=true` | *(none)* | `104.16.4.34:443` | `registry.npmjs.org` (`t=1.49s` DNS, `t=1.55s` TLS SNI during first `POST /session/:id/message`) |

**`strace` excerpt (`baseline`):**
```text
745096 connect(17, {sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr("10.252.252.253")}, 16) = 0
745089 connect(17, {sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr("104.16.7.34")}, 16) = -1 EINPROGRESS (Operation now in progress)
```
- **Finding:** `OPENCODE_DISABLE_MODELS_FETCH=true` completely eliminates `models.opencode.ai` at startup. The remaining `104.16.x.34:443` connection is `opencode` resolving `registry.npmjs.org` on the first LLM turn for `provider.astermon-custom.npm: "@ai-sdk/openai-compatible"`.

### 2. OS-Level Egress Enforcement (`systemd-run`)
Executed [`spikes/s1/conformance.mjs`](../spikes/s1/conformance.mjs) with `EGRESS_SANDBOX=systemd`, launching `opencode serve` via `systemd-run` with `User=nobody`, `Group=nobody`, `IPAddressDeny=any`, `IPAddressAllow=localhost`:
- **Startup & health:** Started cleanly (`[s1] ready`, `mcpStatus: { "astermon-tools": { status: "connected" } }`) with zero startup delay.
- **Session execution:** Completed 3-turn session (`msg_status: 200`), called both `astermon_read_stub` and `astermon_mutate_stub`, rejected `bash`, `edit`, `write`, `webfetch`, and left `/tmp/pwned` absent.
- **Denied connections:** `ss_before` and `ss_after` both showed zero external sockets. Blocking `registry.npmjs.org` and DNS via `IPAddressDeny=any` was **non-fatal / silently ignored**: OpenCode fell back to its bundled `@ai-sdk/openai-compatible` without failing or stalling the session. *(Note: on SELinux `Enforcing` hosts, temporary binaries in `/tmp` require `chcon -t bin_t`; `/usr/local/bin/opencode` in production already carries `bin_t`.)*

### 3. Tool Visibility & Version Pinning
- Pinned `opencode-ai@1.19.6` in `spikes/s1/package.json` and asserted `opencode --version === "1.19.6"` in `spikes/s1/conformance.mjs`.
- **Why `"*": false` cannot be used:** In OpenCode `1.19.6`, `"tools": { "*": false }` disables MCP tools alongside built-in tools (`exposed_tools_turn1: []`). Disabling built-ins requires an explicit denylist (`bash`, `edit`, `write`, `webfetch`, `read`, `glob`, `grep`, `list`, `patch`, `todowrite`, `todoread`, `task`, `websearch`, `codesearch`, `question`, `skill`) paired with `"permission": { <all built-ins>: "deny" }` and `"astermon-tools_*": true`.
- Added an exact set assertion in `spikes/s1/conformance.mjs`: `exposedTools` sorted must equal `["astermon-tools_astermon_mutate_stub", "astermon-tools_astermon_read_stub"]`. Any new built-in tool added in a future OpenCode release will fail this test.

### 4. Session Token Lifecycle
Verified in `spikes/s1/conformance.mjs` (all returning HTTP `401`):
- Token from `session-A` rejected on `session-B` (`session_a_token_on_session_b_status: 401`).
- Expired token rejected (`session_c_expired_token_status: 401`).
- `session-A` token rejected after the run ends (`session_a_after_end_status: 401`).

### 5. S1 Verdict
**(a) OpenCode `1.19.6` sidecar is viable** with mandatory guardrails:
1. Run as an unprivileged `systemd` unit with `IPAddressDeny=any` and `IPAddressAllow=localhost <configured-llm-endpoint>` so `registry.npmjs.org` and any other external host are blocked at the cgroup socket layer.
2. Pin `opencode-ai` to `1.19.6`, set `OPENCODE_DISABLE_MODELS_FETCH=true`, `OPENCODE_DISABLE_AUTOUPDATE=true`, `--pure`, and the explicit built-in tool denylist.
3. Gate every OpenCode version bump in CI with `spikes/s1/conformance.mjs` (exact MCP-only tool visibility + egress check).

---

## Deviations, Open Items & Dependencies

### Deviations & Open Items Hit
1. **Tool schema split:** `service_restart`/`service_reload` and `fail2ban_unban`/`fail2ban_ban` are separate `schemas/tools/<tool>.json` files (15 total).
2. **Pinned OpenCode version:** `sysagent` was not present on the host; pinned `opencode-ai@1.19.6`.
3. **Envelope types:** Integer Unix epoch ms (`issued_at`, `expires_at`) and integer `tool_version >= 1`.

### Dependencies Added
- Rust `[dev-dependencies]` (`Cargo.toml`): `jsonschema` (`default-features = false`), `serde_json_canonicalizer`, `ed25519-dalek`.
- Frontend `devDependencies` (`frontend/package.json`): `ajv`, `canonicalize`.
- Spike S1 (`spikes/s1/package.json`): `opencode-ai@1.19.6` (exact).
- OS diagnostic packages installed on test host for S1 capture: `strace`, `tcpdump`, `wireshark-cli` (`tshark`).

## Recommendation
**Proceed to Milestone M1 (Node agent)** using the S3 schemas, S2 signed protocol, and the locked-down OpenCode `1.19.6` sidecar architecture verified in S1.
