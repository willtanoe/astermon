//! Per-node RBAC evaluation for `/api/ops/*` (`ops.run`, `ops.approve`,
//! `ops.audit.read`, `ops.nodes.manage`).

use serde::Serialize;
use sqlx::{Row, SqlitePool};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum OpsPerm {
    #[serde(rename = "ops.run")]
    Run,
    #[serde(rename = "ops.approve")]
    Approve,
    #[serde(rename = "ops.audit.read")]
    AuditRead,
    #[serde(rename = "ops.nodes.manage")]
    NodesManage,
}

impl OpsPerm {
    pub const ALL: [Self; 4] = [Self::Run, Self::Approve, Self::AuditRead, Self::NodesManage];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "ops.run",
            Self::Approve => "ops.approve",
            Self::AuditRead => "ops.audit.read",
            Self::NodesManage => "ops.nodes.manage",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ops.run" => Some(Self::Run),
            "ops.approve" => Some(Self::Approve),
            "ops.audit.read" => Some(Self::AuditRead),
            "ops.nodes.manage" => Some(Self::NodesManage),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpsDecision {
    pub allowed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeOpsAccess {
    pub node_id: String,
    pub permission: String,
    pub allowed: bool,
    pub reason: String,
}

/// Evaluate whether `user` holds `perm` for `node_id` (checking direct user
/// scopes and group scopes across `node_id` and wildcard `*`).
/// Explicit `deny` always wins over `allow`. Administrators always pass.
pub async fn evaluate_node_permission(
    pool: &SqlitePool,
    user_id: i64,
    is_admin: bool,
    node_id: &str,
    perm: OpsPerm,
) -> AppResult<OpsDecision> {
    if is_admin {
        return Ok(OpsDecision {
            allowed: true,
            reason: "admin".into(),
        });
    }

    let rows = sqlx::query(
        "SELECT subject_type, node_id, effect FROM node_scopes
         WHERE permission = ?
           AND node_id IN (?, '*')
           AND (
             (subject_type = 'user' AND subject_id = ?)
             OR (subject_type = 'group' AND subject_id IN (
                 SELECT group_id FROM group_members WHERE user_id = ?
             ))
           )",
    )
    .bind(perm.as_str())
    .bind(node_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let mut has_allow = false;
    let mut allow_source = String::new();
    for row in rows {
        let subject_type: String = row.get("subject_type");
        let scope_node: String = row.get("node_id");
        let effect: String = row.get("effect");
        if effect == "deny" {
            return Ok(OpsDecision {
                allowed: false,
                reason: format!("denied by {subject_type} scope on {scope_node}"),
            });
        }
        if effect == "allow" {
            has_allow = true;
            allow_source = format!("allowed by {subject_type} scope on {scope_node}");
        }
    }

    if has_allow {
        Ok(OpsDecision {
            allowed: true,
            reason: allow_source,
        })
    } else {
        Ok(OpsDecision {
            allowed: false,
            reason: "no matching scope".into(),
        })
    }
}

pub async fn require_node_permission(
    pool: &SqlitePool,
    user: &AuthUser,
    node_id: &str,
    perm: OpsPerm,
) -> AppResult<()> {
    let decision = evaluate_node_permission(pool, user.id, user.is_admin(), node_id, perm).await?;
    if !decision.allowed {
        return Err(AppError::Forbidden("missing node ops permission"));
    }
    Ok(())
}

/// True if `user` has `perm` on at least one node (or `*`). Used for list/query
/// endpoints that subsequently filter per-node.
pub async fn has_any_ops_permission(
    pool: &SqlitePool,
    user: &AuthUser,
    perm: OpsPerm,
) -> AppResult<bool> {
    if user.is_admin() {
        return Ok(true);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM node_scopes
         WHERE permission = ? AND effect = 'allow'
           AND (
             (subject_type = 'user' AND subject_id = ?)
             OR (subject_type = 'group' AND subject_id IN (
                 SELECT group_id FROM group_members WHERE user_id = ?
             ))
           )",
    )
    .bind(perm.as_str())
    .bind(user.id)
    .bind(user.id)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

pub async fn set_node_scope(
    pool: &SqlitePool,
    subject_type: &str,
    subject_id: i64,
    node_id: &str,
    perm: OpsPerm,
    effect: &str,
) -> AppResult<()> {
    if !matches!(subject_type, "user" | "group") {
        return Err(AppError::bad_request("invalid subject_type"));
    }
    if !matches!(effect, "allow" | "deny") {
        return Err(AppError::bad_request("invalid effect"));
    }
    sqlx::query(
        "INSERT INTO node_scopes (subject_type, subject_id, node_id, permission, effect, created_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(subject_type, subject_id, node_id, permission)
         DO UPDATE SET effect = excluded.effect, created_at = excluded.created_at",
    )
    .bind(subject_type)
    .bind(subject_id)
    .bind(node_id)
    .bind(perm.as_str())
    .bind(effect)
    .bind(now_ms())
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn effective_ops_access(
    pool: &SqlitePool,
    user_id: i64,
    is_admin: bool,
    node_ids: &[String],
) -> AppResult<Vec<NodeOpsAccess>> {
    let mut out = Vec::with_capacity(node_ids.len() * OpsPerm::ALL.len());
    for node_id in node_ids {
        for perm in OpsPerm::ALL {
            let d = evaluate_node_permission(pool, user_id, is_admin, node_id, perm).await?;
            out.push(NodeOpsAccess {
                node_id: node_id.clone(),
                permission: perm.as_str().to_string(),
                allowed: d.allowed,
                reason: d.reason,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Role;

    fn user_ctx(id: i64, role: Role) -> AuthUser {
        AuthUser {
            id,
            username: format!("u{id}"),
            display_name: format!("User {id}"),
            role,
            session_id: "sess".into(),
            quota_bytes: 0,
            must_change_password: false,
        }
    }

    #[tokio::test]
    async fn node_scoped_permissions_allow_node_a_and_deny_node_b() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("rbac.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (10, 'alice', 'x', 'user', 1, 1), (1, 'admin', 'x', 'admin', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        set_node_scope(&pool, "user", 10, "node-a", OpsPerm::Run, "allow")
            .await
            .unwrap();

        let alice = user_ctx(10, Role::User);
        assert!(
            require_node_permission(&pool, &alice, "node-a", OpsPerm::Run)
                .await
                .is_ok()
        );
        let err = require_node_permission(&pool, &alice, "node-b", OpsPerm::Run)
            .await
            .unwrap_err();
        assert_eq!(err.status(), axum::http::StatusCode::FORBIDDEN);
        assert!(
            require_node_permission(&pool, &alice, "node-a", OpsPerm::Approve)
                .await
                .is_err()
        );

        let admin = user_ctx(1, Role::Admin);
        assert!(
            require_node_permission(&pool, &admin, "node-b", OpsPerm::NodesManage)
                .await
                .is_ok()
        );

        let effective = effective_ops_access(
            &pool,
            10,
            false,
            &["node-a".to_string(), "node-b".to_string()],
        )
        .await
        .unwrap();
        let find = |n: &str, p: &str| {
            effective
                .iter()
                .find(|e| e.node_id == n && e.permission == p)
                .unwrap()
                .allowed
        };
        assert!(find("node-a", "ops.run"));
        assert!(!find("node-b", "ops.run"));
        assert!(!find("node-a", "ops.approve"));
    }

    #[tokio::test]
    async fn explicit_deny_overrides_wildcard_group_allow() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("rbac2.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (20, 'bob', 'x', 'user', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO groups (id, name, description, created_at, updated_at)
             VALUES (5, 'ops', '', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO group_members (group_id, user_id, added_at) VALUES (5, 20, 1)")
            .execute(&pool)
            .await
            .unwrap();

        set_node_scope(&pool, "group", 5, "*", OpsPerm::Approve, "allow")
            .await
            .unwrap();
        set_node_scope(&pool, "user", 20, "node-b", OpsPerm::Approve, "deny")
            .await
            .unwrap();

        let bob = user_ctx(20, Role::User);
        assert!(
            require_node_permission(&pool, &bob, "node-a", OpsPerm::Approve)
                .await
                .is_ok()
        );
        assert!(
            require_node_permission(&pool, &bob, "node-b", OpsPerm::Approve)
                .await
                .is_err()
        );
    }
}
