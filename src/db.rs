//! Database bootstrap and small shared helpers.

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
    Connection, Row, SqliteConnection, SqlitePool,
};

use crate::{
    config::Config,
    error::{AppError, AppResult},
};

/// Migration set compiled into the binary.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Current Unix epoch in milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Current Unix epoch in seconds.
pub fn now_secs() -> i64 {
    now_ms() / 1000
}

/// Open (and migrate) the database used by the server and CLI.
pub async fn init(cfg: &Config) -> AppResult<SqlitePool> {
    cfg.ensure_dirs().map_err(|e| {
        crate::error::AppError::internal(format!("cannot create data directories: {e}"))
    })?;
    let pool = connect(&cfg.db_path(), cfg.db_max_connections).await?;
    Ok(pool)
}

/// Connect to a SQLite database at `path`, creating it when missing, and apply
/// pending migrations. WAL is used because the database sits on local storage.
pub async fn connect(path: &Path, max_connections: u32) -> AppResult<SqlitePool> {
    connect_with(path, max_connections, &MIGRATOR).await
}

/// [`connect`], applying `migrator`'s migrations (another program's
/// database, such as AI Agent's `agent.db`).
pub async fn connect_with(
    path: &Path,
    max_connections: u32,
    migrator: &sqlx::migrate::Migrator,
) -> AppResult<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(10))
        .foreign_keys(true)
        .pragma("temp_store", "MEMORY")
        .pragma("wal_autocheckpoint", "1000");

    let pool = SqlitePoolOptions::new()
        .max_connections(max_connections.max(1))
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(opts)
        .await
        .map_err(|e| {
            crate::error::AppError::internal(format!(
                "cannot open database {}: {e}",
                path.display()
            ))
        })?;

    migrator
        .run(&pool)
        .await
        .map_err(|e| crate::error::AppError::internal(format!("database migration failed: {e}")))?;
    Ok(pool)
}

/// Exclusive lock on `<data_dir>/astermon.lock` held by a running server.
///
/// Offline maintenance (`astermon restore`) must never replace the database under
/// a live server. Checking `systemctl is-active astermon-hub.service` is not enough:
/// it misses servers started manually or in containers and blocks restores of
/// unrelated data directories. The OS releases the lock automatically when the
/// process exits (including crashes), so it can never go stale.
#[derive(Debug)]
pub struct InstanceLock {
    _file: std::fs::File,
    path: PathBuf,
}

impl InstanceLock {
    pub fn path(cfg: &Config) -> PathBuf {
        cfg.data_dir.join("astermon.lock")
    }

    /// Acquire the lock without blocking. `Ok(None)` means another process
    /// (normally a running server) holds it.
    pub fn try_acquire(cfg: &Config) -> std::io::Result<Option<Self>> {
        let path = Self::path(cfg);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file, path })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }

    pub fn lock_path(&self) -> &Path {
        &self.path
    }
}

/// Read a setting from the `settings` table.
pub async fn get_setting(pool: &SqlitePool, key: &str) -> Option<String> {
    sqlx::query("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|row| row.get::<String, _>("value"))
}

/// Write a setting (insert or update).
pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(now_ms())
    .execute(pool)
    .await?;
    Ok(())
}

/// True when at least one active admin account exists. The setup endpoints are
/// only available while this is false.
pub async fn has_admin(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = 1")
        .fetch_one(pool)
        .await
        .unwrap_or(0)
        > 0
}

/// Total number of users (any role), used to gate first-run setup.
pub async fn user_count(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await
        .unwrap_or(0)
}

/// Force a WAL checkpoint; used before consistent backups and on shutdown.
pub async fn checkpoint(pool: &SqlitePool) -> AppResult<()> {
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await?;
    Ok(())
}

/// Delete old rows from high-volume tables (retention policy).
pub async fn prune_old_rows(
    pool: &SqlitePool,
    audit_retention_days: i64,
    jobs_retention_days: i64,
) -> AppResult<()> {
    let now = now_ms();
    let audit_cutoff = now - audit_retention_days.max(1) * 86_400_000;
    let jobs_cutoff = now - jobs_retention_days.max(1) * 86_400_000;
    sqlx::query("DELETE FROM audit_logs WHERE created_at < ?")
        .bind(audit_cutoff)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM jobs WHERE finished_at IS NOT NULL AND finished_at < ?")
        .bind(jobs_cutoff)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM login_attempts WHERE created_at < ?")
        .bind(now - 7 * 86_400_000)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE expires_at < ? OR revoked_at IS NOT NULL")
        .bind(now)
        .execute(pool)
        .await?;
    Ok(())
}

/// Migration version currently applied (for update/rollback compatibility checks).
pub async fn schema_version(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0)
}

/// Schema version recorded in the existing database at `path`, read
/// *without* running this binary's migrations.
///
/// `astermon-hub update` runs as the previous binary: after the new service starts,
/// the database may carry migrations this binary does not know, and opening
/// it with [`connect`] would fail ("migration N was previously applied but is
/// missing") although the update succeeded.
pub async fn recorded_schema_version(path: &Path) -> AppResult<i64> {
    use sqlx::{ConnectOptions, Connection};
    let mut conn = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(10))
        .connect()
        .await
        .map_err(|e| {
            crate::error::AppError::internal(format!(
                "cannot open database {}: {e}",
                path.display()
            ))
        })?;
    let version = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1",
    )
    .fetch_one(&mut conn)
    .await?;
    let _ = conn.close().await;
    Ok(version)
}

/// Highest migration version compiled into this binary.
pub fn embedded_schema_version() -> i64 {
    MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0)
}

/// Create an online SQLite backup via `VACUUM INTO`, verify it with
/// `PRAGMA integrity_check`, restrict directory/file permissions (`0700`/`0600`),
/// and retain at most `keep` newest `astermon-hub-db-*.sqlite` files.
pub async fn backup_database(db_path: &Path, backup_dir: &Path, keep: usize) -> AppResult<PathBuf> {
    if !db_path.exists() {
        return Err(AppError::NotFound("database file does not exist"));
    }
    std::fs::create_dir_all(backup_dir)
        .map_err(|e| AppError::internal(format!("cannot create backup dir: {e}")))?;
    std::fs::set_permissions(backup_dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| AppError::internal(format!("cannot set backup dir permissions: {e}")))?;

    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(false)
        .busy_timeout(Duration::from_secs(10));
    let mut conn = SqliteConnection::connect_with(&opts).await.map_err(|e| {
        AppError::internal(format!("cannot open database {}: {e}", db_path.display()))
    })?;

    let stamp: String = sqlx::query_scalar("SELECT strftime('%Y%m%d-%H%M%S', 'now')")
        .fetch_one(&mut conn)
        .await
        .map_err(|e| AppError::internal(format!("cannot read backup timestamp: {e}")))?;

    let mut final_path = backup_dir.join(format!("astermon-hub-db-{stamp}.sqlite"));
    let mut seq = 1u32;
    while final_path.exists() {
        final_path = backup_dir.join(format!("astermon-hub-db-{stamp}-{seq}.sqlite"));
        seq += 1;
    }
    let tmp_path = backup_dir.join(format!(
        ".{}.tmp",
        final_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("astermon-db.sqlite")
    ));
    let _ = std::fs::remove_file(&tmp_path);

    let tmp_str = tmp_path
        .to_str()
        .ok_or_else(|| AppError::internal("backup path is not valid UTF-8"))?;
    if let Err(e) = sqlx::query("VACUUM INTO ?")
        .bind(tmp_str)
        .execute(&mut conn)
        .await
    {
        let _ = std::fs::remove_file(&tmp_path);
        let _ = conn.close().await;
        return Err(AppError::internal(format!("VACUUM INTO failed: {e}")));
    }
    let _ = conn.close().await;

    let verify_opts = SqliteConnectOptions::new()
        .filename(&tmp_path)
        .read_only(true)
        .create_if_missing(false);
    let mut verify_conn = match SqliteConnection::connect_with(&verify_opts).await {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::internal(format!(
                "cannot open backup for integrity check: {e}"
            )));
        }
    };
    let rows: Vec<String> = match sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut verify_conn)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = verify_conn.close().await;
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::internal(format!("integrity check failed: {e}")));
        }
    };
    let _ = verify_conn.close().await;
    if rows.as_slice() != ["ok"] {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AppError::internal(format!(
            "backup integrity check failed: {}",
            rows.join("; ")
        )));
    }

    std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| AppError::internal(format!("cannot set backup file permissions: {e}")))?;
    std::fs::rename(&tmp_path, &final_path)
        .map_err(|e| AppError::internal(format!("cannot finalize backup file: {e}")))?;

    if keep > 0 {
        let mut backups: Vec<PathBuf> = std::fs::read_dir(backup_dir)
            .map_err(|e| AppError::internal(format!("cannot list backup dir: {e}")))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("astermon-hub-db-") && n.ends_with(".sqlite"))
            })
            .collect();
        backups.sort_by_key(|p| {
            let modified = std::fs::metadata(p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (modified, p.clone())
        });
        while backups.len() > keep {
            let oldest = backups.remove(0);
            let _ = std::fs::remove_file(oldest);
        }
    }

    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn recorded_schema_version_reads_newer_databases_without_migrating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("newer.db");
        let pool = connect(&path, 2).await.unwrap();
        // Simulate a newer binary that applied a migration this one lacks.
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, installed_on, success, checksum, execution_time)
             VALUES (9999, 'future', CURRENT_TIMESTAMP, 1, x'00', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
        let error = connect(&path, 1).await.unwrap_err().to_string();
        assert!(error.contains("previously applied"), "{error}");
        assert_eq!(recorded_schema_version(&path).await.unwrap(), 9999);
    }

    #[tokio::test]
    async fn migrations_apply_and_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let pool = connect(&path, 4).await.unwrap();
        assert_eq!(schema_version(&pool).await, embedded_schema_version());
        // Reconnecting must not fail.
        let pool2 = connect(&path, 2).await.unwrap();
        assert_eq!(schema_version(&pool2).await, embedded_schema_version());
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
                .fetch_all(&pool)
                .await
                .unwrap();
        for expected in [
            "users",
            "sessions",
            "audit_logs",
            "jobs",
            "apps",
            "backups",
            "shares",
            "trash",
        ] {
            assert!(
                tables.iter().any(|t| t == expected),
                "missing table {expected}"
            );
        }
    }

    #[tokio::test]
    async fn settings_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("t.db"), 2).await.unwrap();
        assert!(get_setting(&pool, "missing").await.is_none());
        set_setting(&pool, "k", "v1").await.unwrap();
        set_setting(&pool, "k", "v2").await.unwrap();
        assert_eq!(get_setting(&pool, "k").await.unwrap(), "v2");
    }

    #[tokio::test]
    async fn admins_detected() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("t.db"), 2).await.unwrap();
        assert!(!has_admin(&pool).await);
        assert_eq!(user_count(&pool).await, 0);
        sqlx::query(
            "INSERT INTO users (username, password_hash, role, created_at, updated_at) VALUES ('a','x','admin',1,1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(has_admin(&pool).await);
        assert_eq!(user_count(&pool).await, 1);
    }

    #[tokio::test]
    async fn backup_creates_0700_dir_verifies_integrity_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("astermon-hub.db");
        let backup_dir = dir.path().join("backups");
        let pool = connect(&db_path, 2).await.unwrap();
        set_setting(&pool, "backup_probe", "ok").await.unwrap();

        let first = backup_database(&db_path, &backup_dir, 2).await.unwrap();
        let second = backup_database(&db_path, &backup_dir, 2).await.unwrap();
        let third = backup_database(&db_path, &backup_dir, 2).await.unwrap();
        assert!(!first.exists(), "oldest backup should be rotated out");
        assert!(second.exists());
        assert!(third.exists());

        let dir_mode = std::fs::metadata(&backup_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        let file_mode = std::fs::metadata(&third).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);

        let restored = connect(&third, 1).await.unwrap();
        assert_eq!(get_setting(&restored, "backup_probe").await.unwrap(), "ok");
    }
}
