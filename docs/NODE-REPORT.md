# Astermon Node Agent (`astermon-node`) Report

## Architecture & Workspace Layout
- `crates/astermon-proto`: Shared protocol crate used by both `astermon` (hub) and `astermon-node` (node agent), containing `ActionEnvelope`, RFC 8785 JCS canonicalization, `compute_action_hash`, Ed25519 signing/verification, embedded `schemas/tools/*.json` Draft-07 validation (`validate_tool_args`, `validate_config_path`), secret redaction (`redact_str`, `redact_value`), and WSS wire frames (`NodeInbound`, `HubOutbound`, `ActionResultPayload`, `auth_challenge_message`).
- `crates/astermon-node`: Standalone Rust node daemon (`astermon-node`) with **zero** dependencies on `astermon` (hub), `axum`, `sqlx`, `tower-http`, or `reqwest` (verified automatically via `cargo metadata` in `crates/astermon-node/tests/node_tests.rs`).

## Security Controls Implemented
- **Outbound-only WSS:** No inbound listening port and no static shared token. Enrolls once via short-lived token (`ASTERMON_ENROLL_TOKEN` / `--token-file`), stores a local Ed25519 keypair (`node.key`, `0600`) and pinned hub pubkey (`identity.json`, `0600`), and authenticates every session via `hello` -> `challenge` -> `proof`.
- **Envelope & Policy Verification:** Before running any tool, `verify_envelope_for_node` verifies hub Ed25519 signature, `node_id`, `tool_version`, `expires_at`, in-memory `NonceCache` replay check, `action_hash`, local `tool_spec` class table (ignoring any class claimed on the wire), `approval_id` presence for `Mutate` tools, fail-closed `policy.toml` allowlist (missing/invalid `policy.toml` denies all tools), and `validate_tool_args`.
- **Typed `execve` Argv-Only Execution:** All 15 v1 tools execute via `tokio::process::Command` argv arrays (never a shell string):
  - Read: `node_overview`, `service_status`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `fail2ban_status`, `firewall_summary`, `config_read` (resolves symlinks with `canonicalize`, enforces `validate_config_path` and `policy.toml` `allowed_config_paths`).
  - Mutate: `service_restart`, `service_reload` (restricted to `policy.toml` `allowed_units`), `fail2ban_ban`, `fail2ban_unban`, `firewall_block_ip` (refuses hub host IP, active SSH client IP, and `policy.toml` `protected_ips`).
- **Sanitized Output & Revocation:** Results are truncated to `max_output_bytes`, redacted via `redact_str`/`redact_value`, and prefixed with `[UNTRUSTED_NODE_OUTPUT]`. Receiving `HubOutbound::Revoke` deletes `identity.json` and `node.key` and exits without reconnecting.

## Packaging & Verification
- Release tarball built via `./scripts/build-node.sh`: `dist/astermon-node-0.10.0-linux-x86_64.tar.gz` (binary, `deploy/astermon-node.service`, `deploy/policy.toml.example`, `deploy/install-node.sh`), documented in `docs/NODE-DEPLOY.md` with a scoped `/etc/sudoers.d/astermon-node` example.
- Verified checks:
  - `crates/astermon-node/tests/node_tests.rs` (5 tests: positive/negative envelope vectors, fail-closed policy + symlink escape + protected IP + redaction, `0600` keypair + revoke wipe, `schemas/fixtures/` validation, `cargo metadata` dependency isolation).
  - `tests/ops_node_e2e.rs` (`real_astermon_node_enroll_read_mutate_approval_and_revoke_e2e` pairing the real hub router and real `astermon-node` client for enroll, `node_overview`, approved `service_restart` policy enforcement, and revoke).
  - Live check against `http://10.252.244.42:8270`: enrolled `node_a3f5206597e4`, confirmed `enrolled True` in `GET /api/ops/nodes`, revoked via `POST /api/ops/nodes/{id}/revoke`, confirmed `revoked False`, clean process exit, and wiped state files.
  - Note: TLS (`wss://`) in `astermon-node` uses the workspace's existing `tokio-tungstenite = "0.29.0"` (plain `ws://` over VPN/tunnel; `tokio-rustls` is not in the offline `Cargo.lock`).
