# Astermon Hub Native AlmaLinux 10 Deploy Log

## 1. Sensible Defaults Used (Part A)
- **Bind address:** `0.0.0.0:8270` (updated from `127.0.0.1:8720`; no TLS, no `firewalld` changes; `secure_cookies` defaults to `false` when `public_url` is unset so plain HTTP login works without weakening cookie/CSRF settings)
- **Data directory:** `/var/lib/astermon` (`0700`, `astermon:astermon`)
- **Sidecar state directory:** `/var/lib/astermon-agent` (`0700`, `astermon-agent:astermon-agent`, with `HOME` and `XDG_*` pointed here because `ProtectHome=yes` is enforced)
- **LLM env file:** `/etc/astermon/llm.env` (`0600`, `root:root`, loaded via `EnvironmentFile=-/etc/astermon/llm.env` in `astermon.service`; created as an empty placeholder because it was absent on host)
- **Audit anchor sink:** `/var/log/astermon-anchor/anchors.jsonl` (`0620`, `root:astermon-anchor`, `chattr +a` on XFS)
- **SELinux:** `Enforcing` (unchanged; `restorecon -RF` applied; `ausearch -m avc -ts recent` returned `<no matches>`)

## 2. Installed Binaries & Service Accounts
- Service users created (`--system --no-create-home --shell /sbin/nologin`): `astermon`, `astermon-agent`, `astermon-anchor`.
- Hub binary: `/usr/local/bin/astermon` (built via `cargo build --release --locked`).
- Sidecar binary: `/usr/local/bin/opencode` -> `/opt/astermon-opencode/node_modules/.bin/opencode` (`opencode --version` -> `1.19.6`).

## 3. Systemd Units & Socket Verification
Installed to `/etc/systemd/system/`:
- `astermon.service` (`enabled`, `active`)
- `astermon-opencode-sidecar.service` (`enabled`, `active`, `IPAddressDeny=any`, `IPAddressAllow=localhost`)
- `astermon-backup.service` & `astermon-backup.timer` (`enabled`, `active`)

Observed `ss -tlnp` listeners:
```text
LISTEN 0 512 127.0.0.1:4096 0.0.0.0:* users:(("opencode",pid=791069,fd=11))
LISTEN 0 128 0.0.0.0:8270   0.0.0.0:* users:(("astermon",pid=793919,fd=13))
```
Verified on `10.252.244.42:8270`:
- `curl -fsS http://10.252.244.42:8270/healthz` -> `ok`
- `curl -fsS http://10.252.244.42:8270/api/bootstrap` -> `200 OK` (`setupRequired: false`)
- `POST http://10.252.244.42:8270/api/auth/login` with `Origin: http://10.252.244.42:8270` -> `401 Unauthorized` (Origin accepted; no `Secure` cookie block over HTTP)

## 4. Admin Setup, Backup & Restore Verification
- `curl -fsS http://127.0.0.1:8720/healthz` -> `ok`
- Admin user `admin` created via `astermon --config /etc/astermon/astermon.toml setup-token` + `POST /api/setup` -> HTTP `201` (token/password redacted).
- Live audit verify (`GET /api/ops/audit/verify`): `{"checkedRows":0,"firstBrokenSeq":null,"latestHash":null,"reason":null,"valid":true}`
- `systemctl start astermon-backup.service` produced `/var/lib/astermon/backups/astermon-db-20261201-232908.sqlite`.
- Restored backup + `secret.key` + `ops_hub.key` to a scratch directory running on `127.0.0.1:18721`:
  `GET /api/ops/audit/verify` -> `{"checkedRows":0,"firstBrokenSeq":null,"latestHash":null,"reason":null,"valid":true}`
