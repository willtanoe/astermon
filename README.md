<div align="center">

# Astermon

### Self-hosted server management, file storage, and web desktop

**Turn any Linux server into a fast, self-hosted web desktop — shipped as a single Rust binary.**

Manage files, monitor live metrics, run Docker Compose stacks, configure NAS-style permissions, open browser terminals, and install apps — all from one lightweight web UI with no Node.js or external database required on the server.

[![CI](https://github.com/willtanoe/astermon/actions/workflows/ci.yml/badge.svg)](https://github.com/willtanoe/astermon/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/willtanoe/astermon?filter=v%2A&style=flat)](https://github.com/willtanoe/astermon/releases/latest)
[![Platforms](https://img.shields.io/badge/platforms-linux%20x86__64%20%7C%20aarch64-informational)](docs/COMPATIBILITY.md)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[Repository](https://github.com/willtanoe/astermon) · [Quick Start](#quick-start) · [Screenshots](#screenshots) · [Features](#built-in-apps--capabilities) · [Changelog](CHANGELOG.md) · [Report an Issue](https://github.com/willtanoe/astermon/issues/new/choose)

Based on RAST by Enricko Putra Hartono (MIT).

</div>

<br />

![Astermon Desktop](docs/screenshots/desktop.jpg)

> **Status:** Pre-1.0 active development (latest release linked above). APIs and data formats may still evolve before v1.0 — check [CHANGELOG.md](CHANGELOG.md) and [OPERATIONS.md](docs/OPERATIONS.md) before upgrading production hosts.

---

### Hub-Agent AI Ops & Fleet Control Plane

Astermon serves as the **Hub UI and control plane** for an AI ops agent and managed Linux fleet:
- **Hub Control Plane (`src/ops/`):** Manages node enrollment (`POST /api/ops/enrollment-tokens`), live WSS sessions (`/api/ops/ws` with Ed25519 challenge-response), signed `ActionEnvelope` dispatch (`RFC 8785` JCS + `Ed25519`), JSON Schema Draft-07 argument validation (`schemas/tools/`), per-node RBAC (`node_scopes`), two-person high-risk approvals with password re-authentication, secret redaction, and an append-only hash-chained `ops_audit` ledger.
- **Rust Node Agent (`crates/astermon-node`, binary `astermon-node`):** Outbound-only WebSocket agent sharing `crates/astermon-proto` with the hub (zero hub/axum/sqlx dependencies), enforcing local fail-closed `/etc/astermon-node/policy.toml`, `0600` Ed25519 keys, nonce replay protection, and `execve` argv-only execution for all 15 v1 tools (see [docs/NODE-DEPLOY.md](docs/NODE-DEPLOY.md)).
- **Isolated Agent Runtime:** Runs `opencode` `1.19.6` as an unprivileged `--pure` sidecar (`deploy/astermon-opencode-sidecar.service`, `IPAddressDeny=any`, `IPAddressAllow=localhost`) talking only to the Hub's localhost `astermon-tools` MCP server and localhost OpenAI-compatible LLM proxy using per-run bearer tokens.
- **Hub UI (`frontend/src/apps/`):** **Ops Agent** (`agent`), **Approvals** (`approvals`), **Fleet** (`fleet`), and **Ops Audit** (`audit`), plus a live pending-approvals shell badge and Web Push support.

See [docs/OPS-RUNBOOK.md](docs/OPS-RUNBOOK.md) for deployment, hardening, and backup-verification procedures.

---

## Why Astermon?

- **Single binary, tiny footprint** — Written in Rust + Axum with embedded frontend assets and SQLite: the web server and the Docker worker are two small native processes.
- **Real desktop workflow in the browser** — Multi-window workspace, taskbar, pinned apps, mobile layout, light/dark themes, custom wallpapers, and live SSE synchronization across tabs and sessions.
- **NAS-grade access control** — Multi-group membership, shared-folder and app rules, per-user overrides with an **Effective Access** inspector, live revocation, and full audit logs.
- **Extensible via App Center** — Install verified language runtimes (Python, Go, Node.js, Rust, Java, .NET, Bun, Zig, and more) plus optional apps like **AI Agent** and sandboxed web apps (e.g., Craft apps) with direct **Open with** support from File Station.
- **Security-first defaults** — No default password, Argon2id hashing, isolated Docker worker process, and Sigstore keyless build-provenance attestations on every release.

---

## Screenshots

| | |
| :---: | :---: |
| **Login** | **File Station** |
| ![Login](docs/screenshots/login.jpg) | ![File Station](docs/screenshots/file-station.jpg) |
| **Dark Theme** | **App Center** |
| ![Dark Theme](docs/screenshots/dark-theme.jpg) | ![App Center](docs/screenshots/package-center-all.jpg) |
| **Personalize** | **Custom Wallpaper Crop** |
| ![Personalize](docs/screenshots/personalize.jpg) | ![Custom Wallpaper Crop](docs/screenshots/wallpaper-crop.jpg) |
| **Appearance Settings** | **Resource Monitor** |
| ![Appearance](docs/screenshots/control-panel-appearance.jpg) | ![Resource Monitor](docs/screenshots/resource-monitor.jpg) |
| **Users & Groups** | **Effective Access** |
| ![Users & Groups](docs/screenshots/user-groups-groups.jpg) | ![Effective Access](docs/screenshots/user-groups-effective-access.jpg) |

<p align="center">
  <strong>Mobile Layout</strong><br />
  <img src="docs/screenshots/mobile.jpg" alt="Astermon Mobile Layout" width="320" />
</p>

---

## Built-in Apps & Capabilities

| App / Feature | What it does |
| --- | --- |
| **File Station** | Browse, upload, download, rename, copy, move, preview, and restore files with per-user homes, shared folders, quotas, and **Open with** integration for compatible apps. |
| **Applications** | Unified launcher for every app an account can access; drag and pin apps to the desktop or taskbar per account. |
| **Docker** *(optional)* | Deploy and manage Docker Compose stacks through an isolated administrative worker. Can be uninstalled in App Center. |
| **Resource Monitor** | Real-time CPU, memory, swap, disk, network, and container metrics. |
| **App Center** | Manage optional Astermon apps, server components, verified runtimes from a signed catalog (Python, PHP, Go, Node.js, Rust, Java/Temurin, Kotlin, C/C++, Zig, .NET, Bun, Deno, Flutter/Dart, and more) with version switching and rollback, plus packages from GitHub Releases ([handoff](docs/package-center-handoff.md)). |
| **Terminal** | Multi-tab browser shells that persist across reloads — admin root shells (off by default until `sudo astermon terminal enable`) and isolated per-user sandbox containers with no network ([details](docs/TERMINAL.md)). |
| **Users & Groups** | NAS-style groups with shared-folder and application rules, per-user direct overrides, Effective Access explanation, and live reauthorization. Group rules never elevate admin privileges. |
| **Control Panel & Appearance** | Manage profile, passwords, users, roles, quotas, storage paths, component health, wallpapers, light/dark/system mode, and 10 accent presets saved per account. |
| **Backup Center** *(optional)* | Consistent SQLite + configuration backups with schedules, retention policies, and restore guidance. Can be uninstalled in App Center. |
| **Activity Logs** | Auditable trail of every action — who, what, when, and result. |
| **Live Updates** | Single authenticated SSE stream per tab keeps files, apps, containers, backups, logs, and settings synchronized in real time — including changes made outside Astermon. |

---

## Quick Start

**Requirements:** Linux (`x86_64` or `aarch64`) with `systemd`. See [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) for glibc versions. Docker is optional.

```bash
# 1. Install the latest prebuilt, checksum-verified binary
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh | sudo sh

# 2. Create the first administrator (CLI only — there is no default password)
sudo -u astermon astermon user create-admin admin --password-stdin

# 3. Put 127.0.0.1:8720 behind your HTTPS reverse proxy and sign in
```

<details>
<summary>Inspect before running, dry-run, or verify Sigstore provenance</summary>

```bash
# Download and inspect the installer first
curl -fsSLO https://github.com/willtanoe/astermon/releases/latest/download/install.sh
less install.sh
sudo sh install.sh

# Preview what the installer will do without changing the system
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh | sh -s -- --dry-run

# Enforce Sigstore build-provenance verification during install (requires gh CLI 2.49+)
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh \
  | sudo sh -s -- --verify-attestation
```

</details>

The installer creates the `astermon` service account, `/etc/astermon/`, `/var/lib/astermon/`, and `/srv/astermon/`, installs `astermon.service`, and binds to `127.0.0.1:8720`. See [docs/INSTALL.md](docs/INSTALL.md) for reverse proxy setup, flags, and release pinning.

---

## Lightweight & Hardened by Design

### Security Model

- **Strong authentication** — Argon2id password hashing (19 MiB, 2 iterations, 1 lane), login rate limiting, account lockout, and no public registration.
- **Session & CSRF protection** — Server-side sessions stored as SHA-256 hashes; `HttpOnly`, `Secure`, `SameSite=Lax` cookies; CSRF tokens required on every mutating request.
- **Filesystem isolation** — Server-enforced per-user home isolation with path-traversal and symlink-escape protection on every endpoint.
- **Privilege separation** — Docker operations run through a dedicated worker process (`astermon-worker.service`); the web server never talks directly to the Docker socket.
- **Supply-chain provenance** — Every release publishes `SHA256SUMS` and keyless Sigstore build-provenance attestations.

See [SECURITY.md](SECURITY.md) for reporting vulnerabilities and [docs/audit-hardening-handoff.md](docs/audit-hardening-handoff.md) for the v0.3.0 security audit and verification suite.

---

## Configuration & Build from Source

Default server paths (configured via `/etc/astermon/astermon.toml` or `ASTERMON_*` environment variables — see [docs/CONFIGURATION.md](docs/CONFIGURATION.md) and `.env.example`):

| Item | Default Path |
| --- | --- |
| Configuration | `/etc/astermon/astermon.toml` |
| Database & backups | `/var/lib/astermon/` |
| User files & shared folders | `/srv/astermon/` |
| Binary | `/usr/local/bin/astermon` |
| Systemd units | `astermon.service`, `astermon-worker.service` |

<details>
<summary>Build from source (Rust + Node.js 22+)</summary>

Node.js and npm are required **for the frontend build only** — the installed server never needs Node.js.

```bash
git clone https://github.com/willtanoe/astermon.git
cd astermon
npm --prefix frontend ci
npm --prefix frontend run build
cargo build --release --locked --bin astermon
./target/release/astermon version
```

</details>

---

## Documentation

| Topic | Guides |
| --- | --- |
| **Deployment** | [Installation](docs/INSTALL.md) · [Compatibility](docs/COMPATIBILITY.md) · [Configuration](docs/CONFIGURATION.md) · [Operations (backup, update, rollback)](docs/OPERATIONS.md) |
| **Administration** | [Users & Groups](docs/user-groups-handoff.md) · [Terminal](docs/TERMINAL.md) · [App Center](docs/package-center-handoff.md) · [Wallpapers & Licenses](docs/WALLPAPERS.md) |
| **Architecture & API** | [Architecture](docs/ARCHITECTURE.md) · [API Reference](docs/API.md) · [Realtime Sync Contract](docs/REALTIME.md) |
| **Security & Releases** | [Security Policy](SECURITY.md) · [Audit & Hardening Report](docs/audit-hardening-handoff.md) · [Changelog](CHANGELOG.md) |

---

## License

MIT — see [LICENSE](LICENSE). Dependency licenses are listed in [docs/THIRD-PARTY-LICENSES.md](docs/THIRD-PARTY-LICENSES.md).
