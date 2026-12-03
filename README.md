# Astermon

**Self-hosted fleet operations hub and AI ops agent** with a web desktop UI, outbound-only Rust node agents, Ed25519-signed tool execution, inline one-click approvals, and a hash-chained audit ledger — shipped as two small native binaries (`astermon` + `astermon-node`).

Based on [RAST](https://github.com/enrickoputra/rast) by Enricko Putra Hartono (MIT).

![Astermon Architecture](docs/images/architecture.svg)

## Key Capabilities

- **Single-chat Scoped Ops Agent** — Run read-only diagnostics or propose remediations across a single node, a selected group, or all authorized nodes with persistent conversation history and live SSE streaming.
- **Inline One-Click Approvals** — Mutating tools pause for explicit human approval inside the chat stream (and in the **Approvals** queue) with node name, tool, readable args, risk level, 10-minute expiry countdown, and `action_hash` binding. Models and MCP tokens can never approve.
- **Outbound-Only Rust Node Agent (`astermon-node`)** — Connects outbound over WSS with Ed25519 challenge-response auth (no inbound ports, no static tokens), verifies hub signatures/nonces/`action_hash`, enforces fail-closed `policy.toml` allowlists, and executes typed `execve` tools without a shell.
- **Fleet Status & Proactive Alerts** — Live fleet summary table with auto-refresh, per-node status panel (host overview, filesystems, services, top processes, listening ports, optional PM2 with graceful absence), and threshold alerts (disk, memory, failed units, load, offline) with in-app bell and optional webhooks.
- **Governance & Security Hardening** — Per-run and per-day token/cost budgets, live LLM gateway settings (`0600` `llm.env`), hash-chained `ops_audit` with hourly verification, session idle timeout, max sessions per user, login lockout, and CIDR IP allowlist with anti-lockout protection.

## Quick Start (Local Development)

**Platform support:** Astermon Hub (`astermon`) and Node Agent (`astermon-node`) target **Linux servers only** (`x86_64` and `aarch64`, with `astermon-node` shipped as a static musl binary for wide distro compatibility). macOS is supported only as a web browser client and for running the optional `npm --prefix frontend run screenshots` script.

**Prerequisites:** Rust toolchain, Node.js (20+), and SQLite (bundled via `sqlx`).

```bash
# 1. Build frontend assets
npm --prefix frontend ci
npm --prefix frontend run build

# 2. Run the hub locally (creates ./data/ and prints setup instructions)
./scripts/run-local.sh
```

To build the standalone node agent tarball (`astermon-node`, systemd unit, `policy.toml.example`):

```bash
./scripts/build-node.sh
```

## Production Deployment

- **Hub deployment:** [docs/DEPLOY-HUB.md](docs/DEPLOY-HUB.md)
- **Node agent deployment & scoped sudoers:** [docs/NODE-DEPLOY.md](docs/NODE-DEPLOY.md)
- **Configuration reference:** [docs/CONFIGURATION.md](docs/CONFIGURATION.md) (`ASTERMON_LLM_*`, `model_prices`, approval policy flags)
- **Ops runbook & security spec:** [docs/OPS-RUNBOOK.md](docs/OPS-RUNBOOK.md), [docs/step0-spec.md](docs/step0-spec.md)

> **OpenCode sidecar egress:** Sidecar egress is intentionally open so bundled hosted models (`opencode/glm-5.3-flash-free`) or a configured LLM gateway (`ASTERMON_LLM_*`) can be reached. Tool outputs are secret-redacted on both node and hub before reaching the model.

## Security Model

1. **Zero inbound ports on nodes:** `astermon-node` dials outbound WSS to `/api/ops/ws` and authenticates via Ed25519 challenge-response.
2. **Signed envelopes & fail-closed policy:** Every action is JCS-canonicalized, SHA-256 `action_hash` bound, and Ed25519 signed by the hub; nodes verify signature, `node_id`, expiry, nonce replay, local `policy.toml`, local tool class table, and JSON Schema before `execve`.
3. **Untrusted tool output & secret redaction:** Tool output is size-capped, secret-redacted on both node and hub, and wrapped as untrusted data before reaching the model.
4. **Model-cannot-approve:** Approval decisions require a human browser session + CSRF token and reject MCP/non-interactive credentials.
5. **Why the hub does not inspect itself:** The hub (`astermon.service`) runs with `NoNewPrivileges=yes`, `ProtectSystem=strict`, `CapabilityBoundingSet=`, and `MemoryDenyWriteExecute=yes` and never executes host tools in-process. Inspecting the hub host uses a separate local `astermon-node` (`This server (<hostname>)`, read-only by default, with self-protection blocking mutations on `astermon`, `astermon-node`, and `astermon-opencode-sidecar`) so trust roots and systemd sandboxes stay separated.

## Verification

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
npm --prefix frontend test
npm --prefix frontend run build
./scripts/generate-third-party-licenses.sh --check
```

## Documentation & Credits

- Full documentation index: [docs/README.md](docs/README.md)
- Release & eval report: [docs/reports/FINAL-REPORT.md](docs/reports/FINAL-REPORT.md)
- Disk cleanup & dependency audit: [docs/reports/CLEANUP.md](docs/reports/CLEANUP.md)
- Screenshot inventory: [docs/images/README.md](docs/images/README.md)
- Third-party licenses: [docs/THIRD-PARTY-LICENSES.md](docs/THIRD-PARTY-LICENSES.md)
- License: MIT ([LICENSE](LICENSE)) — Based on RAST by Enricko Putra Hartono (MIT).

## Supported Platforms

- **Node agent (`astermon-node`):** Statically linked Linux binary (`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`) with zero GLIBC dependencies — runs on any Linux host with `systemd` (including older distributions such as AlmaLinux 8/9, Debian 10+, Ubuntu 18.04+).
- **Hub (`astermon`):** Dynamically linked Linux binary (`x86_64` and `aarch64`). CI enforces a GLIBC symbol floor of `GLIBC_2.35` or newer on `x86_64` (built on Ubuntu 22.04) and `GLIBC_2.39` or newer on `aarch64` (built on Ubuntu 24.04 ARM). For example, `x86_64` supports Ubuntu 22.04+ and AlmaLinux 10, not AlmaLinux 9 (glibc 2.34). Supporting older glibc hosts for the hub would require building `astermon` in an older-glibc container (e.g. AlmaLinux 8/9) or statically linking `astermon` (including `libsqlite3-sys`) with musl.
