//! Web Push subscription storage and pending-approval notification builder.
//!
//! Payloads strictly include only node, tool, risk level, and a redacted short args summary.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use crate::{
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        rbac::{evaluate_node_permission, OpsPerm},
        redact::redact_str,
    },
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushKeysInput {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscribeRequest {
    pub endpoint: String,
    pub keys: PushKeysInput,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushUnsubscribeRequest {
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionView {
    pub id: String,
    pub endpoint: String,
    pub created_at: i64,
}

pub fn vapid_public_key() -> Option<String> {
    std::env::var("ASTERMON_VAPID_PUBLIC_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub async fn upsert_subscription(
    db: &SqlitePool,
    user_id: i64,
    req: PushSubscribeRequest,
    user_agent: &str,
) -> AppResult<PushSubscriptionView> {
    let endpoint = req.endpoint.trim();
    if !(endpoint.starts_with("https://") || endpoint.starts_with("http://127.0.0.1")) {
        return Err(AppError::bad_request(
            "push endpoint must be https:// (or localhost in tests)",
        ));
    }
    if req.keys.p256dh.trim().is_empty() || req.keys.auth.trim().is_empty() {
        return Err(AppError::bad_request("missing push encryption keys"));
    }

    let id = format!("psub_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let now = now_ms();
    sqlx::query(
        "INSERT INTO push_subscriptions (id, user_id, endpoint, p256dh, auth, user_agent, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, endpoint) DO UPDATE SET
            p256dh = excluded.p256dh,
            auth = excluded.auth,
            user_agent = excluded.user_agent",
    )
    .bind(&id)
    .bind(user_id)
    .bind(endpoint)
    .bind(req.keys.p256dh.trim())
    .bind(req.keys.auth.trim())
    .bind(user_agent)
    .bind(now)
    .execute(db)
    .await?;

    Ok(PushSubscriptionView {
        id,
        endpoint: endpoint.to_string(),
        created_at: now,
    })
}

pub async fn delete_subscription(db: &SqlitePool, user_id: i64, endpoint: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM push_subscriptions WHERE user_id = ? AND endpoint = ?")
        .bind(user_id)
        .bind(endpoint.trim())
        .execute(db)
        .await?;
    Ok(())
}

pub fn build_pending_approval_payload(
    approval_id: &str,
    node_id: &str,
    tool: &str,
    args: &Value,
    risk_level: &str,
) -> Value {
    let raw_args = redact_str(&args.to_string());
    let args_summary: String = raw_args.chars().take(120).collect();
    json!({
        "type": "ops.approval_required",
        "approvalId": approval_id,
        "nodeId": node_id,
        "tool": tool,
        "argsSummary": args_summary,
        "riskLevel": risk_level,
    })
}

pub async fn approver_endpoints_for_node(db: &SqlitePool, node_id: &str) -> AppResult<Vec<String>> {
    let rows = sqlx::query(
        "SELECT ps.user_id, ps.endpoint, u.role
         FROM push_subscriptions ps
         JOIN users u ON u.id = ps.user_id
         WHERE u.active = 1",
    )
    .fetch_all(db)
    .await?;

    let mut out = Vec::new();
    for r in rows {
        let uid: i64 = r.get("user_id");
        let role: String = r.get("role");
        let is_admin = role == "admin";
        if evaluate_node_permission(db, uid, is_admin, node_id, OpsPerm::Approve)
            .await?
            .allowed
        {
            out.push(r.get("endpoint"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn push_subscription_upsert_delete_and_payload_redaction() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("push.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', 'x', 'admin', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let sub = upsert_subscription(
            &pool,
            1,
            PushSubscribeRequest {
                endpoint: "https://push.example.test/sub/1".into(),
                keys: PushKeysInput {
                    p256dh: "pk".into(),
                    auth: "ak".into(),
                },
            },
            "test-agent",
        )
        .await
        .unwrap();
        assert!(sub.id.starts_with("psub_"));

        let endpoints = approver_endpoints_for_node(&pool, "node_1").await.unwrap();
        assert_eq!(endpoints, vec!["https://push.example.test/sub/1"]);

        let payload = build_pending_approval_payload(
            "apr_1",
            "node_1",
            "service_restart",
            &json!({"unit": "nginx.service", "token": "sk-1234567890abcdef123456"}),
            "high",
        );
        let s = payload.to_string();
        assert!(!s.contains("sk-1234567890"));
        assert!(s.contains("service_restart"));
        assert!(s.contains("node_1"));

        delete_subscription(&pool, 1, "https://push.example.test/sub/1")
            .await
            .unwrap();
        assert!(approver_endpoints_for_node(&pool, "node_1")
            .await
            .unwrap()
            .is_empty());
    }
}
