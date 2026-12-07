//! Approval workflow for `mutate` tools:
//! - Single-use, 10-minute expiry, `action_hash` binding
//! - DB-enforced state machine (`pending -> approved|denied|expired`, `approved -> consumed|expired`)
//! - Single approver by default: any user with `ops.approve` on the node (including the run starter) can approve in one click.
//! - Optional hub config flags (`require_reauth_for_high_risk`, `require_second_approver_for_high_risk`) both default off.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool};

use crate::{
    auth::{password::verify_password_async, AuthUser},
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        audit::{append_audit, NewAuditEntry},
        dispatch::{execute_signed_envelope, DispatchContext},
        envelope::compute_action_hash,
        rbac::{evaluate_node_permission, require_node_permission, OpsPerm},
        wss::ActionResultPayload,
    },
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRecord {
    pub id: String,
    pub run_id: Option<String>,
    pub node_id: String,
    pub tool: String,
    pub tool_version: i64,
    pub args: Value,
    pub action_hash: String,
    pub risk_level: String,
    pub requested_by: i64,
    pub requested_by_username: Option<String>,
    pub status: String,
    pub decided_by: Option<i64>,
    pub decision_reason: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    pub decided_at: Option<i64>,
    pub consumed_at: Option<i64>,
    pub node_label: Option<String>,
    pub node_agent_version: Option<String>,
    #[serde(default)]
    pub node_self_update_helper_ready: Option<bool>,
    pub run_status: Option<String>,
    pub run_error: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub effect: Option<String>,
    #[serde(default)]
    pub rollback: Option<String>,
    #[serde(default)]
    pub model_explanation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRender {
    pub summary: String,
    pub effect: String,
    pub rollback: String,
    pub model_explanation: Option<String>,
}

/// Deterministic Hub-rendered approval card summary, effect, and rollback from `(tool, params)`.
/// Never relies on LLM-generated prose for safety facts.
pub fn render_approval_details(
    tool: &str,
    args: &Value,
    node_label: &str,
    model_note: Option<&str>,
) -> ApprovalRender {
    let unit = args
        .get("unit")
        .and_then(Value::as_str)
        .unwrap_or("<unit>");
    let ip = args.get("ip").and_then(Value::as_str).unwrap_or("<ip>");
    let jail = args
        .get("jail")
        .and_then(Value::as_str)
        .unwrap_or("<jail>");
    let version = args
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("latest");

    let (summary, effect, rollback) = match tool {
        "service_reload" => (
            format!("Reload systemd unit {unit} on {node_label}."),
            "Brief configuration reload (~1s); existing connections are typically preserved.".into(),
            format!("Restore the previous configuration file and run service_reload for {unit}."),
        ),
        "service_restart" => (
            format!("Restart systemd unit {unit} on {node_label}."),
            format!("Stops and restarts {unit}; brief service interruption during restart."),
            format!("Restore previous unit/config state and run service_restart for {unit}."),
        ),
        "fail2ban_ban" => (
            format!("Ban IP {ip} in fail2ban jail {jail} on {node_label}."),
            format!("Immediately blocks inbound traffic from {ip} via jail {jail}."),
            format!("Run fail2ban_unban for {ip} in jail {jail}."),
        ),
        "fail2ban_unban" => (
            format!("Unban IP {ip} from fail2ban jail {jail} on {node_label}."),
            format!("Restores inbound access for {ip} in jail {jail}."),
            format!("Run fail2ban_ban for {ip} in jail {jail}."),
        ),
        "firewall_block_ip" => (
            format!("Block IP {ip} in host firewall on {node_label}."),
            format!("Drops packets from {ip} at the host firewall."),
            format!("Run firewall_unblock_ip for {ip}."),
        ),
        "firewall_unblock_ip" => (
            format!("Unblock IP {ip} in host firewall on {node_label}."),
            format!("Removes firewall block rule for {ip}."),
            format!("Run firewall_block_ip for {ip}."),
        ),
        "node.self_update" => (
            format!("Update astermon-node on {node_label} to version {version}."),
            "Streams verified tarball and restarts astermon-node (~5-15s reconnect).".into(),
            "Automatic helper rollback on failed health check, or reinstall previous version.".into(),
        ),
        _ => (
            format!("Execute tool {tool} on {node_label}."),
            "Runs the signed tool with the exact parameters shown above.".into(),
            "Inspect Ops Audit and revert any configuration or service state manually.".into(),
        ),
    };

    let model_explanation = model_note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    ApprovalRender {
        summary,
        effect,
        rollback,
        model_explanation,
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDecisionRequest {
    pub decision: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ApprovalPolicy {
    pub require_reauth_for_high_risk: bool,
    pub require_second_approver_for_high_risk: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDecisionOutcome {
    pub approval_id: String,
    pub status: String,
    pub action_hash: String,
    pub result: Option<ActionResultPayload>,
}

pub async fn expire_stale_approvals(db: &SqlitePool) -> AppResult<()> {
    let now = now_ms();
    sqlx::query(
        "UPDATE approvals SET status = 'expired'
         WHERE status IN ('pending', 'approved') AND expires_at <= ?",
    )
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn list_approvals_for_user(
    db: &SqlitePool,
    user: &AuthUser,
    status_filter: Option<&str>,
) -> AppResult<Vec<ApprovalRecord>> {
    expire_stale_approvals(db).await?;

    let rows = match status_filter {
        Some(st) => {
            sqlx::query(
                "SELECT a.*, u.username AS requested_by_username, n.label AS node_label, n.agent_version AS node_agent_version, r.status AS run_status, r.error AS run_error
                 FROM approvals a
                 LEFT JOIN users u ON u.id = a.requested_by
                 LEFT JOIN nodes n ON n.id = a.node_id
                 LEFT JOIN ops_runs r ON r.id = a.run_id
                 WHERE a.status = ?
                 ORDER BY a.created_at DESC
                 LIMIT 200",
            )
            .bind(st)
            .fetch_all(db)
            .await?
        }
        None => {
            sqlx::query(
                "SELECT a.*, u.username AS requested_by_username, n.label AS node_label, n.agent_version AS node_agent_version, r.status AS run_status, r.error AS run_error
                 FROM approvals a
                 LEFT JOIN users u ON u.id = a.requested_by
                 LEFT JOIN nodes n ON n.id = a.node_id
                 LEFT JOIN ops_runs r ON r.id = a.run_id
                 ORDER BY a.created_at DESC
                 LIMIT 200",
            )
            .fetch_all(db)
            .await?
        }
    };

    let mut out = Vec::new();
    for row in rows {
        let node_id: String = row.get("node_id");
        let requested_by: i64 = row.get("requested_by");
        let can_approve =
            evaluate_node_permission(db, user.id, user.is_admin(), &node_id, OpsPerm::Approve)
                .await?
                .allowed;
        let can_run =
            evaluate_node_permission(db, user.id, user.is_admin(), &node_id, OpsPerm::Run)
                .await?
                .allowed;
        if !can_approve && !(can_run && requested_by == user.id) {
            continue;
        }
        let args_raw: String = row.get("args_json");
        let args: Value = serde_json::from_str(&args_raw).unwrap_or(Value::Null);
        let tool: String = row.get("tool");
        let node_label: Option<String> = row.try_get("node_label").ok().flatten();
        let label_ref = node_label.as_deref().unwrap_or(&node_id);
        let rendered = render_approval_details(&tool, &args, label_ref, None);
        out.push(ApprovalRecord {
            id: row.get("id"),
            run_id: row.get("run_id"),
            node_id,
            tool,
            tool_version: row.get("tool_version"),
            args,
            action_hash: row.get("action_hash"),
            risk_level: row.get("risk_level"),
            requested_by,
            requested_by_username: row.get("requested_by_username"),
            status: row.get("status"),
            decided_by: row.get("decided_by"),
            decision_reason: row.get("decision_reason"),
            created_at: row.get("created_at"),
            expires_at: row.get("expires_at"),
            decided_at: row.get("decided_at"),
            consumed_at: row.get("consumed_at"),
            node_label,
            node_agent_version: row.try_get("node_agent_version").ok().flatten(),
            node_self_update_helper_ready: None,
            run_status: row.try_get("run_status").ok().flatten(),
            run_error: row.try_get("run_error").ok().flatten(),
            summary: Some(rendered.summary),
            effect: Some(rendered.effect),
            rollback: Some(rendered.rollback),
            model_explanation: rendered.model_explanation,
        });
    }
    Ok(out)
}

pub async fn decide_and_execute(
    ctx: DispatchContext<'_>,
    approval_id: &str,
    req: ApprovalDecisionRequest,
) -> AppResult<ApprovalDecisionOutcome> {
    decide_and_execute_with_policy(ctx, approval_id, req, ApprovalPolicy::default()).await
}

pub async fn decide_and_execute_with_policy(
    ctx: DispatchContext<'_>,
    approval_id: &str,
    req: ApprovalDecisionRequest,
    policy: ApprovalPolicy,
) -> AppResult<ApprovalDecisionOutcome> {
    let decision = req.decision.trim().to_ascii_lowercase();
    if !matches!(decision.as_str(), "approve" | "deny") {
        return Err(AppError::bad_request(
            "decision must be 'approve' or 'deny'",
        ));
    }

    expire_stale_approvals(ctx.db).await?;

    let row = sqlx::query(
        "SELECT id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, expires_at
         FROM approvals WHERE id = ?",
    )
    .bind(approval_id)
    .fetch_optional(ctx.db)
    .await?
    .ok_or(AppError::NotFound("approval not found"))?;

    let node_id: String = row.get("node_id");
    let tool: String = row.get("tool");
    let tool_version: i64 = row.get("tool_version");
    let args_json: String = row.get("args_json");
    let action_hash: String = row.get("action_hash");
    let risk_level: String = row.get("risk_level");
    let requested_by: i64 = row.get("requested_by");
    let status: String = row.get("status");
    let expires_at: i64 = row.get("expires_at");

    require_node_permission(ctx.db, ctx.user, &node_id, OpsPerm::Approve).await?;

    if status != "pending" {
        return Err(AppError::Conflict(format!("approval is already {status}")));
    }
    let now = now_ms();
    if now >= expires_at {
        sqlx::query("UPDATE approvals SET status = 'expired' WHERE id = ? AND status = 'pending'")
            .bind(approval_id)
            .execute(ctx.db)
            .await?;
        return Err(AppError::Conflict("approval expired".into()));
    }

    let args: Value = serde_json::from_str(&args_json)
        .map_err(|_| AppError::internal("corrupt approval args_json"))?;
    let expected_hash = compute_action_hash(&node_id, &tool, tool_version as u32, &args);
    if expected_hash != action_hash {
        return Err(AppError::Conflict("approval action_hash mismatch".into()));
    }

    if decision == "approve" {
        if policy.require_second_approver_for_high_risk
            && risk_level == "high"
            && requested_by == ctx.user.id
        {
            return Err(AppError::Forbidden(
                "high-risk actions require a second approver",
            ));
        }
        if policy.require_reauth_for_high_risk && risk_level == "high" {
            let password = req
                .password
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(AppError::Unauthorized(
                    "password re-authentication required for high-risk approval",
                ))?;
            let phc: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
                .bind(ctx.user.id)
                .fetch_optional(ctx.db)
                .await?
                .ok_or(AppError::Unauthorized("user not found"))?;
            let ok = verify_password_async(password.to_string(), phc).await?;
            if !ok {
                return Err(AppError::Unauthorized("re-authentication failed"));
            }
        }
    }

    let next_status = if decision == "approve" {
        "approved"
    } else {
        "denied"
    };

    let updated = sqlx::query(
        "UPDATE approvals
         SET status = ?, decided_by = ?, decision_reason = ?, decided_at = ?
         WHERE id = ? AND status = 'pending'",
    )
    .bind(next_status)
    .bind(ctx.user.id)
    .bind(req.reason.as_deref())
    .bind(now)
    .bind(approval_id)
    .execute(ctx.db)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(AppError::Conflict("approval already decided".into()));
    }

    if decision == "deny" {
        append_audit(
            ctx.db,
            NewAuditEntry {
                user_id: Some(ctx.user.id),
                run_id: row.get::<Option<String>, _>("run_id").as_deref(),
                node_id: Some(&node_id),
                tool: Some(&tool),
                action_hash: Some(&action_hash),
                approval_id: Some(approval_id),
                event_type: "approval_denied",
                status: "denied",
                summary: req.reason.as_deref().unwrap_or("denied by operator"),
            },
        )
        .await?;
        return Ok(ApprovalDecisionOutcome {
            approval_id: approval_id.to_string(),
            status: "denied".into(),
            action_hash,
            result: None,
        });
    }

    let result = execute_signed_envelope(
        ctx.db,
        ctx.hub_keys,
        ctx.registry,
        &node_id,
        &tool,
        args,
        Some(approval_id),
        ctx.timeout,
    )
    .await?;

    let consumed_at = now_ms();
    let consumed = sqlx::query(
        "UPDATE approvals SET status = 'consumed', consumed_at = ?
         WHERE id = ? AND status = 'approved'",
    )
    .bind(consumed_at)
    .bind(approval_id)
    .execute(ctx.db)
    .await?;
    if consumed.rows_affected() != 1 {
        return Err(AppError::Conflict(
            "approval already consumed or expired".into(),
        ));
    }

    let summary = serde_json::json!({
        "action_id": result.action_id,
        "ok": result.ok,
        "exit_code": result.exit_code,
        "duration_ms": result.duration_ms,
    })
    .to_string();
    append_audit(
        ctx.db,
        NewAuditEntry {
            user_id: Some(ctx.user.id),
            run_id: row.get::<Option<String>, _>("run_id").as_deref(),
            node_id: Some(&node_id),
            tool: Some(&tool),
            action_hash: Some(&action_hash),
            approval_id: Some(approval_id),
            event_type: "tool_mutate",
            status: if result.ok { "ok" } else { "error" },
            summary: &summary,
        },
    )
    .await?;

    Ok(ApprovalDecisionOutcome {
        approval_id: approval_id.to_string(),
        status: "consumed".into(),
        action_hash,
        result: Some(result),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::{password::hash_password, Role},
        ops::{
            dispatch::{dispatch_action, DEFAULT_ACTION_TIMEOUT},
            hub_keys::HubKeys,
            rbac::set_node_scope,
            wss::{HubOutbound, NodeRegistry},
        },
    };
    use serde_json::json;
    use tokio::sync::{mpsc, watch};

    async fn setup_env() -> (SqlitePool, AuthUser, AuthUser) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("approvals.db");
        std::mem::forget(dir);
        let pool = crate::db::connect(&db_path, 2).await.unwrap();
        let pw1 = hash_password("pass-one-123").unwrap();
        let pw2 = hash_password("pass-two-456").unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'alice', ?, 'user', 1, 1),
                    (2, 'bob', ?, 'user', 1, 1)",
        )
        .bind(pw1)
        .bind(pw2)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO nodes (id, label, status, created_at)
             VALUES ('node_a', 'web-a', 'enrolled', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        set_node_scope(&pool, "user", 1, "node_a", OpsPerm::Run, "allow")
            .await
            .unwrap();
        set_node_scope(&pool, "user", 1, "node_a", OpsPerm::Approve, "allow")
            .await
            .unwrap();
        set_node_scope(&pool, "user", 2, "node_a", OpsPerm::Approve, "allow")
            .await
            .unwrap();

        let alice = AuthUser {
            id: 1,
            username: "alice".into(),
            display_name: "Alice".into(),
            role: Role::User,
            session_id: "s1".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        let bob = AuthUser {
            id: 2,
            username: "bob".into(),
            display_name: "Bob".into(),
            role: Role::User,
            session_id: "s2".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        (pool, alice, bob)
    }

    #[tokio::test]
    async fn self_approval_low_ok_high_blocked_and_reauth_enforced() {
        let (pool, alice, bob) = setup_env().await;
        let keys = HubKeys::ephemeral();
        let reg = NodeRegistry::new();
        let (tx, mut rx) = mpsc::channel(8);
        let (close_tx, _close_rx) = watch::channel(false);
        reg.register("node_a", "s1".into(), tx, close_tx).await;

        // Low-risk mutate: alice can self-approve
        let low = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &alice,
                run_id: None,
                timeout: DEFAULT_ACTION_TIMEOUT,
            },
            "node_a",
            "service_reload",
            json!({"unit": "nginx.service"}),
        )
        .await
        .unwrap();
        let crate::ops::dispatch::DispatchOutcome::ApprovalRequired {
            approval_id: low_id,
            ..
        } = low
        else {
            panic!("expected ApprovalRequired");
        };

        let reg_c = reg.clone();
        let responder = tokio::spawn(async move {
            let HubOutbound::Action { envelope } = rx.recv().await.unwrap() else {
                panic!("expected Action");
            };
            let action_id = envelope["action_id"].as_str().unwrap().to_string();
            reg_c
                .complete_action(
                    "node_a",
                    ActionResultPayload {
                        action_id,
                        ok: true,
                        exit_code: Some(0),
                        stdout: Some("reloaded".into()),
                        stderr: None,
                        data: None,
                        error: None,
                        duration_ms: Some(2),
                    },
                )
                .await;
            rx
        });

        let out = decide_and_execute(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &alice,
                run_id: None,
                timeout: std::time::Duration::from_secs(2),
            },
            &low_id,
            ApprovalDecisionRequest {
                decision: "approve".into(),
                reason: None,
                password: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(out.status, "consumed");
        let mut rx = responder.await.unwrap();

        // Single-use: second decision must fail
        assert!(decide_and_execute(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &bob,
                run_id: None,
                timeout: std::time::Duration::from_secs(2),
            },
            &low_id,
            ApprovalDecisionRequest {
                decision: "deny".into(),
                reason: None,
                password: None,
            },
        )
        .await
        .is_err());

        // DB state machine trigger blocks consumed -> approved
        assert!(
            sqlx::query("UPDATE approvals SET status = 'approved' WHERE id = ?")
                .bind(&low_id)
                .execute(&pool)
                .await
                .is_err()
        );

        // High-risk mutate: alice cannot self-approve, bob needs password
        let high = dispatch_action(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &alice,
                run_id: None,
                timeout: DEFAULT_ACTION_TIMEOUT,
            },
            "node_a",
            "service_restart",
            json!({"unit": "nginx.service"}),
        )
        .await
        .unwrap();
        let crate::ops::dispatch::DispatchOutcome::ApprovalRequired {
            approval_id: high_id,
            ..
        } = high
        else {
            panic!("expected ApprovalRequired");
        };

        let strict = ApprovalPolicy {
            require_reauth_for_high_risk: true,
            require_second_approver_for_high_risk: true,
        };
        let err = decide_and_execute_with_policy(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &alice,
                run_id: None,
                timeout: std::time::Duration::from_secs(2),
            },
            &high_id,
            ApprovalDecisionRequest {
                decision: "approve".into(),
                reason: None,
                password: Some("pass-one-123".into()),
            },
            strict,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));

        // Bob without password fails when require_reauth_for_high_risk is true
        let err = decide_and_execute_with_policy(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &bob,
                run_id: None,
                timeout: std::time::Duration::from_secs(2),
            },
            &high_id,
            ApprovalDecisionRequest {
                decision: "approve".into(),
                reason: None,
                password: None,
            },
            strict,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Unauthorized(_)));

        // Bob with valid password succeeds
        let reg_c2 = reg.clone();
        let responder2 = tokio::spawn(async move {
            let HubOutbound::Action { envelope } = rx.recv().await.unwrap() else {
                panic!("expected Action");
            };
            let action_id = envelope["action_id"].as_str().unwrap().to_string();
            reg_c2
                .complete_action(
                    "node_a",
                    ActionResultPayload {
                        action_id,
                        ok: true,
                        exit_code: Some(0),
                        stdout: Some("restarted".into()),
                        stderr: None,
                        data: None,
                        error: None,
                        duration_ms: Some(3),
                    },
                )
                .await;
        });

        let out2 = decide_and_execute(
            DispatchContext {
                db: &pool,
                hub_keys: &keys,
                registry: &reg,
                user: &bob,
                run_id: None,
                timeout: std::time::Duration::from_secs(2),
            },
            &high_id,
            ApprovalDecisionRequest {
                decision: "approve".into(),
                reason: Some("ok".into()),
                password: Some("pass-two-456".into()),
            },
        )
        .await
        .unwrap();
        responder2.await.unwrap();
        assert_eq!(out2.status, "consumed");
    }

    #[test]
    fn render_approval_details_is_deterministic_and_separates_model_note() {
        let rendered = render_approval_details(
            "service_reload",
            &serde_json::json!({"unit": "nginx.service"}),
            "web-01",
            Some("Model says config changed"),
        );
        assert!(rendered.summary.contains("nginx.service"));
        assert!(rendered.summary.contains("web-01"));
        assert!(rendered.effect.contains("reload"));
        assert!(rendered.rollback.contains("service_reload"));
        assert_eq!(
            rendered.model_explanation.as_deref(),
            Some("Model says config changed")
        );

        let no_note = render_approval_details(
            "node.self_update",
            &serde_json::json!({"version": "0.12.0"}),
            "hub-host",
            Some("   "),
        );
        assert!(no_note.summary.contains("0.12.0"));
        assert!(no_note.model_explanation.is_none());
    }
}
