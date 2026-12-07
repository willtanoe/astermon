# Deploying `astermon-node` to Managed Servers

This guide covers installing, enrolling, configuring, and revoking the static `astermon-node` agent on remote Linux servers.

## Placeholders Used in This Guide

| Placeholder | What it is | Where to get it | Example |
| --- | --- | --- | --- |
| `<VERSION>` | Release version without `v` | [GitHub Releases](https://github.com/willtanoe/astermon/releases) | `0.12.0` |
| `<ARCH>` | Node CPU architecture (`x86_64` or `aarch64`) | Output of `uname -m` on the target node | `x86_64` |
| `<HUB_URL>` | Reachable URL of the Astermon hub | Your hub reverse-proxy URL or `http://192.0.2.10:8270` | `https://hub.example.com` |
| `<NODE_TARBALL>` | Downloaded static node tarball filename | GitHub Release assets | `astermon-node-0.12.0-linux-x86_64.tar.gz` |
| `<TARBALL_SHA256>` | Expected SHA-256 hex digest of `<NODE_TARBALL>` | `SHA256SUMS` on GitHub Release | `e8753abf...` |
| `<NODE_LABEL>` | Display name for the node in Fleet | Chosen by the operator | `node-01.example.com` |
| `<ENROLL_TOKEN>` | Single-use enrollment token (`enr_...`, 15-min TTL) | **Fleet > Create Token** in the hub UI | `enr_...` |
| `<NODE_ID>` | Assigned node identifier (`node_...`) | Printed during `enroll` or shown in **Fleet** | `node_0123456789ab` |

## 1. Requirements & Network Model

- **Binary:** Static musl Linux binary (`x86_64` and `aarch64`, zero `GLIBC_` dependencies). Runs on any Linux host with `systemd` (AlmaLinux 8/9/10, Ubuntu 18.04+, Debian 10+).
- **Inbound ports:** None. `astermon-node` never listens on any TCP/UDP port.
- **Outbound requirement:** The node must be able to reach `<HUB_URL>` outbound over HTTPS (`443/tcp`) or HTTP (`8270/tcp`) for enrollment and persistent WebSocket (`/api/ops/ws`).
- **Plain `http://` (`ws://`) vs `https://` (`wss://`) limits:** When `<HUB_URL>` uses `http://` (for example `http://192.0.2.10:8270` on a LAN), `astermon-node` connects over unencrypted `ws://` without requiring an extra flag. On `ws://`, the single-use `<ENROLL_TOKEN>`, the hub's public key during TOFU enrollment, and all subsequent Ed25519-signed action/result envelopes are sent without transport encryption (Ed25519 signatures guarantee authenticity and tamper resistance, not confidentiality). Pass `--hub-fingerprint sha256:<HEX>` (shown in **Fleet** next to the install command) to pin the hub Ed25519 key out-of-band during enrollment; if `--hub-fingerprint` is omitted on `http://`, `install-node.sh` prints a TOFU warning. Use plain `http://` only on a trusted LAN or VPN; use `https://` (`wss://`) behind a TLS reverse proxy on untrusted networks.

## 2. Create an Enrollment Token on the Hub

1. Sign in to the Astermon web UI as an administrator or a user with `ops.nodes.manage`.
2. Open **Fleet**.
3. Enter `<NODE_LABEL>` (for example `node-01.example.com`) and click **Create Enrollment Token**.
4. For release builds, click **Copy Install Command** for a ready-to-paste command (detects `x86_64`/`aarch64`, downloads the matching tarball and `SHA256SUMS`, verifies the checksum, and pipes the token via `--token-stdin`). For dev builds or offline nodes, copy `<ENROLL_TOKEN>` and follow Section 3 below.

![Astermon Fleet Enrollment](images/fleet-status.png)

## 3. Download and Install on the Target Node

### Option A: Target Node Has Internet Access

Download `<NODE_TARBALL>` and `SHA256SUMS` on the target server, verify `SHA256SUMS`, extract `install-node.sh` from inside the tarball, and pass the token via `--token-stdin` (matching the **Fleet > Copy Install Command** flow). Avoid `--token <ENROLL_TOKEN>` on shared hosts because command-line arguments are visible in `ps` output and shell history. On minimal servers without `sudo`, run the commands as `root` directly (or use the `run_as_root` check below).

```bash
curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/<NODE_TARBALL>"
curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/SHA256SUMS"
sha256sum --check --ignore-missing --strict SHA256SUMS
tar -xzf "<NODE_TARBALL>" --strip-components=1 --wildcards "*/install-node.sh"
run_as_root() { if [ "$(id -u)" -eq 0 ]; then "$@"; elif command -v sudo >/dev/null 2>&1; then sudo "$@"; else echo "Root privileges or sudo are required to install astermon-node." >&2; return 1; fi; }
read -rsp "Enrollment token: " tok; echo
printf '%s\n' "$tok" | run_as_root bash install-node.sh --hub-url "<HUB_URL>" --tarball "<NODE_TARBALL>" --sha256 "<TARBALL_SHA256>" --token-stdin
```

### Option B: Nodes Without Internet Access (Air-Gapped / Restricted Egress)

Download `<NODE_TARBALL>` and `SHA256SUMS` on your workstation, copy both files to the node with `scp`, verify the checksum on the node, and install from the local tarball:

```bash
scp "<NODE_TARBALL>" SHA256SUMS root@node-01.example.com:/tmp/
```

Then on `node-01.example.com`:

```bash
cd /tmp
sha256sum --check --ignore-missing --strict SHA256SUMS
tar -xzf "<NODE_TARBALL>" --strip-components=1 --wildcards "*/install-node.sh"
run_as_root() { if [ "$(id -u)" -eq 0 ]; then "$@"; elif command -v sudo >/dev/null 2>&1; then sudo "$@"; else echo "Root privileges or sudo are required to install astermon-node." >&2; return 1; fi; }
read -rsp "Enrollment token: " tok; echo
printf '%s\n' "$tok" | run_as_root bash install-node.sh --hub-url "<HUB_URL>" --tarball "<NODE_TARBALL>" --sha256 "<TARBALL_SHA256>" --token-stdin
```

Example output:

```text
Verified SHA-256 checksum for astermon-node-0.12.0-linux-x86_64.tar.gz
enrolled node_id=node_0123456789ab label=node-01.example.com
astermon-node installed successfully
```

### What `install-node.sh` Creates

| Path / Resource | Purpose | Mode / Owner |
| --- | --- | --- |
| `astermon-node` system user | Unprivileged service account | `nologin` shell |
| `/opt/astermon-node/astermon-node` | Static `astermon-node` binary | `0755` `root:root` |
| `/etc/astermon-node/policy.toml` | Default read-only tool & path allowlist | `0644` `root:root` |
| `/var/lib/astermon-node/identity.json`, `node.key` | Node ID, hub URL, and Ed25519 private key | `0700` dir / `0600` key `astermon-node` |
| `/etc/systemd/system/astermon-node.service` | Hardened `systemd` service | `0644` `root:root` |

The default `policy.toml` enables only read-only tools (`node_overview`, `service_status`, `services_list`, `failed_units`, `journal_read`, `disk_usage`, `top_processes`, `listening_ports`, `firewall_summary`, `fail2ban_status`, `config_read`, `pm2_status`) with `allowed_units = []`, `sudo_systemctl = false`, and `sudo_firewall = false`.

## 4. Verify the Node Is Online

On the node host:

```bash
sudo systemctl status astermon-node.service --no-pager
```

In the hub's **Fleet** window, `<NODE_LABEL>` appears with status **Online**. Tools whose underlying binary or privilege is absent on that host (such as `fail2ban_status` when `fail2ban-client` is not installed) report `"not available"` cleanly instead of failing the run.

## 5. Enabling Mutating Tools (Optional)

Mutations are blocked fail-closed until explicitly enabled in **both** places:

- **On a remote node:** Edit `/etc/astermon-node/policy.toml` to add the mutating tool (for example `"service_reload"` or `"service_restart"`), list exact units in `allowed_units`, configure scoped `sudoers` if `sudo_systemctl = true` (see `/etc/sudoers.d/astermon-node`), set `NoNewPrivileges=no` if using `sudo`, and restart `astermon-node`:

  ```bash
  sudo systemctl restart astermon-node.service
  ```

- **On the hub's `"This server"` local node:** Even if `policy.toml` allows a mutating tool, the hub enforces read-only mode until an admin enables mutations under **Control Panel > Components > Local Node ("This server")**. Protected Astermon control-plane units (`astermon`, `astermon-node`, `astermon-opencode-sidecar`, `astermon-backup`) are always rejected by node self-protection.

## 6. Revoking, Re-Enrolling, and Uninstalling

- **Revoke:** Click **Revoke** next to `<NODE_ID>` in **Fleet**. The hub disconnects the session immediately and instructs `astermon-node` to wipe `identity.json` and `node.key` and exit cleanly.
- **Re-enroll:** Create a new enrollment token in **Fleet** and run:

  ```bash
  sudo -u astermon-node /opt/astermon-node/astermon-node enroll --hub-url "<HUB_URL>" --token "<ENROLL_TOKEN>" --state-dir /var/lib/astermon-node
  sudo systemctl restart astermon-node.service
  ```

- **Uninstall:**

  ```bash
  sudo systemctl disable --now astermon-node.service
  sudo rm -f /etc/systemd/system/astermon-node.service /etc/sudoers.d/astermon-node
  sudo systemctl daemon-reload
  sudo rm -rf /opt/astermon-node /etc/astermon-node /var/lib/astermon-node
  sudo userdel astermon-node
  ```

## 7. Why the Hub Does Not Inspect Itself

The Astermon hub never runs `systemctl`, `journalctl`, `ss`, or firewall commands in-process. Instead, the hub's own host is inspected through a dedicated local `astermon-node` (`"This server (<hostname>)"`, provisioned automatically by `--with-local-node`), preserving trust-root separation, the hub's `NoNewPrivileges=yes` sandbox, read-only default policy, and node-enforced self-protection.

## 8. Supported Platforms

- **Node agent (`astermon-node`):** Statically linked Linux binary (`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`) with zero `GLIBC_` symbol dependencies; runs on any Linux host with `systemd`.
- **Hub (`astermon`):** Dynamic Linux binary requiring `GLIBC_2.35+` on `x86_64` (Ubuntu 22.04+, AlmaLinux 10+; not AlmaLinux 9) and `GLIBC_2.39+` on `aarch64` (Ubuntu 24.04 ARM), enforced by CI.

## 9. Safe Node Self-Updates and Rollback

Node self-updates are **off by default** (`allow_self_update = false` in `/etc/astermon-node/policy.toml`).

- **How to enable (new node):** Pass `--enable-self-update` to `install-node.sh` during installation (or check **Enable self-update on this node** when generating the install command in **Fleet**).
- **How to enable on an already-enrolled node (no re-enrollment, no new token):** Editing `allow_self_update = true` in `/etc/astermon-node/policy.toml` alone is **not** sufficient because `astermon-node` also requires the root helper `/opt/astermon-node/apply-node-update.sh` and systemd units (`astermon-node-update.path` and `astermon-node-update.service`). Verify the release checksum first and run `--enable-self-update-only`:

  ```bash
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/install-node.sh"
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/astermon-node-<VERSION>-linux-<ARCH>.tar.gz"
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/SHA256SUMS"
  sha256sum --check --ignore-missing --strict SHA256SUMS
  sudo bash install-node.sh --enable-self-update-only --tarball "astermon-node-<VERSION>-linux-<ARCH>.tar.gz"
  ```

  This preserves `/var/lib/astermon-node/identity.json`, installs the root helper and hardened update units, sets `allow_self_update = true` in `/etc/astermon-node/policy.toml`, enables `astermon-node-update.path`, and restarts `astermon-node.service`.
- **Manual binary upgrade on an existing node (`--upgrade-only`):** To upgrade an already-enrolled node (for example moving from `0.10.1` to a newer release without re-enrolling or needing a new token):

  ```bash
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/install-node.sh"
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/astermon-node-<VERSION>-linux-<ARCH>.tar.gz"
  curl -fsSLO "https://github.com/willtanoe/astermon/releases/download/v<VERSION>/SHA256SUMS"
  sha256sum --check --ignore-missing --strict SHA256SUMS
  sudo bash install-node.sh --upgrade-only --tarball "astermon-node-<VERSION>-linux-<ARCH>.tar.gz"
  ```

  Add `--enable-self-update` to that command if you also want to install the self-update helper and units in the same step. `--upgrade-only` preserves `identity.json` and `policy.toml`, saves `.prev` for automatic rollback if the service fails to restart, and requires no token or hub URL.
- **Managing updates:** All node self-update requests and **Update All Eligible** canary rollouts are managed from **Control Panel > Updates** on the hub. Nodes report their real readiness state (`policy flag off`, `helper not installed`, or `ready`), and **Request Update** stays disabled unless the node is `ready` (or `"not reported"` on older agents). Older node binaries that do not report `arch` or swap/policy fields render `"not reported by this agent version"` cleanly in **Fleet** and **Resource Monitor**.
- **Heartbeat telemetry & `policy.toml` deep tools:** `astermon-node` collects `/proc` CPU, memory, swap I/O, filtered real mounts (with inodes), disk/network rates, failed systemd units, and `status_services` watchlist state within a 50 ms heartbeat budget. Deep inspection tools (`top_processes`, `listening_ports`, `journal_read`, `service_status`, `pm2_status`) remain on-demand, Ed25519-signed, and audited, distinguishing `not_supported` (older agent) from `not_allowed_by_policy` (blocked by `policy.toml` `allowed_tools`).
- **Trust model:**
  - **Update trust root:** The hub trusts GitHub Releases for the configured repository (`SHA256SUMS` and tarballs from the same tagged release), protected by GitHub tag protection and repository 2FA. The hub verifies tarball SHA-256 against `SHA256SUMS` from that release, but does **not** verify Sigstore build-provenance attestations automatically.
  - Only tagged GitHub Releases (`vX.Y.Z` or `vX.Y.Z-rcN` when `update_channel = "rc"` on the hub) are eligible; commits and `main` are never used.
  - Nodes never contact GitHub. The hub streams the verified tarball over the node's authenticated WebSocket session only after an operator approves the `node.self_update` (`high` risk, single-use, `action_hash`-bound) request. Model/MCP run tokens can never approve.
  - The node verifies the Ed25519 envelope signature against the pinned hub key, verifies `sha256`, checks static musl ELF architecture, and verifies `--version` is strictly newer than the running binary before staging.
- **Privilege boundary (`astermon-node-update.service`):**
  - Unprivileged `astermon-node` (`NoNewPrivileges=yes`, `ProtectSystem=strict`) only writes `/var/lib/astermon-node/staged/astermon-node` and `pending-update.json`.
  - Root-owned `astermon-node-update.path` + `astermon-node-update.service` (`/opt/astermon-node/apply-node-update.sh`, `ProtectSystem=strict`, `ReadWritePaths=/opt/astermon-node /var/lib/astermon-node`, `RestrictAddressFamilies=AF_UNIX`, `IPAddressDeny=any`) treats `/var/lib/astermon-node/` as untrusted: it refuses symlinks and group/world-writable files, checks owner UID, validates every field of `pending-update.json` against strict patterns, copies without dereferencing into a root-owned temporary path, re-hashes the copied binary against `binary_sha256`, checks ELF magic bytes, and runs `--version` **only** via privilege drop to `astermon-node` (root never executes the staged binary).
  - **What a compromised `astermon-node` process can and cannot do through the helper:** A compromised `astermon-node` process can trigger the path unit by writing `pending-update.json` and `staged/astermon-node`, and could cause the helper to swap `/opt/astermon-node/astermon-node` with a binary that passes `astermon-node --version` (printing `version`) and restarts `astermon-node.service` (as the same unprivileged `astermon-node` user, bounded by `policy.toml` and `NoNewPrivileges=yes`). It **cannot** trick `root` into executing arbitrary code, cannot follow symlinks to read/overwrite arbitrary files (e.g. `/etc/passwd`), cannot inject shell metacharacters or path traversal via `pending-update.json`, and cannot gain root privileges or write outside `/opt/astermon-node` and `/var/lib/astermon-node`.
- **Manual rollback:**

  ```bash
  sudo systemctl stop astermon-node.service
  sudo cp -f /opt/astermon-node/astermon-node.prev /opt/astermon-node/astermon-node
  sudo chmod 0755 /opt/astermon-node/astermon-node
  sudo systemctl start astermon-node.service
  ```
