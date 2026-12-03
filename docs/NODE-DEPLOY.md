# Astermon Node Agent (`astermon-node`) Deployment

`astermon-node` is an outbound-only Rust daemon that connects to the Astermon hub over WebSocket (`/api/ops/ws`) and executes only typed, schema-validated, hub-signed tools allowed by local `/etc/astermon-node/policy.toml`.

## 1. Build the Release Tarball

On the build host (or CI):

```bash
./scripts/build-node.sh
```

This produces `dist/astermon-node-<version>-linux-<arch>.tar.gz` (and `.sha256`) containing:
- `astermon-node` (release binary)
- `astermon-node.service` (hardened systemd unit)
- `policy.toml.example` (read-only fail-closed default policy)
- `install-node.sh` (idempotent installer)

## 2. Create an Enrollment Token on the Hub

In the Astermon **Fleet** window (or via `POST /api/ops/enrollment-tokens`), generate a one-time enrollment token.

## 3. Install & Enroll on the Managed Node

Copy the tarball to the target Linux host and run as `root`:

```bash
export ASTERMON_ENROLL_TOKEN="<one-time-token>"
sudo -E bash deploy/install-node.sh \
  --hub-url "ws://<hub-vpn-ip>:8270" \
  --tarball "dist/astermon-node-0.10.0-linux-x86_64.tar.gz"
```

What `install-node.sh` does:
1. Creates unprivileged system user `astermon-node`.
2. Installs `/opt/astermon-node/astermon-node`.
3. Writes `/etc/astermon-node/policy.toml` from `policy.toml.example` (if not already present).
4. Enrolls once using a `0600` temporary token file (never prints the token) and stores `/var/lib/astermon-node/node.key` (`0600`) and `identity.json` (`0600`).
5. Installs and starts `astermon-node.service`.

## 4. Scoped `sudoers` for Mutate Tools (Optional)

By default `policy.toml.example` only enables read tools (`sudo_systemctl = false`, `sudo_firewall = false`) and `astermon-node.service` sets `NoNewPrivileges=yes`.

If you want this node to execute specific mutate tools (`service_restart`, `service_reload`, `fail2ban_ban`, `fail2ban_unban`, `firewall_block_ip`), configure an explicit, scoped `/etc/sudoers.d/astermon-node` drop-in (mode `0440`, validated with `visudo -cf /etc/sudoers.d/astermon-node`) — **never** grant blanket `ALL` root access:

```sudoers
Defaults:astermon-node !requiretty

# Exact units only (must match allowed_units in /etc/astermon-node/policy.toml)
astermon-node ALL=(root) NOPASSWD: /usr/bin/systemctl restart nginx.service
astermon-node ALL=(root) NOPASSWD: /usr/bin/systemctl reload nginx.service

# Optional fail2ban / firewalld scoped commands (delete lines you do not use)
astermon-node ALL=(root) NOPASSWD: /usr/bin/fail2ban-client status*
astermon-node ALL=(root) NOPASSWD: /usr/bin/fail2ban-client set sshd banip *
astermon-node ALL=(root) NOPASSWD: /usr/bin/fail2ban-client set sshd unbanip *
astermon-node ALL=(root) NOPASSWD: /usr/bin/firewall-cmd --list-all
astermon-node ALL=(root) NOPASSWD: /usr/bin/firewall-cmd --add-rich-rule=*
```

Then:
1. Set `sudo_systemctl = true` / `sudo_firewall = true` and add the exact tools & units in `/etc/astermon-node/policy.toml`.
2. Set `NoNewPrivileges=no` and `CapabilityBoundingSet=CAP_SETUID CAP_SETGID CAP_AUDIT_WRITE CAP_DAC_READ_SEARCH` in `/etc/systemd/system/astermon-node.service` (required for setuid `sudo` + PAM account check), then run:
   ```bash
   sudo systemctl daemon-reload
   sudo systemctl restart astermon-node.service
   ```

## 5. Revocation

Revoking a node in the hub's **Fleet** window immediately disconnects the session and instructs `astermon-node` to delete `/var/lib/astermon-node/identity.json` and `node.key` and exit cleanly without reconnecting. To re-attach the host later, issue a new enrollment token and re-run `astermon-node enroll`.

## 6. Why the Hub Does Not Inspect Itself

The Astermon hub never runs `systemctl`, `journalctl`, `ss`, or firewall commands in-process. Instead, the hub's own host is inspected through a dedicated local `astermon-node` (`This server (<hostname>)`, provisioned automatically by `--with-local-node`), preserving trust-root separation, the hub's `NoNewPrivileges=yes` sandbox, read-only default policy, and node-enforced self-protection against modifying `astermon.service`, `astermon-node.service`, or `astermon-opencode-sidecar.service`.

## 7. Supported Platforms

- **Node agent (`astermon-node`):** Statically linked Linux binary (`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`) with zero `GLIBC_*` symbol dependencies; runs on any Linux distribution with `systemd` (including older distributions such as AlmaLinux 8/9, Debian 10+, Ubuntu 18.04+). `deploy/install-node.sh` verifies the tarball SHA-256 checksum (`--sha256`, `.sha256`, or `SHA256SUMS`) before extracting or modifying the system.
- **Hub (`astermon`):** Dynamically linked Linux binary requiring `GLIBC_2.35+` on `x86_64` (Ubuntu 22.04+, AlmaLinux 10+; not AlmaLinux 9) and `GLIBC_2.39+` on `aarch64` (Ubuntu 24.04 ARM), enforced by CI. Supporting older glibc hosts for the hub would require building in an older-glibc container or statically linking `astermon` (including `libsqlite3-sys`) against musl.
