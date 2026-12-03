//! Internal action dispatch pipeline:
//! 1. Hub-local tool classification & risk lookup
//! 2. Shared JSON Schema Draft-07 validation (`schemas/tools/*.json`)
//! 3. RBAC + `node_scopes` enforcement (`ops.run`)
//! 4. Read tools -> signed `ActionEnvelope` -> `NodeRegistry::send_action` + audit
//! 5. Mutate tools -> `approvals` record (`pending`, 10m expiry, `action_hash` bound)

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::RngCore;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        audit::{append_audit, NewAuditEntry},
        envelope::{
            build_signed_envelope, compute_action_hash, jcs, tool_spec, validate_tool_args,
            RiskLevel, ToolClass, TOOL_VERSION,
        },
        hub_keys::HubKeys,
        rbac::{require_node_permission, OpsPerm},
        redact::redact_action_result,
        wss::{ActionResultPayload, NodeRegistry},
    },
};

pub const DEFAULT_ACTION_TIMEOUT: Duration = Duration::from_secs(30);
pub const ENVELOPE_TTL_MS: i64 = 60_000;
pub const APPROVAL_TTL_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DispatchOutcome {
    Executed {
        action_id: String,
        action_hash: String,
        result: ActionResultPayload,
    },
    ApprovalRequired {
        approval_id: String,
        action_hash: String,
        risk_level: RiskLevel,
        expires_at: i64,
    },
}

#[derive(Debug, Clone)]
pub struct DispatchContext<'a> {
    pub db: &'a SqlitePool,
    pub hub_keys: &'a HubKeys,
    pub registry: &'a NodeRegistry,
    pub user: &'a AuthUser,
    pub run_id: Option<&'a str>,
    pub timeout: Duration,
}

pub async fn dispatch_action(
    ctx: DispatchContext<'_>,
    node_id: &str,
    tool: &str,
    args: Value,
) -> AppResult<DispatchOutcome> {
    let spec = tool_spec(tool)
        .ok_or_else(|| AppError::bad_request(format!("tool not allowed in v1: {tool}")))?;
    validate_tool_args(tool, &args)?;
    require_node_permission(ctx.db, ctx.user, node_id, OpsPerm::Run).await?;
    ensure_node_not_revoked(ctx.db, node_id).await?;
    if spec.class == ToolClass::Mutate {
        let local_row: Option<(i64, i64)> =
            sqlx::query_as("SELECT is_local, local_mutate_enabled FROM nodes WHERE id = ?")
                .bind(node_id)
                .fetch_optional(ctx.db)
                .await?;
        if let Some((is_local, local_mutate_enabled)) = local_row {
            if is_local != 0 && local_mutate_enabled == 0 {
                return Err(AppError::Forbidden(
                    "local node is read-only; enable local node mutations in Control Panel to allow mutating tools",
                ));
            }
        }
    }

    let action_hash = compute_action_hash(node_id, tool, TOOL_VERSION, &args);

    match spec.class {
        ToolClass::Read => {
            let result = execute_signed_envelope(
                ctx.db,
                ctx.hub_keys,
                ctx.registry,
                node_id,
                tool,
                args,
                None,
                ctx.timeout,
            )
            .await?;

            record_read_audit(
                ctx.db,
                ctx.user.id,
                ctx.run_id,
                node_id,
                tool,
                &action_hash,
                &result,
            )
            .await?;

            Ok(DispatchOutcome::Executed {
                action_id: result.action_id.clone(),
                action_hash,
                result,
            })
        }
        ToolClass::Mutate => {
            let approval_id = format!("apr_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
            let now = now_ms();
            let expires_at = now + APPROVAL_TTL_MS;
            let args_json = jcs(&args);

            sqlx::query(
                "INSERT INTO approvals
                 (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
            )
            .bind(&approval_id)
            .bind(ctx.run_id)
            .bind(node_id)
            .bind(tool)
            .bind(TOOL_VERSION as i64)
            .bind(&args_json)
            .bind(&action_hash)
            .bind(spec.as_risk_str())
            .bind(ctx.user.id)
            .bind(now)
            .bind(expires_at)
            .execute(ctx.db)
            .await?;

            Ok(DispatchOutcome::ApprovalRequired {
                approval_id,
                action_hash,
                risk_level: spec.risk,
                expires_at,
            })
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_signed_envelope(
    db: &SqlitePool,
    hub_keys: &HubKeys,
    registry: &NodeRegistry,
    node_id: &str,
    tool: &str,
    args: Value,
    approval_id: Option<&str>,
    timeout: Duration,
) -> AppResult<ActionResultPayload> {
    ensure_node_not_revoked(db, node_id).await?;

    let action_id = format!("act_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let mut nonce_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = B64.encode(nonce_bytes);
    let now = now_ms();
    let expires_at = now + ENVELOPE_TTL_MS;

    let env = build_signed_envelope(
        hub_keys.signing_key(),
        &action_id,
        node_id,
        tool,
        TOOL_VERSION,
        args,
        &nonce,
        now,
        expires_at,
        approval_id,
    );
    let env_val = serde_json::to_value(&env)
        .map_err(|e| AppError::internal(format!("envelope serialize error: {e}")))?;

    let mut result = registry
        .send_action(node_id, &action_id, env_val, timeout)
        .await?;
    redact_action_result(&mut result);
    crate::ops::alerts::observe(node_id, tool, &result);
    Ok(result)
}

async fn ensure_node_not_revoked(db: &SqlitePool, node_id: &str) -> AppResult<()> {
    let row = sqlx::query("SELECT status FROM nodes WHERE id = ?")
        .bind(node_id)
        .fetch_optional(db)
        .await?
        .ok_or(AppError::NotFound("node not found"))?;
    let status: String = row.get("status");
    if status == "revoked" {
        return Err(AppError::Forbidden("node is revoked"));
    }
    Ok(())
}

async fn record_read_audit(
    db: &SqlitePool,
    user_id: i64,
    run_id: Option<&str>,
    node_id: &str,
    tool: &str,
    action_hash: &str,
    result: &ActionResultPayload,
) -> AppResult<()> {
    let status = if result.ok { "ok" } else { "error" };
    let summary = json!({
        "action_id": result.action_id,
        "ok": result.ok,
        "exit_code": result.exit_code,
        "duration_ms": result.duration_ms,
    })
    .to_string();

    append_audit(
        db,
        NewAuditEntry {
            user_id: Some(user_id),
            run_id,
            node_id: Some(node_id),
            tool: Some(tool),
            action_hash: Some(action_hash),
            approval_id: None,
            event_type: "tool_read",
            status,
            summary: &summary,
        },
    )
    .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::Role,
        ops::rbac::{set_node_scope, OpsPerm},
    };
    use tokio::sync::{mpsc, watch};

    async fn seed_user_and_node(pool: &SqlitePool) {
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', 'x', 'admin', 1, 1),
                    (2, 'op', 'x', 'user', 1, 1)",
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO nodes (id, label, status, created_at)
             VALUES ('node_a', 'web-a', 'enrolled', 1),
                    ('node_b', 'web-b', 'enrolled', 1)",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn dispatch_enforces_schema_rbac_and_routes_read_vs_mutate() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("dispatch.db"), 2)
            .await
            .unwrap();
        seed_user_and_node(&pool).await;

        let op_user = AuthUser {
            id: 2,
            username: "op".into(),
            display_name: "Operator".into(),
            role: Role::User,
            session_id: "sess_op".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        set_node_scope(&pool, "user", 2, "node_a", OpsPerm::Run, "allow")
            .await
            .unwrap();

        let keys = HubKeys::ephemeral();
        let reg = NodeRegistry::new();
        let (tx, mut rx) = mpsc::channel(8);
        let (close_tx, _close_rx) = watch::channel(false);
        reg.register("node_a", "s1".into(), tx, close_tx).await;

        // Unknown tool (shell_command) rejected
        let err = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &op_user,
                run_id: None,
                timeout: DEFAULT_ACTION_TIMEOUT,
            },
            "node_a",
            "shell_command",
            json!({"cmd": "id"}),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));

        // Node scope denied on node_b
        let err = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &op_user,
                run_id: None,
                timeout: DEFAULT_ACTION_TIMEOUT,
            },
            "node_b",
            "node_overview",
            json!({}),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));

        // Mutate creates approval without sending over WSS
        let mutate_out = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &op_user,
                run_id: None,
                timeout: DEFAULT_ACTION_TIMEOUT,
            },
            "node_a",
            "service_restart",
            json!({"unit": "nginx.service"}),
        )
        .await
        .unwrap();
        assert!(matches!(
            mutate_out,
            DispatchOutcome::ApprovalRequired {
                risk_level: RiskLevel::High,
                ..
            }
        ));
        assert!(rx.try_recv().is_err());

        // Read dispatches signed envelope and records audit
        let reg_clone = reg.clone();
        let read_fut = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &op_user,
                run_id: None,
                timeout: Duration::from_secs(2),
            },
            "node_a",
            "service_status",
            json!({"unit": "nginx.service"}),
        );

        let responder = tokio::spawn(async move {
            let crate::ops::wss::HubOutbound::Action { envelope } = rx.recv().await.unwrap() else {
                panic!("expected Action frame");
            };
            let action_id = envelope["action_id"].as_str().unwrap().to_string();
            reg_clone
                .complete_action(
                    "node_a",
                    ActionResultPayload {
                        action_id,
                        ok: true,
                        exit_code: Some(0),
                        stdout: Some("active".into()),
                        stderr: None,
                        data: None,
                        error: None,
                        duration_ms: Some(4),
                    },
                )
                .await;
        });

        let read_out = read_fut.await.unwrap();
        responder.await.unwrap();
        assert!(matches!(read_out, DispatchOutcome::Executed { .. }));

        let audit_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ops_audit")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(audit_count, 1);
    }
}
