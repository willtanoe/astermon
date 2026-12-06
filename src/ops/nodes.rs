//! Node registry, single-use enrollment tokens (hashed at rest), and node revocation.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::VerifyingKey;
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::rbac::{evaluate_node_permission, OpsPerm},
};

pub const ENROLLMENT_TTL_MS: i64 = 15 * 60 * 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedEnrollmentToken {
    pub id: String,
    pub token: String,
    pub label: String,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeSummary {
    pub id: String,
    pub label: String,
    pub status: String,
    pub online: bool,
    pub agent_version: String,
    pub supported_tools: Vec<String>,
    pub last_seen_at: Option<i64>,
    pub created_at: i64,
    pub revoked_at: Option<i64>,
    pub is_local: bool,
    pub local_mutate_enabled: bool,
}

#[derive(Debug, Clone)]
pub struct EnrolledNode {
    pub node_id: String,
    pub label: String,
}

pub fn hash_token(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.as_bytes()))
}

pub fn validate_label(label: &str) -> AppResult<String> {
    let trimmed = label.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(AppError::bad_request(
            "node label must be 1..64 characters of [A-Za-z0-9._-]",
        ));
    }
    Ok(trimmed.to_string())
}

pub async fn create_enrollment_token(
    pool: &SqlitePool,
    created_by: i64,
    label: &str,
) -> AppResult<CreatedEnrollmentToken> {
    let label = validate_label(label)?;
    let mut raw_bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut raw_bytes);
    let raw_token = format!("enr_{}", hex::encode(raw_bytes));
    let token_hash = hash_token(&raw_token);
    let id = format!("etok_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let now = now_ms();
    let expires_at = now + ENROLLMENT_TTL_MS;

    sqlx::query(
        "INSERT INTO enrollment_tokens (id, token_hash, label, created_by, expires_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&token_hash)
    .bind(&label)
    .bind(created_by)
    .bind(expires_at)
    .bind(now)
    .execute(pool)
    .await?;

    Ok(CreatedEnrollmentToken {
        id,
        token: raw_token,
        label,
        expires_at,
    })
}

pub fn local_server_label() -> String {
    let host = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".to_string());
    let clean = host.trim();
    if clean.is_empty() {
        "This server".to_string()
    } else {
        format!("This server ({clean})")
    }
}

pub async fn create_local_enrollment_token(
    pool: &SqlitePool,
    created_by: Option<i64>,
) -> AppResult<CreatedEnrollmentToken> {
    let label = local_server_label();
    let mut raw_bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut raw_bytes);
    let raw_token = format!("enr_{}", hex::encode(raw_bytes));
    let token_hash = hash_token(&raw_token);
    let id = format!("etok_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let now = now_ms();
    let expires_at = now + ENROLLMENT_TTL_MS;

    sqlx::query(
        "INSERT INTO enrollment_tokens (id, token_hash, label, created_by, expires_at, created_at, is_local)
         VALUES (?, ?, ?, ?, ?, ?, 1)",
    )
    .bind(&id)
    .bind(&token_hash)
    .bind(&label)
    .bind(created_by)
    .bind(expires_at)
    .bind(now)
    .execute(pool)
    .await?;

    Ok(CreatedEnrollmentToken {
        id,
        token: raw_token,
        label,
        expires_at,
    })
}

pub async fn sync_local_node_label(pool: &SqlitePool) -> AppResult<()> {
    let label = local_server_label();
    sqlx::query("UPDATE nodes SET label = ? WHERE is_local = 1 AND status != 'revoked'")
        .bind(&label)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn redeem_enrollment_token(
    pool: &SqlitePool,
    raw_token: &str,
    pubkey_b64: &str,
) -> AppResult<EnrolledNode> {
    let key_bytes = B64
        .decode(pubkey_b64.trim().as_bytes())
        .map_err(|_| AppError::bad_request("invalid base64 public key"))?;
    let arr: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| AppError::bad_request("Ed25519 public key must be 32 bytes"))?;
    VerifyingKey::from_bytes(&arr)
        .map_err(|_| AppError::bad_request("invalid Ed25519 public key"))?;

    let token_hash = hash_token(raw_token.trim());
    let now = now_ms();
    let mut tx = pool.begin().await?;

    let row = sqlx::query(
        "SELECT id, label, expires_at, used_at, is_local FROM enrollment_tokens WHERE token_hash = ?",
    )
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::Unauthorized("invalid enrollment token"))?;

    let token_id: String = row.get("id");
    let label: String = row.get("label");
    let expires_at: i64 = row.get("expires_at");
    let used_at: Option<i64> = row.get("used_at");
    let is_local: i64 = row.try_get("is_local").unwrap_or(0);

    if used_at.is_some() {
        return Err(AppError::Unauthorized("enrollment token already used"));
    }
    if now >= expires_at {
        return Err(AppError::Unauthorized("enrollment token expired"));
    }

    let node_id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);

    let updated = sqlx::query(
        "UPDATE enrollment_tokens SET used_at = ?, used_node_id = ?
         WHERE id = ? AND used_at IS NULL",
    )
    .bind(now)
    .bind(&node_id)
    .bind(&token_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(AppError::Unauthorized("enrollment token already used"));
    }

    sqlx::query("INSERT INTO nodes (id, label, status, created_at, is_local, local_mutate_enabled) VALUES (?, ?, 'enrolled', ?, ?, 0)")
        .bind(&node_id)
        .bind(&label)
        .bind(now)
        .bind(is_local)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO node_keys (node_id, pubkey_b64, active, created_at) VALUES (?, ?, 1, ?)",
    )
    .bind(&node_id)
    .bind(pubkey_b64.trim())
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(EnrolledNode { node_id, label })
}

pub async fn list_nodes_for_user(
    pool: &SqlitePool,
    user: &AuthUser,
    online_ids: &std::collections::HashSet<String>,
) -> AppResult<Vec<NodeSummary>> {
    let rows = sqlx::query(
        "SELECT id, label, status, agent_version, supported_tools, last_seen_at, created_at, revoked_at, is_local, local_mutate_enabled
         FROM nodes ORDER BY is_local DESC, created_at DESC, id ASC",
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::new();
    for row in rows {
        let id: String = row.get("id");
        let can_run = evaluate_node_permission(pool, user.id, user.is_admin(), &id, OpsPerm::Run)
            .await?
            .allowed;
        let can_manage =
            evaluate_node_permission(pool, user.id, user.is_admin(), &id, OpsPerm::NodesManage)
                .await?
                .allowed;
        if !can_run && !can_manage {
            continue;
        }
        let tools_raw: String = row.get("supported_tools");
        let supported_tools: Vec<String> = serde_json::from_str(&tools_raw).unwrap_or_default();
        let is_online = online_ids.contains(&id);
        out.push(NodeSummary {
            id,
            label: row.get("label"),
            status: row.get("status"),
            online: is_online,
            agent_version: row.get("agent_version"),
            supported_tools,
            last_seen_at: row.get("last_seen_at"),
            created_at: row.get("created_at"),
            revoked_at: row.get("revoked_at"),
            is_local: row.try_get::<i64, _>("is_local").unwrap_or(0) != 0,
            local_mutate_enabled: row.try_get::<i64, _>("local_mutate_enabled").unwrap_or(0) != 0,
        });
    }
    Ok(out)
}

pub async fn revoke_node(pool: &SqlitePool, node_id: &str) -> AppResult<()> {
    let now = now_ms();
    let mut tx = pool.begin().await?;
    let res = sqlx::query(
        "UPDATE nodes SET status = 'revoked', revoked_at = COALESCE(revoked_at, ?) WHERE id = ?",
    )
    .bind(now)
    .bind(node_id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("node not found"));
    }
    sqlx::query(
        "UPDATE node_keys SET active = 0, revoked_at = COALESCE(revoked_at, ?) WHERE node_id = ?",
    )
    .bind(now)
    .bind(node_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingEnrollmentToken {
    pub id: String,
    pub label: String,
    pub expires_at: i64,
    pub created_at: i64,
}

pub async fn rename_node(pool: &SqlitePool, node_id: &str, new_label: &str) -> AppResult<String> {
    let trimmed = new_label.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.chars().any(|c| c.is_control()) {
        return Err(AppError::bad_request(
            "node label must be 1 to 64 printable characters",
        ));
    }
    let res = sqlx::query("UPDATE nodes SET label = ? WHERE id = ? AND revoked_at IS NULL")
        .bind(trimmed)
        .bind(node_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("node not found"));
    }
    Ok(trimmed.to_string())
}

pub async fn list_pending_enrollment_tokens(
    pool: &SqlitePool,
) -> AppResult<Vec<PendingEnrollmentToken>> {
    let now = now_ms();
    let rows = sqlx::query(
        "SELECT id, label, expires_at, created_at
         FROM enrollment_tokens
         WHERE used_at IS NULL AND expires_at > ?
         ORDER BY created_at DESC",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| PendingEnrollmentToken {
            id: row.get("id"),
            label: row.get("label"),
            expires_at: row.get("expires_at"),
            created_at: row.get("created_at"),
        })
        .collect())
}

pub async fn revoke_enrollment_token(pool: &SqlitePool, token_id: &str) -> AppResult<()> {
    let res = sqlx::query("DELETE FROM enrollment_tokens WHERE id = ? AND used_at IS NULL")
        .bind(token_id)
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("pending enrollment token not found"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    #[tokio::test]
    async fn enrollment_token_is_hashed_single_use_and_revokable() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("nodes.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', 'x', 'admin', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let created = create_enrollment_token(&pool, 1, "web-01").await.unwrap();
        assert!(created.token.starts_with("enr_"));
        let stored_hash: String =
            sqlx::query_scalar("SELECT token_hash FROM enrollment_tokens WHERE id = ?")
                .bind(&created.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(stored_hash, created.token);
        assert_eq!(stored_hash, hash_token(&created.token));

        let vk = SigningKey::from_bytes(&[0x11u8; 32]).verifying_key();
        let pub_b64 = B64.encode(vk.to_bytes());
        let enrolled = redeem_enrollment_token(&pool, &created.token, &pub_b64)
            .await
            .unwrap();
        assert_eq!(enrolled.label, "web-01");

        // Second use must be rejected.
        assert!(redeem_enrollment_token(&pool, &created.token, &pub_b64)
            .await
            .is_err());

        revoke_node(&pool, &enrolled.node_id).await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM nodes WHERE id = ?")
            .bind(&enrolled.node_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "revoked");
    }
}
