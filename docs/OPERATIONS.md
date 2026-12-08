# Operations

Day-2 procedures for a Astermon installation: service management, monitoring,
backup, restore, updates and rollback. Architecture and security background is
in [ARCHITECTURE.md](ARCHITECTURE.md); configuration keys are in
[CONFIGURATION.md](CONFIGURATION.md).

Run every command as root (`sudo`) unless stated otherwise. Commands that
access the database should run as the service user so file ownership stays
consistent:

```bash
sudo -u astermon-hub /usr/local/bin/astermon-hub <command>
```

## Service management

```bash
sudo systemctl status astermon-hub.service          # state, recent log lines
sudo systemctl start|stop|restart astermon-hub.service
sudo journalctl -u astermon-hub.service -f          # follow logs (stderr/journald)
sudo journalctl -u astermon-worker.service -n 100 --no-pager

sudo /usr/local/bin/astermon-hub status                            # version, paths, service, /healthz
sudo /usr/local/bin/astermon-hub status --json                     # machine-readable
sudo -u astermon-hub /usr/local/bin/astermon-hub doctor                    # config, permissions, DB, bind, Docker
curl -fsS http://127.0.0.1:8720/healthz     # liveness probe ("ok"/"degraded")
```

`astermon-hub.service` shuts down gracefully on `SIGTERM`: in-flight requests finish,
then the SQLite WAL is checkpointed. `systemctl stop` waits up to 30 seconds
(`TimeoutStopSec`). There is no configuration reload signal; restart the unit
after editing `/etc/astermon-hub/astermon-hub.toml` or `/etc/astermon-hub/astermon-hub.env`.

### Logs and rotation

Astermon logs to stderr, which journald captures. Tune retention in
`/etc/systemd/journald.conf` (`SystemMaxUse=`, `MaxRetentionSec=`) and reload
with `systemctl restart systemd-journald`. Increase log detail with
`ASTERMON_LOG_LEVEL=debug` (or `RUST_LOG=astermon=debug,tower_http=info`) in
`/etc/astermon-hub/astermon-hub.env`, then restart the service. Debug logs can include client
IPs and paths - do not leave them on permanently.

## Monitoring and alerting

Recommended minimum:

* HTTP probe `GET /healthz` from an internal monitoring host (expects `200 ok`;
  returns `503 degraded` when the database is unreachable).
* `systemctl is-active astermon-hub.service` and `astermon-worker.service` (when Docker is
  used).
* Disk space on `/var/lib/astermon-hub` (database, backups) and `/srv/astermon` (user data).
* Certificate/tunnel expiry (proxy side), not Astermon itself.

`astermon-hub status --json` exposes version, bind address, paths, service state and the
health probe result; `/api/system/info` and `/api/system/components` (admin
session required) expose host and component details for dashboards.

Watch these growth factors:

| Location | Grows with | Control |
| --- | --- | --- |
| `/srv/astermon/homes`, `shared` | user uploads | quotas (`ASTERMON_DEFAULT_QUOTA_BYTES`, per-user quotas), trash cleanup |
| `/srv/astermon/.trash` | deleted files not yet purged | empty trash in the UI |
| `/var/lib/astermon-hub/backups` | backups | schedule retention (UI), manual deletion via Backup Center/API |
| `astermon-hub.db` | users, sessions, jobs, audit logs | automatic retention: audit 90 days, finished jobs 30 days, login attempts 7 days |
| journald | service logs | journald limits |

## Backup

### Automated daily SQLite backup (`astermon-hub-backup.timer`)

`astermon-hub-backup.timer` runs `astermon-hub-backup.service` daily as `astermon-hub:astermon-hub`
with the same systemd sandboxing as `astermon-hub.service`. It executes:

```bash
sudo -u astermon-hub /usr/local/bin/astermon-hub backup-db --keep 14
```

What `astermon-hub backup-db` does:

1. Ensures `<data_dir>/backups` (`/var/lib/astermon-hub/backups`) exists with mode `0700`.
2. Creates a consistent online snapshot via SQLite `VACUUM INTO` (including committed WAL data) into a temporary file.
3. Verifies the snapshot with `PRAGMA integrity_check` before atomically renaming it to `astermon-hub-db-YYYYMMDD-HHMMSS.sqlite` (mode `0600`).
4. Retains the newest 14 backups (`--keep 14`) and removes older copies.

Check timer/service status:

```bash
sudo systemctl status astermon-hub-backup.timer
sudo systemctl list-timers astermon-hub-backup.timer
sudo journalctl -u astermon-hub-backup.service -n 50 --no-pager
```

### Offsite copy & encryption

`/var/lib/astermon-hub/backups` holds local snapshots only (owned by `astermon-hub:astermon-hub`, mode `0700`).

To encrypt automated backups on disk before copying them off-host, set `ASTERMON_BACKUP_AGE_RECIPIENT` to an [`age`](https://age-encryption.org) public key in `/etc/astermon-hub/astermon-hub.env` (mode `0600`, `root:astermon-hub`):

```bash
# /etc/astermon-hub/astermon-hub.env
ASTERMON_BACKUP_AGE_RECIPIENT=age1examplepublickey...
```

When `ASTERMON_BACKUP_AGE_RECIPIENT` is set and `age` is installed, `astermon-hub-backup.service` encrypts each snapshot to `astermon-hub-db-YYYYMMDD-HHMMSS.sqlite.age` (mode `0600`), removes the unencrypted `.sqlite` file, and retains the newest 14 `.sqlite.age` files. If `age` is missing or encryption fails, the unit logs an error, preserves the plaintext `.sqlite` backup, and exits non-zero. Keep the corresponding `age` private key off-host.

Manual verification of encrypted backup success and failure paths:

```bash
# Success path (with valid recipient in /etc/astermon-hub/astermon-hub.env)
sudo systemctl start astermon-hub-backup.service
sudo ls -la /var/lib/astermon-hub/backups/*.sqlite.age

# Failure path (temporarily set an invalid recipient in /etc/astermon-hub/astermon-hub.env)
# astermon-hub-backup.service must fail (non-zero exit), log an error, and keep the .sqlite file:
sudo systemctl start astermon-hub-backup.service || sudo journalctl -u astermon-hub-backup.service -n 20 --no-pager
sudo ls -la /var/lib/astermon-hub/backups/*.sqlite
```

If you encrypt during offsite transfer instead (or include `/etc/astermon-hub/astermon-hub.toml` and `/var/lib/astermon-hub/secret.key`):

```bash
# Encrypt a bundle with age before uploading offsite
tar -cf - -C /var/lib/astermon-hub backups secret.key -C /etc/astermon-hub astermon-hub.toml \
  | age -r age1examplepublickey... -o "/tmp/astermon-offsite-$(date +%Y%m%d).tar.age"

# Alternative: symmetric or recipient-key GPG encryption
tar -cf - -C /var/lib/astermon-hub backups secret.key -C /etc/astermon-hub astermon-hub.toml \
  | gpg --symmetric --cipher-algo AES256 -o "/tmp/astermon-offsite-$(date +%Y%m%d).tar.gpg"

# Example: pull encrypted offsite copy with rsync over SSH from a backup host
rsync -a --chmod=F600 backup-source:/var/lib/astermon-hub/backups/ /srv/offsite/astermon/db/
```

> **Sensitive material:** `astermon-hub.db` and `secret.key` contain account credentials,
> session state, and encrypted configuration. Always encrypt offsite backups at rest
> and restrict access. Losing `secret.key` invalidates sessions and makes encrypted
> secrets unrecoverable.

### Manual SQLite safety (when the built-in backup is unavailable)

Never copy a live `astermon-hub.db` while the service is running: SQLite WAL means
`astermon-hub.db` alone may be missing committed transactions. Safe options:

```bash
# preferred: online consistent snapshot (SQLite >= 3.27)
sudo -u astermon-hub sqlite3 /var/lib/astermon-hub/astermon-hub.db \
  ".backup '/var/lib/astermon-hub/backups/manual-$(date +%Y%m%d-%H%M%S).db'"

# alternative: stop the service, then copy the database and sidecar files
sudo systemctl stop astermon-hub.service
sudo cp -a /var/lib/astermon-hub/astermon-hub.db{,,-wal,-shm} /path/to/backup/dir/ 2>/dev/null || true
sudo systemctl start astermon-hub.service
```

Also back up `/etc/astermon-hub/` and `/var/lib/astermon-hub/secret.key` (copying the WAL
sidecars while the service is stopped is important; `cp` errors for missing
`-shm` files are expected).

## Restore

Astermon restore is deliberately offline and conservative:

1. It **refuses to run while `astermon-hub.service` is active**.
2. It extracts the database from the archive, runs `PRAGMA integrity_check` and
   rejects a corrupt/foreign snapshot.
3. It keeps a **pre-restore copy** of the current database under
   `/var/lib/astermon-hub/backups/pre-restore-<timestamp>/`.
4. It replaces the live database atomically (same directory rename) and prints
   a JSON summary (`restored`, `database`, `preRestoreBackup`, `integrity`).

Procedure:

```bash
# 1. Choose and verify the archive
sudo -u astermon-hub /usr/local/bin/astermon-hub restore --from /var/lib/astermon-hub/backups/astermon-20261110-030000-db-config.tar.gz --dry-run

# 2. Stop the service (restore refuses to run while it is active)
sudo systemctl stop astermon-hub.service

# 3. Restore the database
sudo -u astermon-hub /usr/local/bin/astermon-hub restore --from /var/lib/astermon-hub/backups/astermon-20261110-030000-db-config.tar.gz --yes

# 4. Restore configuration/secret material if needed (from the same archive or
#    your config backup); ensure ownership root:astermon-hub 0640 for astermon-hub.toml and
#    astermon-hub:astermon-hub 0600 for secret.key, then:

# 5. Start and verify
sudo systemctl start astermon-hub.service
sudo /usr/local/bin/astermon-hub status
sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
# sign in through the browser and check audit logs / files
```

**App Center runtimes.** A restored database can be older than runtimes
installed since the backup. Their files stay in `/var/lib/astermon-hub/packages`, and
a terminal keeps running them. When Astermon starts, and after every catalog
check, App Center records such versions again if their install marker
(`.astermon-install.json`) names exactly the archives the signed catalog lists for
this server and their version checks pass where they are. The version the
`current` link points to becomes the default again. These show as installed
by "App Center (recovered)", with a `package.recover` entry in Activity Logs.
Anything else is left alone and logged as a warning: a version no longer in
the catalog, one that does not match it, or a GitHub import. Remove those with
`sudo -u astermon-hub rm -rf /var/lib/astermon-hub/packages/runtimes/<id>/<version>`, along
with any of their links in `/var/lib/astermon-hub/packages/bin`.

### Restoring user files from an archive

`astermon restore` replaces the **database** only. A `users`-scope archive also
contains the raw user files, stored as `users/homes/<username>/...` and
`users/shared/<name>/...`, and Mail's messages as `users/mail/...`. They must
be extracted into the configured `storage_dir` subdirectories (Mail's into
`<data_dir>/mail`, by default `/var/lib/astermon-hub/mail`) - never into `/`.

With the default `storage_dir = /srv/astermon`:

```bash
archive=/var/lib/astermon-hub/backups/astermon-...-db-config-users.tar.gz
sudo systemctl stop astermon-hub.service        # do not extract while the server runs

# 1. Inspect the archive (no writes).
tar -tzf "$archive" | head -n 30

# 2. Test on an isolated copy first: extract to a scratch directory and compare.
scratch=$(mktemp -d)
mkdir -p "$scratch/homes" "$scratch/shared"
tar -xzf "$archive" -C "$scratch/homes" --strip-components=2 users/homes
tar -xzf "$archive" -C "$scratch/shared" --strip-components=2 users/shared
diff -r "$scratch/homes/<username>" /srv/astermon/homes/<username> | head

# 3. Extract into storage_dir (NOT into /).
sudo tar -xzf "$archive" -C /srv/astermon/homes --strip-components=2 users/homes
sudo tar -xzf "$archive" -C /srv/astermon/shared --strip-components=2 users/shared
sudo install -d -o astermon-hub -g astermon-hub -m 0700 /var/lib/astermon-hub/mail
sudo tar -xzf "$archive" -C /var/lib/astermon-hub/mail --strip-components=2 users/mail
sudo chown -R astermon-hub:astermon-hub /srv/astermon/homes /srv/astermon/shared /var/lib/astermon-hub/mail
# Per-user homes stay private; shared folders follow their share policy.
sudo chmod 0700 /srv/astermon/homes/*

# 4. Start and verify.
sudo systemctl start astermon-hub.service
sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
```

`--strip-components=2 users/homes` removes the `users/homes/` prefix, so each
home is restored under its username; the same applies to `users/shared`.
Never use `-C / --strip-components=2 users/` - that extracts every home and
shared folder directly into the filesystem root. If `storage_dir` is custom
(see [CONFIGURATION.md](CONFIGURATION.md)), substitute it above. Always try the
scratch extraction on an isolated copy before touching live data.

### Full disaster recovery (lost host)

On a fresh host, in this order:

1. Install the **same or newer** Astermon version (`install.sh --version X.Y.Z`).
2. Stop the service.
3. Restore `/etc/astermon-hub/` (config + env), `/var/lib/astermon-hub/secret.key` and the
   database (`astermon restore --from … --yes`).
4. Restore user files into `storage_dir/homes` and `storage_dir/shared` with
   the commands in
   [Restoring user files from an archive](#restoring-user-files-from-an-archive)
   (never extract `users/` into `/`). Match ownership: `astermon-hub:astermon-hub`; per-user
   homes are `0700`.
5. `sudo systemctl start astermon-hub.service && sudo -u astermon-hub /usr/local/bin/astermon-hub doctor`.

Without `secret.key`, sessions and encrypted app secrets cannot be recovered;
everything else still works.

## Updates

Astermon looks for a newer release on GitHub 90 seconds after it starts and
then every 6 hours. When it finds one it tells every administrator once, in
Notification Center. **Control Panel → Update** shows this version, the new
one and its notes, and **Update now** installs it: Astermon asks the root
terminal helper (`astermon-terminal.service`) to run `astermon-hub update --version
<new>` as root, the same as path 2 below (checksums, database backup,
binary swap, restart, health check, rollback when unhealthy). Astermon restarts
on the way. The helper keeps the run, so the new Astermon reads how it ended
and tells the administrators. The page then offers **Reload**. Without the
helper the page shows the command to run instead. After an update the
helper itself still runs the old version until it restarts; the page
offers **Restart helper**, which closes open root shells. Audited as
`system.update`, `system.update.finish` and
`system.terminal_helper.restart`.

Two supported update paths from a shell, both checksum-verified:

### 1. Installer (recommended for most deployments)

```bash
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh \
  | sudo sh
```

Re-running the installer replaces the binary and units, keeps `/etc/astermon-hub`,
`/var/lib/astermon-hub` and `/srv/astermon`, restarts the service and verifies `/healthz`.
Choose an exact version with `--version X.Y.Z`. Preview with `--dry-run`.
To also verify the release's build provenance (GitHub CLI 2.49+):

```bash
curl -fsSL https://github.com/willtanoe/astermon/releases/latest/download/install.sh \
  | sudo sh -s -- --verify-attestation
```

### 2. `astermon-hub update` (CLI)

```bash
sudo /usr/local/bin/astermon-hub update --check          # JSON: current, available, updateAvailable, releaseUrl
sudo /usr/local/bin/astermon-hub update                  # update to the latest release
sudo /usr/local/bin/astermon-hub update --version 0.1.0  # update/install a specific release
```

What `astermon-hub update` does:

1. Resolves the target release via the GitHub API (`--version` skips "latest").
2. Downloads `SHA256SUMS` and `astermon-hub-linux-<arch>` from
   `https://github.com/willtanoe/astermon/releases/download/v<version>/`.
3. Aborts on checksum mismatch; verifies the downloaded binary runs and reports
   the expected version.
4. Creates a database backup (`db` scope) **before** any migration can run.
5. Saves the previous binary as `/usr/local/bin/astermon-hub.rollback-<current>`.
6. Replaces the binary atomically and restarts `astermon-hub.service`, then
   `astermon-worker.service` if it is running (`systemctl try-restart`). The Docker
   helper runs the same binary; left on the old one it refuses Docker actions
   added since. Updates *from* releases before 0.9.1 run the old updater,
   which skips this step: restart the helper yourself with
   `sudo systemctl restart astermon-worker.service`. `astermon-hub doctor` warns when the
   helper runs a different version.
7. Polls `/healthz`; if the service does not become healthy, restores the
   previous binary and restarts again.
8. Reports the resulting database schema version. Database migrations are
   **forward-only**; the tool does not automatically roll the database back.

`astermon-hub update` must run as root (it writes `/usr/local/bin` and drives systemd).
`--check` is safe for unprivileged monitoring.

**Provenance:** `astermon-hub update` verifies the release `SHA256SUMS` (integrity) but
does not query Sigstore attestations yet. Verify provenance manually - the
installed binary is byte-identical to the published asset:

```bash
gh attestation verify /usr/local/bin/astermon-hub --repo willtanoe/astermon
# or, before updating, against the downloaded asset:
gh attestation verify astermon-hub-linux-x86_64 --repo willtanoe/astermon
```

(`gh` 2.49+ is required and must be authenticated with `gh auth login` or
`GH_TOKEN` for the attestation API; the installer's `--verify-attestation`
fails closed with the gh output if this is missing.)

The installer can enforce the same check with `--verify-attestation`; see
[DEPLOY-HUB.md](DEPLOY-HUB.md). An attestation proves
the binary was built by this repository's release workflow for a specific
commit - it does not prove the source was reviewed or that the build is
reproducible.

### Upgrade checklist

1. Read the release notes and `CHANGELOG.md` section for the target version.
2. Take a backup: `sudo -u astermon-hub /usr/local/bin/astermon-hub backup --scope db,config --note "pre-upgrade"`.
3. Ensure enough free space for the binary (a few tens of MiB) and the backup.
4. Run the installer or `astermon-hub update`; keep the terminal session open.
5. Verify: `sudo /usr/local/bin/astermon-hub status`, `sudo -u astermon-hub /usr/local/bin/astermon-hub doctor`, sign in, open a file,
   check `/healthz` and the service logs (`journalctl -u astermon-hub.service -n 100`).

## Rollback

> **Prefer fixing forward.** Rollback restores a database snapshot taken before
> the upgrade, so everything written after that backup (users, files, audit
> events, settings) is lost. If the new release is usable at all, install the
> next patch release instead.

An update has two independent parts: the **binary** and the **database schema**.
The binary can be replaced at any time, but migrations are **forward-only**: a
binary that does not know every migration recorded in the database refuses to
start. Keep the pre-upgrade database backup created by `astermon-hub update` (or your
own `astermon backup`) until the new release has proven healthy.

### Why a binary-only rollback usually fails after a schema change

Astermon applies and validates migrations at startup. A binary older than the
database schema exits with an error like:

```text
astermon: database migration failed: migration 4 was previously applied but is missing in the resolved migrations
```

(reproduced with the published v0.1.8 binary against a schema-v4 database).
The service stays down until a new-enough binary is installed **or** the old
database is restored. The saved binaries (`/usr/local/lib/astermon-hub/astermon-<version>`
from the installer, `/usr/local/bin/astermon-hub.rollback-<version>` from `astermon-hub update`)
are only directly reusable when the older binary understands the *current*
schema. Check `astermon-hub doctor` (`schema vN`) and the target release's migration
list before swapping the binary.

### Rollback procedure

1. Stop the service: `sudo systemctl stop astermon-hub.service`.
2. Preserve evidence before changing anything:

   ```bash
   sudo journalctl -u astermon-hub.service --since '1 hour ago' > /tmp/astermon-failed.log
   sudo cp -a /usr/local/bin/astermon-hub /usr/local/bin/astermon-hub.failed-$(date +%Y%m%d)
   sudo -u astermon-hub sqlite3 /var/lib/astermon-hub/astermon-hub.db \
     ".backup '/var/lib/astermon-hub/backups/pre-rollback-$(date +%Y%m%d-%H%M%S).db'"
   ```

3. **Schema-compatible rollback** (the old binary understands the current
   schema - typically only between patch releases that added no migration):
   install the saved binary and start the service:

   ```bash
   sudo install -m 0755 /usr/local/lib/astermon-hub/astermon-<previous-version> /usr/local/bin/astermon-hub
   sudo systemctl start astermon-hub.service
   sudo /usr/local/bin/astermon-hub status && sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
   ```

4. **Schema rollback** (the old binary predates a migration): restore the
   database **first**, then install the old binary, then start:

   ```bash
   # Restore the pre-upgrade archive (stop the service first; astermon restore
   # refuses to run while it is active).
   sudo -u astermon-hub /usr/local/bin/astermon-hub restore --from /var/lib/astermon-hub/backups/<pre-upgrade-backup>.tar.gz --yes
   sudo install -m 0755 /usr/local/lib/astermon-hub/astermon-<previous-version> /usr/local/bin/astermon-hub
   sudo systemctl start astermon-hub.service
   sudo /usr/local/bin/astermon-hub status && sudo -u astermon-hub /usr/local/bin/astermon-hub doctor
   ```

5. Verify: sign in, open a file, check Activity Logs and `/healthz`.

### Access-control caveat when rolling back below 0.2.0

0.2.0 introduced NAS-style **user groups** and the enforced access policy
(migration `0004_groups.sql`, schema v4). A pre-0.2.0 binary does **not**
evaluate group folder/app rules at all; it falls back to the legacy
`share_members` ACL and owner rules. Rolling back to 0.1.x therefore **widens
access** for every account whose access came from a group grant and silently
ignores explicit group denies. After such a rollback:

* review Control Panel → Users & Groups and the affected shared folders with an
  administrator;
* have users sign out and back in (sessions are revalidated against the running
  server);
* temporarily disable accounts that relied on group grants;
* return to 0.2.0+ as soon as possible.

Keep the failed-version logs and the preserved database copy for the issue
report.

## User and session operations

```bash
sudo -u astermon-hub /usr/local/bin/astermon-hub user list
sudo -u astermon-hub /usr/local/bin/astermon-hub user create-admin <name> --password-stdin [--display-name NAME] [--quota-bytes N]
sudo -u astermon-hub /usr/local/bin/astermon-hub user reset-password <name> --password-stdin   # revokes that user's sessions
sudo -u astermon-hub /usr/local/bin/astermon-hub setup-token                                   # one-shot web setup token, 60 min
```

## App Center on the shell PATH

```bash
astermon packages path status        # login shells, sudo and services: what runs the defaults?
sudo /usr/local/bin/astermon-hub packages path sync     # apply packages_shell_path and packages_system_wide
sudo /usr/local/bin/astermon-hub packages path links    # re-link /usr/local/bin now (the watcher does this)
```

`sync` writes the profile script only when it is Astermon's own (a file someone
else wrote is never replaced or removed), and sets the permissions that let
other users run the installed runtimes. The installer and `astermon-hub update` run it.
New login shells pick it up; an open shell can run
`. /etc/profile.d/astermon-packages.sh`.

With `packages_system_wide = true`, `sync` also installs and starts
`astermon-packages-links.path`: a root systemd path unit that watches
`<data_dir>/packages/bin` and runs `astermon packages path links` after every
change (install, *Make default*, *Use the system version*, uninstall). It
links only the commands of official packages (`php`, `node`, `npm`, `npx`,
`corepack`, `go`, `gofmt`, `python3`, `pip3`, `python3.N`, `pip3.N`) into
`/usr/local/bin`; nothing else there is touched. A command installed by hand
under that name is renamed to `.astermon-displaced.<name>` and renamed back when
Astermon stops providing it. Turning the setting off and running `sync` again
removes the links and the units and puts everything back; so does the
uninstaller. Check with `systemctl status astermon-hub-packages-links.path` and
`journalctl -u astermon-packages-links.service`.

* Passwords must be at least 10 characters. Use `--password-stdin` (or the
  interactive prompt) instead of `--password`, which is visible in process
  lists. `ASTERMON_PASSWORD` is honoured for automation but must not be used in
  shared environments.
* Resetting a password revokes existing sessions for that user.
* Prefer disabling/deleting accounts in the Control Panel over manual SQL.
* Audit history is available in the Activity Logs app and
  `GET /api/logs`; exports are provided by `GET /api/logs/export`.

## Secrets and key rotation

`/var/lib/astermon-hub/secret.key` (0600) is the master key for CSRF derivation and
application-secret encryption. Rotating it invalidates all sessions and makes
existing encrypted app secrets unreadable. Procedure if rotation is required:

1. Back up the database and config, and take note of managed app secrets.
2. Stop the service, move `secret.key` aside, start the service (a new key is
   generated on startup).
3. Re-enter affected application secrets in the UI and re-deploy those apps.
4. Delete the old key file securely once verified.

## Housekeeping calendar

| Frequency | Task |
| --- | --- |
| Daily (automatic) | scheduled backups, session/audit/job retention pruning |
| Weekly | check disk usage, review audit log for unexpected admin actions, confirm off-site backups are landing |
| Monthly | apply OS + Astermon updates, review accounts/quotas, empty trash if large |
| Quarterly | restore-test a backup on a scratch host, review `astermon-hub doctor` output, review Docker applications |

## Runbook index

| Scenario | Section |
| --- | --- |
| Service not starting | [Troubleshooting](#troubleshooting) |
| Restore after accidental deletion | [Restore](#restore) |
| Upgrade / downgrade | [Updates](#updates), [Rollback](#rollback) |
| Disk full | [Monitoring and alerting](#monitoring-and-alerting), then free space and run `astermon-hub doctor` |
| Compromised admin account | [User and session operations](#user-and-session-operations), rotate passwords/keys, review audit logs, see [SECURITY.md](../SECURITY.md) |

## Troubleshooting

| Symptom | Checks |
| --- | --- |
| Service fails to start | `journalctl -u astermon-hub.service -n 100`; TOML syntax/unknown keys; directory ownership; port conflicts (`ss -ltnp \| grep 8720`) |
| `/healthz` returns `degraded` | Database path/permissions or disk full; run `astermon-hub doctor`; check `journalctl` for SQLite errors |
| `GET /api/hub/health` shows `rollupsPaused: true` | Free disk on `data_dir` dropped below 500 MiB; free disk space so `node_metric_rollups` writes resume |
| Hub or node update status needed | Open `#/hub` for Hub process health, release status, and manual upgrade command; open `#/fleet?tab=updates` or `#/nodes/:id/monitor` for node agent updates |
| Web UI loads but API calls fail | Proxy path rules, `/api` routing, CSP/CORS misconfiguration; check browser console and proxy logs |
| SSE (live monitor/jobs) frozen | Proxy buffering (`proxy_buffering off`, `X-Accel-Buffering: no`, Caddy `flush_interval -1`) |
| Login blocked | Rate limiting or per-account lockout (15 min after repeated failures); check `login_attempts`, wait or reset the password |
| Uploads rejected (413) | Proxy body limit vs `ASTERMON_MAX_UPLOAD_BYTES`; Cloudflare plan limits |
| Docker apps unavailable | `systemctl status astermon-worker`, `/var/run/docker.sock`, `astermon-worker` in `docker` group, `docker_enabled=true`, restart worker |
| SQLite `database is locked` | Data dir on NFS/SMB (unsupported) or an external process holding the DB; move to local storage |
| High memory | Large file operations + many jobs; lower `ASTERMON_JOB_CONCURRENCY`, check systemd `MemoryMax`, inspect `/api/system/info` |

For security incidents see [SECURITY.md](../SECURITY.md); for bugs, open an
issue with version (`astermon-hub version`), `astermon-hub doctor` output and relevant journal
lines (remove secrets and personal paths first).

## Attention Thresholds

The hub Attention Engine (`src/ops/attention.rs`) defines the single source of truth for severity thresholds and exposes them in `GET /api/ops/fleet/summaries` (`thresholds`) for Resource Monitor gauges:

* **Disk mounts:** `>= 80%` used raises Warning; `>= 90%` raises Critical. The `< 2 GiB` free-space Warning floor applies only to non-boot mounts (`/boot` and `/boot/efi` excluded) whose total size is at least `20 GiB`.
* **Inodes:** `>= 80%` Warning, `>= 90%` Critical.
* **Memory:** `>= 85%` Warning, `>= 95%` Critical.
* **Swap:** `>= 50%` used Warning; `>= 1 MiB/s` combined swap in/out (5-minute average) Critical.
* **CPU:** `>= 85%` (5-minute average) Warning, `>= 95%` Critical.
* **Load per core:** `>= 1.0x` Warning, `>= 2.0x` Critical.
* **Node heartbeat:** `> 45s` `stale` (Warning), `> 90s` `offline` (Critical).
