//! Append-only hash-chained `ops_audit` ledger, query filters, and chain verification.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex;

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        envelope::jcs,
        rbac::{evaluate_node_permission, has_any_ops_permission, OpsPerm},
        redact::redact_str,
    },
};

pub const GENESIS_HASH: &str = "GENESIS";

fn append_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Debug, Clone)]
pub struct NewAuditEntry<'a> {
    pub user_id: Option<i64>,
    pub run_id: Option<&'a str>,
    pub node_id: Option<&'a str>,
    pub tool: Option<&'a str>,
    pub action_hash: Option<&'a str>,
    pub approval_id: Option<&'a str>,
    pub event_type: &'a str,
    pub status: &'a str,
    pub summary: &'a str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRecord {
    pub seq: i64,
    pub ts: i64,
    pub user_id: Option<i64>,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub tool: Option<String>,
    pub action_hash: Option<String>,
    pub approval_id: Option<String>,
    pub event_type: String,
    pub status: String,
    pub summary: String,
    pub prev_hash: String,
    pub hash: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuditQuery {
    pub node_id: Option<String>,
    pub tool: Option<String>,
    pub event_type: Option<String>,
    pub run_id: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditVerifyResult {
    pub valid: bool,
    pub checked_rows: usize,
    pub first_broken_seq: Option<i64>,
    pub reason: Option<String>,
    pub latest_hash: Option<String>,
}

const AUDIT_STATUS_SETTING: &str = "ops.audit.last_verification";
const AUDIT_ANCHOR_TS_SETTING: &str = "ops.audit.last_anchor_at";
const ANCHOR_STALE_MS: i64 = 24 * 3600 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledAuditStatus {
    pub last_verified_at: i64,
    pub last_anchor_at: Option<i64>,
    pub anchor_stale: bool,
    pub result: AuditVerifyResult,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditAnchor {
    pub seq: i64,
    pub hash: String,
    pub ts: i64,
    pub hub_pubkey_b64: String,
    pub signature_b64: String,
}

pub async fn export_audit_anchor(
    db: &SqlitePool,
    hub_keys: &crate::ops::hub_keys::HubKeys,
) -> AppResult<AuditAnchor> {
    let row = sqlx::query("SELECT seq, hash FROM ops_audit ORDER BY seq DESC LIMIT 1")
        .fetch_optional(db)
        .await?;
    let (seq, hash) = match row {
        Some(r) => (r.get::<i64, _>("seq"), r.get::<String, _>("hash")),
        None => (0, GENESIS_HASH.to_string()),
    };
    let ts = now_ms();
    let msg = format!("astermon-audit-anchor:v1:{seq}:{hash}:{ts}");
    let signature_b64 = hub_keys.sign_b64(msg.as_bytes());
    let _ = crate::db::set_setting(db, AUDIT_ANCHOR_TS_SETTING, &ts.to_string()).await;
    Ok(AuditAnchor {
        seq,
        hash,
        ts,
        hub_pubkey_b64: hub_keys.pubkey_b64(),
        signature_b64,
    })
}

/// Ship a signed audit anchor to an external HTTP collector (`ASTERMON_AUDIT_ANCHOR_URL`).
/// Note: signing with `ops_hub.key` alone does not defend against Hub compromise; the external
/// collector or a separate-privilege append-only sink (`chattr +a` / remote WORM) is required
/// to detect full-Hub rollback or key forgery.
pub async fn ship_anchor_to_url(anchor: &AuditAnchor, url: &str) -> AppResult<()> {
    let body = serde_json::to_string(anchor)
        .map_err(|e| AppError::internal(format!("anchor serialize error: {e}")))?;
    let url_owned = url.to_string();
    tokio::task::spawn_blocking(move || {
        ureq::post(&url_owned)
            .header("Content-Type", "application/json")
            .send(&body)
            .map_err(|e| AppError::internal(format!("anchor ship failed: {e}")))?;
        Ok::<(), AppError>(())
    })
    .await
    .map_err(|e| AppError::internal(format!("anchor task join error: {e}")))?
}

/// Append a signed audit anchor JSON line to a local append-only file (`chattr +a`).
pub fn ship_anchor_to_file(anchor: &AuditAnchor, path: &std::path::Path) -> AppResult<()> {
    use std::io::Write;
    let line = serde_json::to_string(anchor)
        .map_err(|e| AppError::internal(format!("anchor serialize error: {e}")))?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| AppError::internal(format!("anchor file open failed: {e}")))?;
    writeln!(file, "{line}")
        .map_err(|e| AppError::internal(format!("anchor file write failed: {e}")))?;
    Ok(())
}

pub async fn verify_against_anchor(db: &SqlitePool, anchor: &AuditAnchor) -> AppResult<bool> {
    let chain = verify_audit_chain(db).await?;
    if !chain.valid {
        return Ok(false);
    }
    let row = sqlx::query("SELECT hash FROM ops_audit WHERE seq = ?")
        .bind(anchor.seq)
        .fetch_optional(db)
        .await?;
    match row {
        Some(r) => Ok(r.get::<String, _>("hash") == anchor.hash),
        None => Ok(anchor.seq == 0 && anchor.hash == GENESIS_HASH),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_audit_hash(
    prev_hash: &str,
    ts: i64,
    user_id: Option<i64>,
    run_id: Option<&str>,
    node_id: Option<&str>,
    tool: Option<&str>,
    action_hash: Option<&str>,
    approval_id: Option<&str>,
    event_type: &str,
    status: &str,
    summary: &str,
) -> String {
    let canonical = jcs(&json!({
        "prev_hash": prev_hash,
        "ts": ts,
        "user_id": user_id,
        "run_id": run_id,
        "node_id": node_id,
        "tool": tool,
        "action_hash": action_hash,
        "approval_id": approval_id,
        "event_type": event_type,
        "status": status,
        "summary": summary,
    }));
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

pub async fn append_audit(db: &SqlitePool, entry: NewAuditEntry<'_>) -> AppResult<i64> {
    let _guard = append_lock().lock().await;
    let mut tx = db.begin().await?;

    let prev_hash: String =
        sqlx::query_scalar("SELECT hash FROM ops_audit ORDER BY seq DESC LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or_else(|| GENESIS_HASH.to_string());

    let ts = now_ms();
    let clean_summary = redact_str(entry.summary);
    let hash = compute_audit_hash(
        &prev_hash,
        ts,
        entry.user_id,
        entry.run_id,
        entry.node_id,
        entry.tool,
        entry.action_hash,
        entry.approval_id,
        entry.event_type,
        entry.status,
        &clean_summary,
    );

    let res = sqlx::query(
        "INSERT INTO ops_audit
         (ts, user_id, run_id, node_id, tool, action_hash, approval_id, event_type, status, summary, prev_hash, hash)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ts)
    .bind(entry.user_id)
    .bind(entry.run_id)
    .bind(entry.node_id)
    .bind(entry.tool)
    .bind(entry.action_hash)
    .bind(entry.approval_id)
    .bind(entry.event_type)
    .bind(entry.status)
    .bind(&clean_summary)
    .bind(&prev_hash)
    .bind(&hash)
    .execute(&mut *tx)
    .await?;

    let seq = res.last_insert_rowid();
    tx.commit().await?;
    Ok(seq)
}

pub async fn query_audit(
    db: &SqlitePool,
    user: &AuthUser,
    filter: AuditQuery,
) -> AppResult<Vec<AuditRecord>> {
    if !has_any_ops_permission(db, user, OpsPerm::AuditRead).await? {
        return Err(AppError::Forbidden("missing ops.audit.read permission"));
    }

    let limit = filter.limit.unwrap_or(100).clamp(1, 500);
    let rows = sqlx::query(
        "SELECT seq, ts, user_id, run_id, node_id, tool, action_hash, approval_id,
                event_type, status, summary, prev_hash, hash
         FROM ops_audit
         WHERE (? IS NULL OR node_id = ?)
           AND (? IS NULL OR tool = ?)
           AND (? IS NULL OR event_type = ?)
           AND (? IS NULL OR run_id = ?)
         ORDER BY seq DESC
         LIMIT ?",
    )
    .bind(&filter.node_id)
    .bind(&filter.node_id)
    .bind(&filter.tool)
    .bind(&filter.tool)
    .bind(&filter.event_type)
    .bind(&filter.event_type)
    .bind(&filter.run_id)
    .bind(&filter.run_id)
    .bind(limit)
    .fetch_all(db)
    .await?;

    let mut out = Vec::new();
    for row in rows {
        let node_id: Option<String> = row.get("node_id");
        if let Some(ref nid) = node_id {
            if !evaluate_node_permission(db, user.id, user.is_admin(), nid, OpsPerm::AuditRead)
                .await?
                .allowed
            {
                continue;
            }
        }
        out.push(AuditRecord {
            seq: row.get("seq"),
            ts: row.get("ts"),
            user_id: row.get("user_id"),
            run_id: row.get("run_id"),
            node_id,
            tool: row.get("tool"),
            action_hash: row.get("action_hash"),
            approval_id: row.get("approval_id"),
            event_type: row.get("event_type"),
            status: row.get("status"),
            summary: row.get("summary"),
            prev_hash: row.get("prev_hash"),
            hash: row.get("hash"),
        });
    }
    Ok(out)
}

pub async fn verify_audit_chain(db: &SqlitePool) -> AppResult<AuditVerifyResult> {
    let rows = sqlx::query(
        "SELECT seq, ts, user_id, run_id, node_id, tool, action_hash, approval_id,
                event_type, status, summary, prev_hash, hash
         FROM ops_audit
         ORDER BY seq ASC",
    )
    .fetch_all(db)
    .await?;

    let mut expected_prev = GENESIS_HASH.to_string();
    let mut checked = 0usize;

    for row in rows {
        let seq: i64 = row.get("seq");
        let ts: i64 = row.get("ts");
        let user_id: Option<i64> = row.get("user_id");
        let run_id: Option<String> = row.get("run_id");
        let node_id: Option<String> = row.get("node_id");
        let tool: Option<String> = row.get("tool");
        let action_hash: Option<String> = row.get("action_hash");
        let approval_id: Option<String> = row.get("approval_id");
        let event_type: String = row.get("event_type");
        let status: String = row.get("status");
        let summary: String = row.get("summary");
        let prev_hash: String = row.get("prev_hash");
        let hash: String = row.get("hash");

        if prev_hash != expected_prev {
            return Ok(AuditVerifyResult {
                valid: false,
                checked_rows: checked,
                first_broken_seq: Some(seq),
                reason: Some(format!(
                    "prev_hash mismatch at seq {seq}: expected {expected_prev}, got {prev_hash}"
                )),
                latest_hash: Some(expected_prev),
            });
        }

        let recomputed = compute_audit_hash(
            &prev_hash,
            ts,
            user_id,
            run_id.as_deref(),
            node_id.as_deref(),
            tool.as_deref(),
            action_hash.as_deref(),
            approval_id.as_deref(),
            &event_type,
            &status,
            &summary,
        );
        if recomputed != hash {
            return Ok(AuditVerifyResult {
                valid: false,
                checked_rows: checked,
                first_broken_seq: Some(seq),
                reason: Some(format!("hash mismatch at seq {seq}")),
                latest_hash: Some(expected_prev),
            });
        }

        expected_prev = hash;
        checked += 1;
    }

    Ok(AuditVerifyResult {
        valid: true,
        checked_rows: checked,
        first_broken_seq: None,
        reason: None,
        latest_hash: (checked > 0).then_some(expected_prev),
    })
}

pub async fn load_scheduled_status(db: &SqlitePool) -> Option<ScheduledAuditStatus> {
    crate::db::get_setting(db, AUDIT_STATUS_SETTING)
        .await
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub async fn save_scheduled_status(
    db: &SqlitePool,
    result: AuditVerifyResult,
) -> AppResult<ScheduledAuditStatus> {
    let now = now_ms();
    let last_anchor_at = crate::db::get_setting(db, AUDIT_ANCHOR_TS_SETTING)
        .await
        .and_then(|s| s.parse::<i64>().ok());
    let anchor_stale = result.checked_rows > 0
        && last_anchor_at
            .map(|ts| now.saturating_sub(ts) > ANCHOR_STALE_MS)
            .unwrap_or(false);
    let status = ScheduledAuditStatus {
        last_verified_at: now,
        last_anchor_at,
        anchor_stale,
        result,
    };
    let raw = serde_json::to_string(&status)
        .map_err(|e| AppError::internal(format!("audit status serialize: {e}")))?;
    crate::db::set_setting(db, AUDIT_STATUS_SETTING, &raw).await?;
    Ok(status)
}

pub async fn run_scheduled_verification(
    db: &SqlitePool,
    alert_engine: Option<&crate::ops::alerts::AlertEngine>,
) -> AppResult<ScheduledAuditStatus> {
    let result = verify_audit_chain(db).await?;
    let status = save_scheduled_status(db, result.clone()).await?;
    if let Some(engine) = alert_engine {
        if !status.result.valid {
            let msg = format!(
                "Ops audit hash chain broken at seq {}: {}",
                status.result.first_broken_seq.unwrap_or(0),
                status.result.reason.as_deref().unwrap_or("hash mismatch")
            );
            let _ = engine
                .report_hub_alert("audit_chain", true, "critical", &msg)
                .await;
        } else {
            let _ = engine
                .report_hub_alert("audit_chain", false, "info", "Ops audit chain verified")
                .await;
        }
        if status.anchor_stale {
            let _ = engine
                .report_hub_alert(
                    "audit_anchor",
                    true,
                    "warning",
                    "External audit anchor is older than 24 hours",
                )
                .await;
        } else {
            let _ = engine
                .report_hub_alert("audit_anchor", false, "info", "Audit anchor is up to date")
                .await;
        }
    }
    Ok(status)
}

pub fn spawn_verifier(db: SqlitePool, alert_engine: crate::ops::alerts::AlertEngine) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(3600));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if let Err(e) = run_scheduled_verification(&db, Some(&alert_engine)).await {
                tracing::warn!(error = %e, "scheduled audit verification failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn audit_chain_is_append_only_and_detects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("audit.db"), 2)
            .await
            .unwrap();

        let s1 = append_audit(
            &pool,
            NewAuditEntry {
                user_id: Some(1),
                run_id: None,
                node_id: Some("node_a"),
                tool: Some("service_status"),
                action_hash: Some("h1"),
                approval_id: None,
                event_type: "tool_read",
                status: "ok",
                summary: "checked nginx",
            },
        )
        .await
        .unwrap();
        let s2 = append_audit(
            &pool,
            NewAuditEntry {
                user_id: Some(1),
                run_id: None,
                node_id: Some("node_a"),
                tool: Some("service_reload"),
                action_hash: Some("h2"),
                approval_id: Some("apr_1"),
                event_type: "tool_mutate",
                status: "ok",
                summary: "reloaded nginx",
            },
        )
        .await
        .unwrap();
        assert_eq!(s1, 1);
        assert_eq!(s2, 2);

        let res = verify_audit_chain(&pool).await.unwrap();
        assert!(res.valid);
        assert_eq!(res.checked_rows, 2);

        // Triggers block UPDATE and DELETE.
        assert!(
            sqlx::query("UPDATE ops_audit SET summary = 'tampered' WHERE seq = 1")
                .execute(&pool)
                .await
                .is_err()
        );
        assert!(sqlx::query("DELETE FROM ops_audit WHERE seq = 2")
            .execute(&pool)
            .await
            .is_err());

        // Appending a row with a forged prev_hash breaks chain verification. The
        // row's own hash is correctly computed over its (wrong) prev_hash, so
        // only the prev_hash comparison can detect the forgery.
        let forged_prev = "WRONG_PREV";
        let forged_hash = compute_audit_hash(
            forged_prev,
            123,
            None,
            None,
            None,
            None,
            None,
            None,
            "tool_read",
            "ok",
            "bad",
        );
        sqlx::query(
            "INSERT INTO ops_audit (ts, event_type, status, summary, prev_hash, hash)
             VALUES (123, 'tool_read', 'ok', 'bad', ?1, ?2)",
        )
        .bind(forged_prev)
        .bind(forged_hash)
        .execute(&pool)
        .await
        .unwrap();

        let broken = verify_audit_chain(&pool).await.unwrap();
        assert!(!broken.valid);
        assert_eq!(broken.first_broken_seq, Some(3));
    }

    #[tokio::test]
    async fn backup_restore_and_verify_chain_drill() {
        let dir = tempfile::tempdir().unwrap();
        let src_db = dir.path().join("src.db");
        let backup_db = dir.path().join("backup.db");
        let pool = crate::db::connect(&src_db, 2).await.unwrap();

        append_audit(
            &pool,
            NewAuditEntry {
                user_id: Some(1),
                run_id: None,
                node_id: Some("node_1"),
                tool: Some("node_overview"),
                action_hash: Some("h1"),
                approval_id: None,
                event_type: "tool_read",
                status: "ok",
                summary: "drill",
            },
        )
        .await
        .unwrap();

        let keys = crate::ops::hub_keys::HubKeys::ephemeral();
        let anchor = export_audit_anchor(&pool, &keys).await.unwrap();
        assert_eq!(anchor.seq, 1);

        sqlx::query("VACUUM INTO ?")
            .bind(backup_db.to_string_lossy().as_ref())
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;

        let restored = crate::db::connect(&backup_db, 2).await.unwrap();
        let verified = verify_audit_chain(&restored).await.unwrap();
        assert!(verified.valid);
        assert_eq!(verified.checked_rows, 1);
        assert_eq!(verified.latest_hash.as_deref(), Some(anchor.hash.as_str()));

        // Verify shipping anchor to an external HTTP listener.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<serde_json::Value>(2);
        let app = axum::Router::new().route(
            "/anchor",
            axum::routing::post(move |axum::Json(v): axum::Json<serde_json::Value>| {
                let tx = tx.clone();
                async move {
                    let _ = tx.send(v).await;
                    axum::http::StatusCode::NO_CONTENT
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        ship_anchor_to_url(&anchor, &format!("http://{addr}/anchor"))
            .await
            .unwrap();
        let received = rx.recv().await.unwrap();
        assert_eq!(received["seq"], 1);
        assert_eq!(received["hash"], anchor.hash);
    }

    #[tokio::test]
    async fn scheduled_verification_detects_tampering_and_saves_status() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::connect(&dir.path().join("t.db"), 4)
            .await
            .unwrap();
        append_audit(
            &db,
            NewAuditEntry {
                user_id: None,
                run_id: None,
                node_id: Some("n1"),
                tool: Some("node_overview"),
                action_hash: None,
                approval_id: None,
                event_type: "tool_exec",
                status: "ok",
                summary: "{}",
            },
        )
        .await
        .unwrap();

        let ok_status = run_scheduled_verification(&db, None).await.unwrap();
        assert!(ok_status.result.valid);
        assert_eq!(ok_status.result.checked_rows, 1);
        assert!(load_scheduled_status(&db).await.is_some());

        // Appending a row with a forged prev_hash/hash breaks chain verification.
        sqlx::query(
            "INSERT INTO ops_audit (ts, event_type, status, summary, prev_hash, hash)
             VALUES (123, 'tool_read', 'ok', 'bad', 'WRONG_PREV', 'WRONG_HASH')",
        )
        .execute(&db)
        .await
        .unwrap();
        let bad_status = run_scheduled_verification(&db, None).await.unwrap();
        assert!(!bad_status.result.valid);
        assert_eq!(bad_status.result.first_broken_seq, Some(2));
    }
}
