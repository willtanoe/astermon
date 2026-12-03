# Astermon Hub Deployment Guide

This guide covers deploying the Astermon Hub (`astermon`) and optional OpenCode sidecar on a Linux host with `systemd`.

## 1. Build from Source

```bash
npm --prefix frontend ci
npm --prefix frontend run build
cargo build --release --locked -p astermon
```

Install the binary:

```bash
sudo install -m 0755 target/release/astermon /usr/local/bin/astermon
```

## 2. Create Service Account & Directories

```bash
sudo useradd --system --home-dir /var/lib/astermon --shell /usr/sbin/nologin astermon
sudo install -d -o astermon -g astermon -m 0750 /var/lib/astermon
sudo install -d -o root -g astermon -m 0750 /etc/astermon
```

## 3. Configure the Hub

Copy `deploy/astermon.toml.example` to `/etc/astermon/astermon.toml` and edit:

- `bind`: e.g. `127.0.0.1:8270` behind a TLS reverse proxy, or `0.0.0.0:8270` with TLS.
- `public_url`: your `https://<hub-host>` URL.
- `data_dir`: `/var/lib/astermon`.
- `secure_cookies`: `true` (default when `public_url` is HTTPS).

## 4. Configure the LLM Gateway (`/etc/astermon/llm.env`)

Create `/etc/astermon/llm.env` with `0600` permissions (owned by `astermon:astermon` if editable from Control Panel > Settings):

```bash
cat <<'EOF' | sudo tee /etc/astermon/llm.env >/dev/null
ASTERMON_LLM_BASE_URL=https://api.deepseek.com/v1
ASTERMON_LLM_MODEL=deepseek-chat
ASTERMON_LLM_API_KEY=<your-api-key>
EOF
sudo chown astermon:astermon /etc/astermon/llm.env
sudo chmod 0600 /etc/astermon/llm.env
```

> **Note:** OpenCode sidecar egress is intentionally open so the hub LLM proxy or hosted OpenCode models can reach the configured provider. Tool outputs are secret-redacted before leaving the hub, and operators must ensure their chosen model provider meets their data-handling policy.

## 5. Install Systemd Units

```bash
sudo install -m 0644 deploy/astermon.service /etc/systemd/system/astermon.service
sudo install -m 0644 deploy/astermon-opencode-sidecar.service /etc/systemd/system/astermon-opencode-sidecar.service
sudo systemctl daemon-reload
sudo systemctl enable --now astermon
```

Verify health:

```bash
curl -fsS http://127.0.0.1:8270/healthz
```

Generate a one-time setup token and create the initial admin account (then open `https://<hub-host>` in a browser):

```bash
sudo -u astermon ASTERMON_CONFIG=/etc/astermon/astermon.toml /usr/local/bin/astermon setup-token
```

## 6. Why the Hub Does Not Inspect Itself

The hub (`astermon.service`) runs inside a strict systemd sandbox (`NoNewPrivileges=yes`, `ProtectSystem=strict`, empty `CapabilityBoundingSet`, `MemoryDenyWriteExecute=yes`) and **never** executes host inspection or remediation tools in-process. Keeping trust roots separated ensures a hub HTTP/UI bug cannot directly execute host commands.

When installed with `installer/install.sh` (`--with-local-node`, enabled by default), the hub provisions a separate local `astermon-node` (`This server (<hostname>)`) with a read-only default `policy.toml`, scoped sudoers, a single-use unprinted enrollment token, and hard self-protection blocking mutations on `astermon`, `astermon-node`, and `astermon-opencode-sidecar`. Mutating tools on the local node remain disabled unless explicitly enabled in **Control Panel > Components**.

## 7. Next Steps

- Deploy node agents using [docs/NODE-DEPLOY.md](NODE-DEPLOY.md).
- Configure alert thresholds, budgets, and security hardening in Control Panel.
- Review [docs/OPS-RUNBOOK.md](OPS-RUNBOOK.md) for backup, restore, and audit anchor verification.

## 8. Supported Platforms

- **Hub (`astermon`):** Dynamically linked Linux binary (`x86_64` and `aarch64`). CI enforces a GLIBC symbol floor of `GLIBC_2.35` on `x86_64` (Ubuntu 22.04) and `GLIBC_2.39` on `aarch64` (Ubuntu 24.04 ARM). On `x86_64`, use Ubuntu 22.04+ or AlmaLinux 10 (not AlmaLinux 9, which ships glibc 2.34). Supporting older glibc hosts for the hub would require building in an older-glibc container or statically linking `astermon` (including `libsqlite3-sys`) against musl.
- **Node agent (`astermon-node`):** Static musl Linux binary (`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`) with zero GLIBC dependencies — runs on any Linux distribution with `systemd`.
