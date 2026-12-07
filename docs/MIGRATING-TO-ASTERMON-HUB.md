# Migrating an Existing Hub from `astermon` to `astermon-hub`

This guide describes the one-time manual migration for an existing hub installation when upgrading to `astermon-hub`.

There are no compatibility symlinks and no dual-name fallbacks in code. Remote managed nodes (`astermon-node`, including `0.10.1` and `0.10.4`) require no changes because the WebSocket protocol is unchanged. However, an older `astermon-node` agent running on the hub host itself does not protect the new `astermon-hub` and `astermon-hub-backup` unit names, so the co-located node agent must be upgraded before or together with the hub.

## 1. Stop and Disable Old Units

```bash
sudo systemctl stop astermon-opencode-sidecar.service 2>/dev/null || true
sudo systemctl stop astermon-backup.timer astermon-backup.service 2>/dev/null || true
sudo systemctl stop astermon.service

sudo systemctl disable astermon-backup.timer 2>/dev/null || true
sudo systemctl disable astermon.service 2>/dev/null || true
```

## 2. Create the `astermon-hub` Service Account

```bash
sudo groupadd --system astermon-hub 2>/dev/null || true
sudo useradd --system --gid astermon-hub --home-dir /nonexistent --no-create-home \
  --shell /usr/sbin/nologin --comment "Astermon Hub service account" astermon-hub 2>/dev/null || true
```

## 3. Move Configuration, Data, and Database Files

Back up `/etc/astermon` and `/var/lib/astermon` before moving them, or move them directly after stopping the service:

```bash
sudo mv /etc/astermon /etc/astermon-hub
if [ -f /etc/astermon-hub/astermon.toml ]; then
  sudo mv /etc/astermon-hub/astermon.toml /etc/astermon-hub/astermon-hub.toml
  sudo sed -i 's|"/var/lib/astermon"|"/var/lib/astermon-hub"|g' /etc/astermon-hub/astermon-hub.toml
fi
if [ -f /etc/astermon-hub/astermon.env ]; then
  sudo mv /etc/astermon-hub/astermon.env /etc/astermon-hub/astermon-hub.env
  sudo sed -i 's|/etc/astermon/astermon.toml|/etc/astermon-hub/astermon-hub.toml|g; s|/var/lib/astermon|/var/lib/astermon-hub|g' /etc/astermon-hub/astermon-hub.env
fi

sudo mv /var/lib/astermon /var/lib/astermon-hub
for suffix in "" "-wal" "-shm"; do
  if [ -e "/var/lib/astermon-hub/astermon.db${suffix}" ]; then
    sudo mv "/var/lib/astermon-hub/astermon.db${suffix}" "/var/lib/astermon-hub/astermon-hub.db${suffix}"
  fi
done

sudo chown -R astermon-hub:astermon-hub /var/lib/astermon-hub
sudo chown root:astermon-hub /etc/astermon-hub
if [ -f /etc/astermon-hub/astermon-hub.toml ]; then
  sudo chown root:astermon-hub /etc/astermon-hub/astermon-hub.toml
  sudo chmod 0640 /etc/astermon-hub/astermon-hub.toml
fi
if [ -f /etc/astermon-hub/astermon-hub.env ]; then
  sudo chown root:astermon-hub /etc/astermon-hub/astermon-hub.env
  sudo chmod 0600 /etc/astermon-hub/astermon-hub.env
fi
```

## 4. Install the New Binary and Systemd Units

Install the new `astermon-hub` release using `install.sh` (which preserves the migrated `/etc/astermon-hub` and `/var/lib/astermon-hub` directories), or install the binary and unit files manually:

```bash
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh | sudo sh
```

Then remove the old unit files and binary if still present:

```bash
sudo rm -f /etc/systemd/system/astermon.service \
  /etc/systemd/system/astermon-backup.service \
  /etc/systemd/system/astermon-backup.timer \
  /usr/local/bin/astermon
sudo rm -rf /etc/systemd/system/astermon.service.d /run/astermon
sudo systemctl daemon-reload
```

If you use `astermon-opencode-sidecar.service`, update it from `deploy/astermon-opencode-sidecar.service` so `After=` and `Requires=` point to `astermon-hub.service`, then reload systemd.

## 5. Restart and Verify Health

```bash
sudo systemctl enable --now astermon-hub.service
sudo systemctl enable --now astermon-hub-backup.timer
sudo systemctl start astermon-opencode-sidecar.service 2>/dev/null || true

sudo /usr/local/bin/astermon-hub doctor
curl -fsS http://127.0.0.1:8720/healthz
```

Check that enrolled `astermon-node` agents reconnect automatically in **Fleet** (nodes do not require any configuration change).

## 6. Rollback

If you need to roll back to the previous `astermon` release:

```bash
sudo systemctl stop astermon-opencode-sidecar.service 2>/dev/null || true
sudo systemctl stop astermon-hub-backup.timer astermon-hub-backup.service 2>/dev/null || true
sudo systemctl stop astermon-hub.service

sudo mv /etc/astermon-hub /etc/astermon
if [ -f /etc/astermon/astermon-hub.toml ]; then
  sudo mv /etc/astermon/astermon-hub.toml /etc/astermon/astermon.toml
  sudo sed -i 's|"/var/lib/astermon-hub"|"/var/lib/astermon"|g' /etc/astermon/astermon.toml
fi
if [ -f /etc/astermon/astermon-hub.env ]; then
  sudo mv /etc/astermon/astermon-hub.env /etc/astermon/astermon.env
fi

sudo mv /var/lib/astermon-hub /var/lib/astermon
for suffix in "" "-wal" "-shm"; do
  if [ -e "/var/lib/astermon/astermon-hub.db${suffix}" ]; then
    sudo mv "/var/lib/astermon/astermon-hub.db${suffix}" "/var/lib/astermon/astermon.db${suffix}"
  fi
done
sudo chown -R astermon:astermon /var/lib/astermon

# Reinstall the previous release binary and unit files, then:
sudo systemctl daemon-reload
sudo systemctl enable --now astermon.service astermon-backup.timer
curl -fsS http://127.0.0.1:8720/healthz
```
