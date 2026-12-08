# Deploying the Astermon Hub

This guide covers installing, securing, backing up, and upgrading the Astermon hub on Linux.

## Placeholders Used in This Guide

| Placeholder | What it is | Where to get it | Example |
| --- | --- | --- | --- |
| `<VERSION>` | Release version without `v` | [GitHub Releases](https://github.com/willtanoe/astermon/releases) | `0.15.0` |
| `<ARCH>` | Hub CPU architecture (`x86_64` or `aarch64`) | Output of `uname -m` on the hub host | `x86_64` |
| `<HUB_URL>` | Public or LAN URL used to reach the hub | Reverse proxy domain or `http://<HUB_IP>:8270` | `https://hub.example.com` |
| `<HUB_IP>` | IP address of the hub host | Host network interface (`ip -4 addr`) | `192.0.2.10` |
| `<SETUP_TOKEN>` | Single-use 60-minute first-run setup token | Printed by `sudo -u astermon-hub /usr/local/bin/astermon-hub setup-token` | `astermon_setup_...` |
| `<LLM_BASE_URL>` | OpenAI-compatible gateway base URL | Your LLM provider or gateway | `https://api.example.com/v1` |
| `<LLM_MODEL>` | Model identifier sent by the proxy | Your LLM provider catalog | `deepseek-v4.1-flash` |
| `<LLM_API_KEY>` | Upstream LLM provider API key | Your LLM provider dashboard (never commit or log) | `sk-example-secret` |
| `<BACKUP_ARCHIVE>` | Path to a hub backup archive | `/var/lib/astermon-hub/backups/` | `astermon-backup.tar.gz` |

> [!CAUTION]
> **Security notes:**
>
> - Never expose the Astermon hub directly to the public internet without TLS and a reverse proxy. Set `public_url = "https://hub.example.com"` and `trusted_proxies` when behind nginx, Caddy, or Cloudflare Tunnel.
> - Enrollment tokens, setup tokens, and `ASTERMON_LLM_API_KEY` are credentials. Never pass secrets in shell arguments that persist in history, never paste them into tickets, and store LLM keys only in `0600` `/etc/astermon-hub/llm.env`.
> - Review verified guarantees, negative controls, and non-verified host limitations in [docs/reports/FINAL-REPORT.md](reports/FINAL-REPORT.md).

## 1. Requirements

- **OS:** Linux with `systemd` (`x86_64` with `GLIBC_2.35+` such as Ubuntu 22.04+ or AlmaLinux 10; `aarch64` with `GLIBC_2.39+` such as Ubuntu 24.04 ARM). Note: AlmaLinux 9 ships glibc 2.34 and is not supported for the hub binary.
- **CPU / RAM:** 2+ vCPU and 2+ GB RAM recommended (covers the hub plus the OpenCode `2.4.3` sidecar).
- **Network:** Port `8270/tcp` (or `443/tcp` via reverse proxy) reachable by operators and managed nodes.

## 2. Download and Verify the Release

Download the hub binary, checksums, and installer from the release page, then verify SHA-256 and GitHub Sigstore build provenance:

```bash
curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/astermon-hub-linux-<ARCH>"
curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/SHA256SUMS"
curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/install.sh"
sha256sum --check --ignore-missing --strict SHA256SUMS
```

Example output:

```text
astermon-hub-linux-x86_64: OK
```

Verify the build provenance attestation with `gh` (2.49+):

```bash
gh attestation verify "astermon-hub-linux-<ARCH>" --repo willtanoe/astermon
gh attestation verify SHA256SUMS --repo willtanoe/astermon
```

## 3. Install the Hub and Local Node

Run the installer as `root`. By default (`--with-local-node`), it installs `astermon-hub.service`, `astermon-opencode-sidecar.service` (OpenCode `2.4.3`), `astermon-hub-backup.timer`, and also provisions the hub's own host as `"This server (<hostname>)"` (`astermon-node.service`) in read-only mode with a single-use unprinted token stored in `0600` `/var/lib/astermon-node/.local-node.tok` (removed automatically on exit or error).

```bash
sudo sh install.sh --version <VERSION>
```

To skip provisioning the local node on the hub host:

```bash
sudo sh install.sh --version <VERSION> --no-local-node
```

Verify that all units are active and `/healthz` answers `ok`:

```bash
systemctl is-active astermon-hub.service astermon-opencode-sidecar.service astermon-node.service
curl -fsS http://127.0.0.1:8270/healthz
```

Example output:

```text
active
active
active
ok
```

## 4. First Admin Setup

Generate a single-use setup token (valid for 60 minutes) without printing any database secrets:

```bash
sudo -u astermon-hub /usr/local/bin/astermon-hub setup-token
```

Example output:

```text
Setup token (valid for 60 minutes, single use):

  astermon_setup_<hex>

Open http://192.0.2.10:8270 and paste it into the first-run setup form.
```

Open `<HUB_URL>` in your browser, paste `<SETUP_TOKEN>`, create the first administrator account, and sign in. Confirm `"This server (<hostname>)"` appears online with the `local` badge in **Fleet** and as the default scope in **Ops Agent**.

![Astermon Web Desktop](images/desktop.png)

You can also inspect runtime hardening checks (CSRF, HTTPS cookies, audit chain, IP allowlist, and LLM gateway key status) in **Control Panel > Security**:

![Astermon Control Panel Security](images/security-panel.png)

## 5. Configure the LLM Gateway and Price Table

The hub routes all OpenCode sidecar LLM calls through its local proxy so upstream keys never enter the sidecar environment. Create or edit `/etc/astermon-hub/llm.env` with mode `0600` owned by `root:astermon-hub` (or configure it live in **Control Panel > Model Settings**):

```bash
sudo install -m 0600 -o root -g astermon-hub /dev/null /etc/astermon-hub/llm.env
sudo tee /etc/astermon-hub/llm.env >/dev/null <<'EOF'
ASTERMON_LLM_BASE_URL=<LLM_BASE_URL>
ASTERMON_LLM_MODEL=<LLM_MODEL>
ASTERMON_LLM_API_KEY=<LLM_API_KEY>
EOF
```

Optional: set per-1M token pricing in `/etc/astermon-hub/env` so usage meters and daily budgets compute USD costs:

```bash
sudo tee -a /etc/astermon-hub/env >/dev/null <<'EOF'
ASTERMON_MODEL_PRICES_JSON={"deepseek-v4.1-flash":{"input_per_1m":0.14,"output_per_1m":0.28}}
EOF
sudo systemctl restart astermon-hub.service
```

## 6. OpenCode Sidecar

`astermon-opencode-sidecar.service` pins OpenCode to `v2.4.3` and launches `opencode run` with default-deny built-in tools (`"*" = false`), only the hub's `astermon-tools` MCP server allowed, and isolated per-run `HOME` / `XDG_*` directories under `/var/lib/astermon-hub/ops_runs/`.

## 7. Bind Address, Ports, and Firewall

Default hub bind is `0.0.0.0:8270` (`/etc/astermon-hub/astermon-hub.toml`).

- **When exposing directly on a trusted LAN/VPN (`8270/tcp`):** (Note: the `firewalld` and `ufw` commands below are standard host examples and are not exercised in CI.)
  - RHEL / AlmaLinux (`firewalld`):

    ```bash
    sudo firewall-cmd --permanent --add-port=8270/tcp
    sudo firewall-cmd --reload
    ```

  - Debian / Ubuntu (`ufw`):

    ```bash
    sudo ufw allow 8270/tcp
    ```

- **When using a TLS reverse proxy on the same host (recommended):** Bind `bind = "127.0.0.1:8270"` in `/etc/astermon-hub/astermon-hub.toml` and allow `443/tcp` (and `80/tcp` for ACME) instead of `8270/tcp`.

## 8. Optional TLS Reverse Proxy (nginx)

WebSocket connections (`/api/ops/ws`) and SSE streams (`/api/ops/runs/{id}/events`) require HTTP/1.1 upgrade headers and disabled proxy buffering:

```nginx
server {
    listen 443 ssl http2;
    server_name hub.example.com;

    ssl_certificate     /etc/letsencrypt/live/hub.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/hub.example.com/privkey.pem;

    location / {
        proxy_pass http://127.0.0.1:8270;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }
}
```

Set `public_url` and `trusted_proxies` in `/etc/astermon-hub/astermon-hub.toml`, then restart:

```toml
bind = "127.0.0.1:8270"
public_url = "https://hub.example.com"
trusted_proxies = ["127.0.0.1/32", "::1/128"]
```

```bash
sudo systemctl restart astermon-hub.service
sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
```

## 9. Upgrade, Backup, Restore, and Uninstall

- **Upgrade:** Download `install.sh` and `SHA256SUMS` from the release, verify the checksum, run a dry run, and install:

  ```bash
  curl -fsSLO https://github.com/willtanoe/astermon/releases/download/v<VERSION>/install.sh
  curl -fsSLO https://github.com/willtanoe/astermon/releases/download/v<VERSION>/SHA256SUMS
  grep " install.sh$" SHA256SUMS | sha256sum -c -
  sh install.sh --version <VERSION> --dry-run
  sudo sh install.sh --version <VERSION>
  sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
  ```

  Existing `/etc/astermon-hub/astermon-hub.toml` (`bind`, `public_url`, `data_dir`), `/var/lib/astermon-hub`, `/etc/astermon-node`, and `/var/lib/astermon-node/identity.json` state are preserved.
  - **Upgrading the local node agent on a running live hub:** `installer/install.sh` is **not** the supported way to upgrade the local node agent on a running live hub. Instead, download `install-node.sh`, `astermon-node-<VERSION>-linux-<ARCH>.tar.gz`, and `SHA256SUMS`, verify with `sha256sum --check --ignore-missing --strict SHA256SUMS`, and run `install-node.sh --upgrade-only` pointing `--install-dir` at the directory used by `astermon-node.service` (typically `/usr/local/bin` or `/opt/astermon-node`):

    ```bash
    sudo bash install-node.sh --upgrade-only --install-dir /usr/local/bin --tarball "astermon-node-<VERSION>-linux-<ARCH>.tar.gz"
    ```

- **Backup:** `astermon-hub-backup.timer` creates daily backups; run a manual backup with:

  ```bash
  sudo systemctl start astermon-hub-backup.service
  ```

- **Restore:** Stop the hub, extract `<BACKUP_ARCHIVE>` into `/var/lib/astermon-hub`, fix ownership, and start the hub:

  ```bash
  sudo systemctl stop astermon-hub.service
  sudo tar -xzf <BACKUP_ARCHIVE> -C /var/lib/astermon-hub
  sudo chown -R astermon-hub:astermon-hub /var/lib/astermon-hub
  sudo systemctl start astermon-hub.service
  ```

- **Uninstall:** Download and run `uninstall.sh` from the release page (preserves data unless `--purge` is passed):

  ```bash
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/uninstall.sh"
  sudo sh uninstall.sh
  ```

## 10. Why the Hub Does Not Inspect Itself

The hub (`astermon-hub.service`) runs inside a strict systemd sandbox (`NoNewPrivileges=yes`, `ProtectSystem=strict`, empty `CapabilityBoundingSet`, `MemoryDenyWriteExecute=yes`) and **never** executes host inspection or remediation tools in-process. Keeping trust roots separated ensures a hub HTTP/UI bug cannot directly execute host commands. Local host tools run exclusively through `astermon-node.service` with read-only defaults and hard self-protection against modifying `astermon`, `astermon-node`, `astermon-opencode-sidecar`, or `astermon-backup`.

## 11. Supported Platforms

- **Hub (`astermon`):** Dynamic Linux binary (`x86_64` requires `GLIBC_2.35+` such as Ubuntu 22.04+ or AlmaLinux 10, not AlmaLinux 9; `aarch64` requires `GLIBC_2.39+` such as Ubuntu 24.04 ARM), enforced by CI. Supporting older glibc hosts for the hub would require building in an older-glibc container or statically linking `astermon` (including `libsqlite3-sys`) with musl.
- **Node agent (`astermon-node`):** Static musl Linux binary (`x86_64` and `aarch64`, zero `GLIBC_` dependencies); runs on any Linux distribution with `systemd`.
