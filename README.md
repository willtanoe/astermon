# Astermon

Astermon is a self-hosted Linux operations hub and web desktop with an AI Ops Agent that inspects and remediates servers through signed, allowlisted tools and one-click human approvals.

## Architecture

The hub (`astermon`) runs inside a hardened `systemd` sandbox, serves the web desktop and SSE event stream, and executes an unprivileged OpenCode `2.4.3` sidecar (`astermon-opencode-sidecar`) whose only tools come from the hub's local MCP server. Managed hosts run a static `astermon-node` agent that connects outbound over WebSocket (`WSS` or `WS`) with Ed25519 keys, enforces a local `policy.toml` allowlist, and never opens inbound ports.

![Astermon Architecture](docs/images/architecture.svg)

## Features

- **Fleet-first workspace & global scope:** Taskbar scope selector (`All Fleet`, `Hub`, or a specific node), read-only **Fleet Overview** window (opens on first desktop load without covering icons or widgets; movable, minimizable, closable, and reopenable from the Launcher), and fleet-aware **Resource Monitor** (fleet aggregates + ranked node table, per-node history sparklines).
- **Single-chat scoped Ops Agent:** One persistent chat window synchronized with the global node scope, live SSE phase updates, inline one-click `Approve` / `Reject` cards, and a daily token/cost usage meter.
- **First-class local hub node:** Installs and enrolls `"This server (<hostname>)"` automatically (`--with-local-node`) in read-only mode with hard self-protection against modifying Astermon units.
- **Fleet & Node Management:** Clickable status filters (`All`, `Online`, `Offline`, `Stale`, `Outdated`, `Failed`), sortable node table, tabbed node detail (`Overview`, `Resources`, `Services`, `Activity`, `Policy`), inline rename/revoke, and step-by-step enrollment with `--enable-self-update` option and pending token management.
- **Approvals & Hash-Chained Audit:** Dedicated **Approvals** queue in parity with inline chat cards, `action_hash`-bound Ed25519 envelopes, and tamper-evident **Ops Audit** log with `/api/ops/audit/verify`.
- **Governance & Control Panel:** Threshold **Alerts**, per-run and per-day **Usage & Budgets**, live **Model Settings** persisted to `0600` `/etc/astermon-hub/llm.env`, **Security** panel, local-node mutation toggle under **Control Panel > Components**, and centralized hub/node **Updates** with sequential canary rollout.

## Screenshots

All 7 `1440x900` screenshots below are generated automatically from synthetic demo data (`web-01`, `db-01`, `edge-01`) by [screenshots.yml](.github/workflows/screenshots.yml) and verified on every push by CI. See [docs/images/README.md](docs/images/README.md).

**Web Desktop**

![Astermon Web Desktop](docs/images/desktop.png)

**Ops Agent Chat & Inline Approvals**

![Astermon Ops Agent Chat](docs/images/agent-chat.png)

**Approvals Queue**

![Astermon Approvals Queue](docs/images/approvals.png)

**Fleet Status & Node Enrollment**

![Astermon Fleet Status](docs/images/fleet-status.png)

**Hash-Chained Ops Audit**

![Astermon Ops Audit](docs/images/ops-audit.png)

**Control Panel Security & Hardening**

![Astermon Control Panel Security](docs/images/security-panel.png)

**Resource Monitor**

![Astermon Resource Monitor](docs/images/resource-monitor.png)

## 5-Minute Quick Start

| Placeholder | What it is | Where to get it | Example |
| --- | --- | --- | --- |
| `<VERSION>` | Release version without `v` | [Releases](https://github.com/willtanoe/astermon/releases) (`tag` minus `v`) | `0.10.0` |
| `<SETUP_TOKEN>` | Single-use 60-minute first-run setup token | Printed by `astermon-hub setup-token` | `astermon_setup_...` |
| `<HUB_URL>` | Reachable hub base URL | Your hub host IP or reverse-proxy URL | `http://192.0.2.10:8270` |
| `<NODE_TARBALL>` | Downloaded static node tarball | GitHub Release assets | `astermon-node-0.10.0-linux-x86_64.tar.gz` |
| `<TARBALL_SHA256>` | Expected SHA-256 of `<NODE_TARBALL>` | `SHA256SUMS` on GitHub Release | `e8753abf...` |
| `<ENROLL_TOKEN>` | Single-use node enrollment token | **Fleet > Create Token** in the web UI | `enr_...` |

1. **Install the hub on your Linux server** (automatically provisions `"This server"` local node in read-only mode):

```bash
curl -fsSL https://github.com/willtanoe/astermon/releases/download/v<VERSION>/install.sh | sudo sh
```

2. **Generate the first-admin setup token** and complete `/api/setup` in your browser at `<HUB_URL>`:

```bash
sudo -u astermon-hub astermon-hub setup-token
```

Example output:

```text
Setup token (valid for 60 minutes, single use):

  astermon_setup_<hex>

Open http://192.0.2.10:8270 and paste it into the first-run setup form.
```

3. **Add a remote Linux node:** Open **Fleet**, enter a label, click **Create Enrollment Token**, copy the install command, and run it on the target node:

```bash
sudo bash install-node.sh --hub-url <HUB_URL> --tarball <NODE_TARBALL> --sha256 <TARBALL_SHA256> --token <ENROLL_TOKEN>
```

Example output:

```text
Verified SHA-256 checksum for astermon-node-0.10.0-linux-x86_64.tar.gz
enrolled node_id=node_0123456789ab label=node-01.example.com
astermon-node installed successfully
```

Full walkthroughs: [docs/DEPLOY-HUB.md](docs/DEPLOY-HUB.md) and [docs/NODE-DEPLOY.md](docs/NODE-DEPLOY.md).

## Supported Platforms

- **Node agent (`astermon-node`):** Static musl Linux binary (`x86_64` and `aarch64`, zero `GLIBC_` dependencies); runs on any Linux host with `systemd` (AlmaLinux 8/9/10, Ubuntu 18.04+, Debian 10+).
- **Hub (`astermon`):** Dynamic Linux binary (`x86_64` requires `GLIBC_2.35+` such as Ubuntu 22.04+ or AlmaLinux 10, not AlmaLinux 9; `aarch64` requires `GLIBC_2.39+` such as Ubuntu 24.04 ARM).

## Documentation & Credits

- [docs/DEPLOY-HUB.md](docs/DEPLOY-HUB.md) - Hub installation, firewall, TLS reverse proxy, LLM gateway, backup, and restore
- [docs/NODE-DEPLOY.md](docs/NODE-DEPLOY.md) - Remote node installation, read-only policy, mutations, and revocation
- [docs/CONNECTING-NODES.md](docs/CONNECTING-NODES.md) - Enrollment, Ed25519 challenge-response, WSS lifecycle, and clock sync
- [docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) - Symptom-to-fix guide and `journalctl` log commands
- [docs/CONFIGURATION.md](docs/CONFIGURATION.md) - Complete TOML keys and `ASTERMON_*` environment reference
- [docs/RELEASING.md](docs/RELEASING.md) - Release dry-run, tagging, checksums, and provenance verification
- [docs/README.md](docs/README.md) - Full documentation index
- [docs/reports/FINAL-REPORT.md](docs/reports/FINAL-REPORT.md) - Verification report and Go/No-Go summary
- [docs/THIRD-PARTY-LICENSES.md](docs/THIRD-PARTY-LICENSES.md) - Third-party license inventory
- License: MIT ([LICENSE](LICENSE)) - Based on RAST by Enricko Putra Hartono (MIT)
