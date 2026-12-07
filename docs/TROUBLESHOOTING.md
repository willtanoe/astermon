# Troubleshooting

Diagnose and resolve common hub, node, proxy, and Ops Agent issues.

## Placeholders Used in This Guide

| Placeholder | What it is | Where to get it | Example |
| --- | --- | --- | --- |
| `<HUB_URL>` | Reachable hub base URL | Reverse proxy URL or `http://192.0.2.10:8270` | `https://hub.example.com` |
| `<NODE_ID>` | Assigned node identifier (`node_...`) | **Fleet** window or `identity.json` | `node_0123456789ab` |
| `<RUN_ID>` | Ops Agent run identifier (`run_...`) | Ops Agent UI or `ops_runs` table | `run_0123456789ab` |

## Symptom Reference Table

| Symptom | Likely Cause | Check Command | Fix |
| --- | --- | --- | --- |
| Node stays offline in **Fleet** | `astermon-node.service` stopped, revoked, or outbound blocked | `sudo systemctl status astermon-node.service --no-pager` | Start/restart `astermon-node.service`, verify outbound reachability to `<HUB_URL>/healthz`, or re-enroll if revoked |
| Enrollment token rejected or expired | Token already used (single-use), >15 min old, or wrong hub URL | `sudo journalctl -u astermon-hub.service -n 50 --no-pager` | Generate a fresh token in **Fleet > Create Token** and re-run `enroll` within 15 minutes |
| Hub unreachable from node | DNS failure, firewall blocking `8270/tcp` or `443/tcp`, or wrong TLS cert | `curl -fsS <HUB_URL>/healthz` | Open `8270/tcp` (`firewalld`/`ufw`) or `443/tcp` on proxy, verify DNS and TLS chain on the node |
| WebSocket blocked by reverse proxy | Proxy strips `Upgrade`/`Connection` headers or buffers responses | `sudo journalctl -u astermon-node.service -n 50 --no-pager` | Add `proxy_http_version 1.1`, `Upgrade`, `Connection "upgrade"`, and `proxy_buffering off` in nginx (see [DEPLOY-HUB.md](DEPLOY-HUB.md#8-optional-tls-reverse-proxy-nginx)) |
| Clock skew rejects auth or envelopes | NTP unsynchronized between hub and node | `timedatectl status` | Enable and start `chronyd` or `systemd-timesyncd` on both hosts until `System clock synchronized: yes` |
| `install-node.sh` checksum verification failed | Corrupted download, mismatched `SHA256SUMS`, or missing `.sha256` | `sha256sum <NODE_TARBALL>` | Re-download `<NODE_TARBALL>` and `SHA256SUMS` from the same release tag and verify before running `install-node.sh` |
| Hub UI unreachable | `astermon-hub.service` down, bound to `127.0.0.1` without proxy, or firewall | `sudo systemctl status astermon-hub.service --no-pager && curl -fsS http://127.0.0.1:8270/healthz` | Restart `astermon-hub.service`, check `/etc/astermon-hub/astermon-hub.toml` `bind`, or open firewall/proxy port |
| Ops Agent run stuck in `queued` | All `ASTERMON_RUN_CONCURRENCY` slots busy (>15s shows queue notice; >60s hits `queue_timeout`) | `sudo journalctl -u astermon-hub.service -n 100 --no-pager` | Wait for active runs to finish, click **Cancel** in Ops Agent, or tune `ASTERMON_RUN_CONCURRENCY` / `ASTERMON_RUN_QUEUE_TIMEOUT_SECS` |
| Tool row shows `not available` | Optional host binary (`fail2ban-client`, `ufw`, `nft`, `firewall-cmd`, `pm2`) missing or unpermitted | `which fail2ban-client firewall-cmd ufw nft pm2` | Expected graceful status when the optional tool is absent; install the tool or configure scoped `sudoers` if needed |
| `astermon-hub doctor` prints `public_url` / `trusted_proxies` warnings | Hub bound directly to `0.0.0.0:8270` over HTTP without reverse proxy | `sudo -u astermon-hub astermon-hub doctor` | Expected on direct HTTP/LAN hosts (see [OPS-RUNBOOK.md](OPS-RUNBOOK.md)); set `public_url` + `trusted_proxies` behind a TLS proxy to clear |

## Service Log Commands (`journalctl`)

View recent logs for each Astermon `systemd` unit:

```bash
sudo journalctl -u astermon-hub.service -n 100 --no-pager
sudo journalctl -u astermon-opencode-sidecar.service -n 100 --no-pager
sudo journalctl -u astermon-node.service -n 100 --no-pager
sudo journalctl -u astermon-hub-backup.service -n 100 --no-pager
```

Run built-in hub diagnostics:

```bash
sudo -u astermon-hub astermon-hub doctor
```

Example output:

```text
Astermon doctor - Astermon 0.10.0

[INFO] configuration file
        loaded /etc/astermon-hub/astermon-hub.toml
[    ] data directory writable ... ok (/var/lib/astermon-hub)
[    ] database ... ok (schema v34, /var/lib/astermon-hub/astermon-hub.db)
[    ] listen address ... in use by astermon-hub.service (0.0.0.0:8270)
[    ] time drift (system clock) ... ok
```
