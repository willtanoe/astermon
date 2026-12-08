//! HTTP API handlers for `/api/ops/*`.

use std::{convert::Infallible, time::Duration};

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        IntoResponse,
    },
    routing::{get, post},
    Json, Router,
};
use futures::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::{rate_limit::Decision, AuthUser},
    error::{AppError, AppResult},
    ops::{
        alerts::{self, AlertConfig},
        approvals::{self, ApprovalDecisionRequest},
        audit::{self, AuditQuery},
        dispatch::{DispatchContext, DEFAULT_ACTION_TIMEOUT},
        fleet_status,
        llm_proxy::{self, LlmProxyConfig},
        nodes,
        push::{self, PushSubscribeRequest, PushUnsubscribeRequest},
        rbac::{has_any_ops_permission, require_node_permission, OpsPerm},
        run_engine::StartRunRequest,
        runs::{self, RunStatus},
        usage::{self, UsageBudgets},
    },
    state::AppState,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/ops/enrollment-tokens",
            get(list_enrollment_tokens).post(create_enrollment_token),
        )
        .route(
            "/api/ops/enrollment-tokens/{id}",
            axum::routing::delete(delete_enrollment_token),
        )
        .route("/api/ops/nodes", get(list_nodes))
        .route("/api/ops/nodes/{id}", axum::routing::patch(rename_node))
        .route("/api/ops/local-node", get(get_local_node))
        .route(
            "/api/ops/local-node/settings",
            axum::routing::put(put_local_node_settings),
        )
        .route("/api/ops/local-node/disable", post(disable_local_node))
        .route("/api/ops/nodes/{id}/status", get(get_node_status))
        .route("/api/ops/nodes/updates/latest", get(get_latest_node_update))
        .route(
            "/api/ops/nodes/updates/rollout",
            get(get_update_rollout).post(start_update_rollout),
        )
        .route(
            "/api/ops/nodes/{id}/self-update",
            post(request_node_self_update),
        )
        .route("/api/ops/fleet/status", get(get_fleet_status))
        .route("/api/ops/fleet/summaries", get(get_fleet_summaries))
        .route("/api/ops/attention", get(get_attention))
        .route("/api/ops/nodes/{id}/history", get(get_node_history))
        .route("/api/ops/nodes/{id}/deep-tool", post(run_node_deep_tool))
        .route("/api/ops/nodes/{id}/revoke", post(revoke_node))
        .route("/api/ops/approvals", get(list_approvals))
        .route("/api/ops/approvals/{id}/decision", post(decide_approval))
        .route("/api/ops/audit", get(list_audit))
        .route("/api/ops/audit/verify", get(verify_audit))
        .route("/api/ops/audit/status", get(audit_status))
        .route("/api/ops/audit/anchor", get(audit_anchor))
        .route(
            "/api/ops/conversations",
            get(list_conversations).post(create_conversation),
        )
        .route(
            "/api/ops/conversations/{id}",
            get(get_conversation)
                .patch(update_conversation)
                .delete(delete_conversation),
        )
        .route("/api/ops/runs", get(list_runs).post(start_run))
        .route("/api/ops/runs/{id}", get(get_run))
        .route("/api/ops/runs/{id}/cancel", post(cancel_run))
        .route("/api/ops/runs/{id}/events", get(run_events_sse))
        .route("/api/ops/push/vapid-public-key", get(push_vapid_key))
        .route(
            "/api/ops/push/subscribe",
            post(push_subscribe).delete(push_unsubscribe),
        )
        .route("/api/ops/alerts", get(list_alerts))
        .route("/api/ops/alerts/{id}/ack", post(ack_alert))
        .route(
            "/api/ops/alerts/config",
            get(get_alert_config).put(put_alert_config),
        )
        .route("/api/ops/usage", get(get_usage_report))
        .route(
            "/api/ops/usage/budgets",
            get(get_usage_budgets).put(put_usage_budgets),
        )
        .route(
            "/api/ops/model-settings",
            get(get_model_settings).put(put_model_settings),
        )
        .route("/api/ops/model-settings/test", post(test_model_settings))
}

#[derive(Debug, Deserialize)]
struct CreateEnrollmentTokenRequest {
    label: String,
}

async fn create_enrollment_token(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateEnrollmentTokenRequest>,
) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::NodesManage).await? {
        return Err(AppError::Forbidden("missing ops.nodes.manage permission"));
    }
    if let Decision::Limited { retry_after_secs } =
        state.ops_enroll_limiter.check(&user.id.to_string())
    {
        return Err(AppError::TooManyRequests {
            message: "enrollment token rate limit exceeded",
            retry_after_secs,
        });
    }
    let created = nodes::create_enrollment_token(&state.db, user.id, &req.label).await?;
    let _ = crate::ops::audit::append_audit(
        &state.db,
        crate::ops::audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: None,
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "enrollment_token.created",
            status: "ok",
            summary: &format!(
                "created enrollment token {} for label {}",
                created.id, created.label
            ),
        },
    )
    .await;
    let hub_fp = astermon_proto::protocol::hub_pubkey_fingerprint(&state.hub_keys.pubkey_b64())
        .map_err(|e| AppError::Internal(format!("hub pubkey fingerprint error: {e}")))?;
    let mut val = json!(created);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("hubFingerprint".to_string(), json!(hub_fp));
    }
    Ok(Json(val))
}

async fn list_nodes(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let can_run = has_any_ops_permission(&state.db, &user, OpsPerm::Run).await?;
    let can_manage = has_any_ops_permission(&state.db, &user, OpsPerm::NodesManage).await?;
    if !can_run && !can_manage {
        return Err(AppError::Forbidden(
            "missing ops.run or ops.nodes.manage permission",
        ));
    }
    let online_ids = state.node_registry.online_node_ids().await;
    let items = nodes::list_nodes_for_user(&state.db, &user, &online_ids).await?;
    Ok(Json(json!({ "items": items })))
}

async fn revoke_node(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    require_node_permission(&state.db, &user, &id, OpsPerm::NodesManage).await?;
    nodes::revoke_node(&state.db, &id).await?;
    state
        .node_registry
        .disconnect_and_revoke(&id, "node revoked by operator")
        .await;
    let _ = crate::ops::audit::append_audit(
        &state.db,
        crate::ops::audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: Some(&id),
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "node.revoked",
            status: "ok",
            summary: &format!("revoked node {id}"),
        },
    )
    .await;
    Ok(Json(json!({ "ok": true, "nodeId": id })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalNodeSettingsRequest {
    mutate_enabled: bool,
}

async fn get_local_node(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::NodesManage).await? {
        return Err(AppError::Forbidden("missing ops.nodes.manage permission"));
    }
    let online_ids = state.node_registry.online_node_ids().await;
    let items = nodes::list_nodes_for_user(&state.db, &user, &online_ids).await?;
    let local = items
        .into_iter()
        .find(|n| n.is_local && n.status != "revoked");
    let local_mutate_enabled = local.as_ref().is_some_and(|n| n.local_mutate_enabled);
    Ok(Json(json!({
        "node": local,
        "localMutateEnabled": local_mutate_enabled,
    })))
}

async fn put_local_node_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<LocalNodeSettingsRequest>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    let val = if req.mutate_enabled { 1i64 } else { 0i64 };
    let res = sqlx::query(
        "UPDATE nodes SET local_mutate_enabled = ? WHERE is_local = 1 AND status != 'revoked'",
    )
    .bind(val)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("no active local node found"));
    }
    let node_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM nodes WHERE is_local = 1 AND status != 'revoked' LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?;
    let _ = audit::append_audit(
        &state.db,
        audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: node_id.as_deref(),
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "local_node_mutate_toggle",
            status: if req.mutate_enabled {
                "enabled"
            } else {
                "disabled"
            },
            summary: if req.mutate_enabled {
                "local node mutations enabled by admin"
            } else {
                "local node set to read-only by admin"
            },
        },
    )
    .await;
    Ok(Json(
        json!({ "ok": true, "localMutateEnabled": req.mutate_enabled }),
    ))
}

async fn disable_local_node(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    let node_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM nodes WHERE is_local = 1 AND status != 'revoked' LIMIT 1",
    )
    .fetch_optional(&state.db)
    .await?;
    let Some(nid) = node_id else {
        return Err(AppError::NotFound("no active local node found"));
    };
    nodes::revoke_node(&state.db, &nid).await?;
    state
        .node_registry
        .disconnect_and_revoke(&nid, "local node disabled by admin")
        .await;
    let _ = audit::append_audit(
        &state.db,
        audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: Some(&nid),
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "local_node_disabled",
            status: "revoked",
            summary: "local node disabled by admin",
        },
    )
    .await;
    Ok(Json(json!({ "ok": true, "nodeId": nid })))
}

#[derive(Debug, Deserialize)]
struct ApprovalsQuery {
    status: Option<String>,
}

async fn list_approvals(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<ApprovalsQuery>,
) -> AppResult<Json<Value>> {
    let mut items =
        approvals::list_approvals_for_user(&state.db, &user, q.status.as_deref()).await?;
    for item in &mut items {
        if item.tool == "node.self_update" {
            item.node_self_update_helper_ready =
                fleet_status::get_node_helper_ready(&item.node_id).await;
        }
    }
    Ok(Json(json!({ "items": items })))
}

async fn decide_approval(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<ApprovalDecisionRequest>,
) -> AppResult<Json<Value>> {
    let outcome = approvals::decide_and_execute_with_policy(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &user,
            run_id: None,
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &id,
        req.clone(),
        approvals::ApprovalPolicy {
            require_reauth_for_high_risk: state.config.require_reauth_for_high_risk,
            require_second_approver_for_high_risk: state
                .config
                .require_second_approver_for_high_risk,
        },
    )
    .await?;
    state
        .approval_waiters
        .notify(crate::ops::mcp::ApprovalNotification {
            approval_id: outcome.approval_id.clone(),
            status: outcome.status.clone(),
            reason: req.reason,
            result: outcome.result.clone(),
        })
        .await;
    state.events.publish(
        "ops.approval",
        json!({
            "approvalId": outcome.approval_id,
            "status": outcome.status,
        }),
    );

    let approval_meta: Option<(String, String, String)> =
        sqlx::query_as("SELECT tool, node_id, args_json FROM approvals WHERE id = ?")
            .bind(&outcome.approval_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();

    let is_self_update_ok = approval_meta
        .as_ref()
        .is_some_and(|(tool, _, _)| tool == "node.self_update")
        && outcome.result.as_ref().is_some_and(|r| r.ok);

    let mut cancelled_ids: Vec<String> = Vec::new();
    let rollout_update: Option<(String, String)> = {
        let mut guard = rollout_store().lock().await;
        if let Some(ref mut ro) = *guard {
            if let Some(node_id) = ro
                .items
                .iter()
                .find(|i| i.approval_id == outcome.approval_id)
                .map(|i| i.node_id.clone())
            {
                let (stage, reason) = if outcome.status == "rejected" {
                    ("failed", Some("approval rejected".to_string()))
                } else if is_self_update_ok {
                    (
                        "staged",
                        Some(
                            "staged update; waiting for node to reconnect on target version"
                                .to_string(),
                        ),
                    )
                } else if outcome.result.as_ref().is_some_and(|r| r.ok) {
                    ("succeeded", None)
                } else {
                    let msg = outcome
                        .result
                        .as_ref()
                        .and_then(|r| r.error.clone().or_else(|| r.stderr.clone()))
                        .unwrap_or_else(|| "node self-update failed".to_string());
                    ("failed", Some(msg))
                };
                ro.record_node_outcome(&node_id, stage, reason, crate::db::now_ms());
                if ro.status == "stopped" {
                    cancelled_ids = ro
                        .items
                        .iter()
                        .filter(|i| i.stage == "stopped")
                        .map(|i| i.approval_id.clone())
                        .collect();
                }
                Some((ro.id.clone(), ro.status.clone()))
            } else {
                None
            }
        } else {
            None
        }
    };
    for cid in cancelled_ids {
        let _ = sqlx::query(
            "UPDATE approvals SET status = 'expired', decision_reason = 'stopped after canary failure' WHERE id = ? AND status = 'pending'",
        )
        .bind(&cid)
        .execute(&state.db)
        .await;
    }
    if let Some((ro_id, ro_status)) = rollout_update {
        state.events.publish(
            "ops.rollout",
            json!({
                "rolloutId": ro_id,
                "status": ro_status,
            }),
        );
    }

    if is_self_update_ok {
        if let Some((_, node_id, args_json)) = approval_meta {
            let target_version = serde_json::from_str::<Value>(&args_json)
                .ok()
                .and_then(|v| {
                    v.get("version")
                        .and_then(|s| s.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            if !target_version.is_empty() {
                tokio::spawn(verify_node_self_update_completion(
                    state.clone(),
                    node_id,
                    outcome.approval_id.clone(),
                    target_version,
                    user.id,
                    std::time::Duration::from_secs(90),
                    std::time::Duration::from_secs(1),
                ));
            }
        }
    }

    Ok(Json(json!(outcome)))
}

/// Wait up to `timeout` for `node_id` to reconnect reporting `target_version`.
/// If the node stays on the old version (for example a 0.10.1 agent without helper units
/// that staged the tarball and returned ok=true), fails the update with a clear reason,
/// records an audit error, and stops any active rollout.
pub async fn verify_node_self_update_completion(
    state: AppState,
    node_id: String,
    approval_id: String,
    target_version: String,
    user_id: i64,
    timeout: std::time::Duration,
    poll_interval: std::time::Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last_seen_version = String::from("unknown");

    loop {
        let online = state.node_registry.is_online(&node_id).await;
        if let Ok(Some(cur_ver)) =
            sqlx::query_scalar::<_, String>("SELECT agent_version FROM nodes WHERE id = ?")
                .bind(&node_id)
                .fetch_optional(&state.db)
                .await
        {
            if !cur_ver.trim().is_empty() {
                last_seen_version = cur_ver.clone();
            }
            if online && cur_ver == target_version {
                let mut rollout_event: Option<(String, String)> = None;
                {
                    let mut guard = rollout_store().lock().await;
                    if let Some(ref mut ro) = *guard {
                        if ro.items.iter().any(|i| i.node_id == node_id) {
                            ro.record_node_outcome(&node_id, "verified", None, crate::db::now_ms());
                            rollout_event = Some((ro.id.clone(), ro.status.clone()));
                        }
                    }
                }
                let summary = format!("node {node_id} reconnected on {target_version}");
                let _ = audit::append_audit(
                    &state.db,
                    audit::NewAuditEntry {
                        user_id: Some(user_id),
                        run_id: None,
                        node_id: Some(&node_id),
                        tool: Some("node.self_update"),
                        action_hash: None,
                        approval_id: Some(&approval_id),
                        event_type: "node.self_update.verified",
                        status: "ok",
                        summary: &summary,
                    },
                )
                .await;
                if let Some((ro_id, ro_status)) = rollout_event {
                    state.events.publish(
                        "ops.rollout",
                        json!({ "rolloutId": ro_id, "status": ro_status }),
                    );
                }
                state
                    .events
                    .publish("ops.node", json!({ "nodeId": node_id }));
                return true;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(poll_interval).await;
    }

    let reason = format!(
        "node {node_id} staged update to {target_version} but remained on {last_seen_version} after {}s (self-update helper/units missing or failed to apply)",
        timeout.as_secs()
    );
    let mut cancelled_ids: Vec<String> = Vec::new();
    let mut rollout_event: Option<(String, String)> = None;
    {
        let mut guard = rollout_store().lock().await;
        if let Some(ref mut ro) = *guard {
            if ro.items.iter().any(|i| i.node_id == node_id) {
                ro.record_node_outcome(
                    &node_id,
                    "failed",
                    Some(reason.clone()),
                    crate::db::now_ms(),
                );
                if ro.status == "stopped" {
                    cancelled_ids = ro
                        .items
                        .iter()
                        .filter(|i| i.stage == "stopped")
                        .map(|i| i.approval_id.clone())
                        .collect();
                }
                rollout_event = Some((ro.id.clone(), ro.status.clone()));
            }
        }
    }
    for cid in cancelled_ids {
        let _ = sqlx::query(
            "UPDATE approvals SET status = 'expired', decision_reason = 'stopped after canary failure' WHERE id = ? AND status = 'pending'",
        )
        .bind(&cid)
        .execute(&state.db)
        .await;
    }
    let _ = audit::append_audit(
        &state.db,
        audit::NewAuditEntry {
            user_id: Some(user_id),
            run_id: None,
            node_id: Some(&node_id),
            tool: Some("node.self_update"),
            action_hash: None,
            approval_id: Some(&approval_id),
            event_type: "node.self_update.verify_failed",
            status: "error",
            summary: &reason,
        },
    )
    .await;
    if let Some((ro_id, ro_status)) = rollout_event {
        state.events.publish(
            "ops.rollout",
            json!({ "rolloutId": ro_id, "status": ro_status }),
        );
    }
    state
        .events
        .publish("ops.node", json!({ "nodeId": node_id }));
    false
}

async fn list_audit(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<AuditQuery>,
) -> AppResult<Json<Value>> {
    let items = audit::query_audit(&state.db, &user, q).await?;
    Ok(Json(json!({ "items": items })))
}

async fn verify_audit(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::AuditRead).await? {
        return Err(AppError::Forbidden("missing ops.audit.read permission"));
    }
    let res = audit::verify_audit_chain(&state.db).await?;
    let _ = audit::save_scheduled_status(&state.db, res.clone()).await;
    Ok(Json(json!(res)))
}

async fn audit_status(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::AuditRead).await? {
        return Err(AppError::Forbidden("missing ops.audit.read permission"));
    }
    let status = audit::load_scheduled_status(&state.db).await;
    Ok(Json(json!({ "status": status })))
}

async fn audit_anchor(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::AuditRead).await? {
        return Err(AppError::Forbidden("missing ops.audit.read permission"));
    }
    let anchor = audit::export_audit_anchor(&state.db, &state.hub_keys).await?;
    Ok(Json(json!(anchor)))
}

async fn start_run(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<StartRunRequest>,
) -> AppResult<Json<Value>> {
    if let Decision::Limited { retry_after_secs } =
        state.ops_run_limiter.check(&user.id.to_string())
    {
        return Err(AppError::TooManyRequests {
            message: "ops run rate limit exceeded",
            retry_after_secs,
        });
    }
    let run = state.run_engine.start_run(&state, &user, req).await?;
    Ok(Json(json!({ "run": run })))
}

async fn list_runs(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let items = runs::list_runs_for_user(&state.db, &user).await?;
    Ok(Json(json!({ "items": items })))
}

async fn authorize_run_access(
    db: &sqlx::SqlitePool,
    user: &AuthUser,
    run: &runs::OpsRun,
) -> AppResult<()> {
    if run.user_id == user.id {
        return Ok(());
    }
    if run.scope_node_ids.is_empty() {
        require_node_permission(db, user, &run.node_id, OpsPerm::Run).await?;
    } else {
        for nid in &run.scope_node_ids {
            require_node_permission(db, user, nid, OpsPerm::Run).await?;
        }
    }
    Ok(())
}

async fn get_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let run = runs::get_run_by_id(&state.db, &id)
        .await?
        .ok_or(AppError::NotFound("run not found"))?;
    authorize_run_access(&state.db, &user, &run).await?;
    let steps = runs::list_steps(&state.db, &id).await?;
    let all_approvals = approvals::list_approvals_for_user(&state.db, &user, None).await?;
    let run_approvals: Vec<_> = all_approvals
        .into_iter()
        .filter(|a| a.run_id.as_deref() == Some(run.id.as_str()))
        .collect();
    Ok(Json(
        json!({ "run": run, "steps": steps, "approvals": run_approvals }),
    ))
}

async fn cancel_run(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let run = state.run_engine.cancel_run(&state, &user, &id).await?;
    Ok(Json(json!({ "run": run })))
}

async fn run_events_sse(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> AppResult<impl IntoResponse> {
    // Subscribe before reading DB state so no event emitted during snapshot fetch is missed.
    let rx = state.events.subscribe();
    let shutdown_rx = state.events.shutdown_receiver();

    let run = runs::get_run_by_id(&state.db, &id)
        .await?
        .ok_or(AppError::NotFound("run not found"))?;
    authorize_run_access(&state.db, &user, &run).await?;

    let steps = runs::list_steps(&state.db, &id).await?;
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    let stream = async_stream_channel(run, steps, id, rx, shutdown_rx, last_event_id);
    let sse = Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)));
    let mut resp = sse.into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    Ok(resp)
}

fn async_stream_channel(
    run: runs::OpsRun,
    steps: Vec<runs::OpsStep>,
    run_id: String,
    mut rx: tokio::sync::broadcast::Receiver<crate::events::Event>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
    last_event_id: Option<u64>,
) -> impl Stream<Item = Result<SseEvent, Infallible>> {
    let (tx, rx_out) = tokio::sync::mpsc::channel::<Result<SseEvent, Infallible>>(64);
    tokio::spawn(async move {
        let snap = json!({
            "type": "snapshot",
            "run": run,
            "steps": steps,
        });
        if tx
            .send(Ok(SseEvent::default()
                .event("snapshot")
                .data(snap.to_string())))
            .await
            .is_err()
        {
            return;
        }
        if RunStatus::is_terminal(&run.status) {
            return;
        }
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                ev = rx.recv() => {
                    match ev {
                        Ok(e) if e.kind == "ops.run" => {
                            if let Some(last) = last_event_id {
                                if e.seq <= last {
                                    continue;
                                }
                            }
                            if e.data.get("runId").and_then(|v| v.as_str()) == Some(run_id.as_str()) {
                                let evt_type = e.data.get("type").and_then(|v| v.as_str()).unwrap_or("update");
                                if tx
                                    .send(Ok(SseEvent::default()
                                        .id(e.seq.to_string())
                                        .event(evt_type)
                                        .data(e.data.to_string())))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                                if matches!(evt_type, "completed" | "failed" | "cancelled" | "timed_out") {
                                    break;
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = tx.send(Ok(SseEvent::default().event("resync").data("{}"))).await;
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx_out)
}

async fn push_vapid_key(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Approve).await? {
        return Err(AppError::Forbidden("missing ops.approve permission"));
    }
    let key = push::vapid_public_key();
    Ok(Json(json!({
        "configured": key.is_some(),
        "publicKey": key,
    })))
}

async fn push_subscribe(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Json(req): Json<PushSubscribeRequest>,
) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Approve).await? {
        return Err(AppError::Forbidden("missing ops.approve permission"));
    }
    let ua = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let sub = push::upsert_subscription(&state.db, user.id, req, ua).await?;
    Ok(Json(json!({ "subscription": sub })))
}

async fn push_unsubscribe(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<PushUnsubscribeRequest>,
) -> AppResult<Json<Value>> {
    push::delete_subscription(&state.db, user.id, &req.endpoint).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateConversationRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    scope_mode: Option<String>,
    #[serde(default)]
    scope_node_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateConversationRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    scope_mode: Option<String>,
    #[serde(default)]
    scope_node_ids: Option<Vec<String>>,
}

async fn list_conversations(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let items = runs::list_conversations_for_user(&state.db, user.id).await?;
    Ok(Json(json!({ "items": items })))
}

async fn create_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<CreateConversationRequest>,
) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("New Ops Chat");
    let scope_mode = req
        .scope_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "single" | "selected" | "all"))
        .unwrap_or("all");
    let scope_node_ids = req.scope_node_ids.unwrap_or_default();
    let conv =
        runs::create_conversation(&state.db, user.id, title, scope_mode, &scope_node_ids).await?;
    Ok(Json(json!({ "conversation": conv })))
}

async fn get_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let conv = runs::get_conversation_for_user(&state.db, user.id, &id)
        .await?
        .ok_or(AppError::NotFound("conversation not found"))?;
    let conv_runs = runs::list_runs_for_conversation(&state.db, &conv.id).await?;
    let all_approvals = approvals::list_approvals_for_user(&state.db, &user, None).await?;
    let mut runs_json = Vec::with_capacity(conv_runs.len());
    for r in conv_runs {
        let steps = runs::list_steps(&state.db, &r.id).await?;
        let run_approvals: Vec<_> = all_approvals
            .iter()
            .filter(|a| a.run_id.as_deref() == Some(r.id.as_str()))
            .cloned()
            .collect();
        runs_json.push(json!({
            "run": r,
            "steps": steps,
            "approvals": run_approvals,
        }));
    }
    Ok(Json(json!({
        "conversation": conv,
        "runs": runs_json,
    })))
}

async fn update_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateConversationRequest>,
) -> AppResult<Json<Value>> {
    if !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let scope_mode = req
        .scope_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "single" | "selected" | "all"));
    let conv = runs::update_conversation(
        &state.db,
        user.id,
        &id,
        req.title.as_deref(),
        scope_mode,
        req.scope_node_ids.as_deref(),
    )
    .await?;
    Ok(Json(json!({ "conversation": conv })))
}

async fn delete_conversation(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    if !runs::delete_conversation(&state.db, user.id, &id).await? {
        return Err(AppError::NotFound("conversation not found"));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
struct AlertsQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_alerts(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<AlertsQuery>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let status = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "open" | "resolved"));
    let items = alerts::list_alerts(&state.db, status, q.limit.unwrap_or(100)).await?;
    Ok(Json(json!({ "alerts": items })))
}

async fn ack_alert(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    alerts::acknowledge(&state.db, &id, user.id).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_alert_config(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let config = alerts::load_config(&state.db).await;
    Ok(Json(json!({ "config": config })))
}

async fn put_alert_config(
    State(state): State<AppState>,
    user: AuthUser,
    Json(config): Json<AlertConfig>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    alerts::save_config(&state.db, &config).await?;
    Ok(Json(json!({ "config": config })))
}

async fn get_usage_report(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let report = usage::query_usage_report(&state.db, user.id, user.is_admin()).await?;
    Ok(Json(json!({ "usage": report })))
}

async fn get_usage_budgets(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<Value>> {
    if !user.is_admin() && !has_any_ops_permission(&state.db, &user, OpsPerm::Run).await? {
        return Err(AppError::Forbidden("missing ops.run permission"));
    }
    let budgets = usage::load_budgets(&state.db).await;
    Ok(Json(json!({ "budgets": budgets })))
}

async fn put_usage_budgets(
    State(state): State<AppState>,
    user: AuthUser,
    Json(budgets): Json<UsageBudgets>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    usage::save_budgets(&state.db, &budgets).await?;
    Ok(Json(json!({ "budgets": budgets })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateModelSettingsRequest {
    base_url: String,
    model: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    clear_api_key: bool,
}

async fn get_model_settings(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    let cfg = state.run_engine.get_llm_config().await;
    Ok(Json(json!({
        "baseUrl": cfg.upstream_base_url,
        "model": cfg.default_model,
        "apiKeyStatus": if cfg.api_key.trim().is_empty() { "not set" } else { "set" },
        "llmEnvPath": state.config.llm_env_path.display().to_string(),
    })))
}

async fn put_model_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<UpdateModelSettingsRequest>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    let base_url = req.base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::bad_request(
            "baseUrl must start with http:// or https://",
        ));
    }
    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::bad_request("model must not be empty"));
    }
    let current = state.run_engine.get_llm_config().await;
    let api_key = if req.clear_api_key {
        String::new()
    } else if let Some(k) = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        k.to_string()
    } else {
        current.api_key
    };
    let next = LlmProxyConfig {
        upstream_base_url: base_url,
        api_key,
        default_model: model,
        model_prices: current.model_prices,
    };
    llm_proxy::write_llm_env(&state.config.llm_env_path, &next).map_err(AppError::bad_request)?;
    state.run_engine.set_llm_config(next.clone()).await;

    Ok(Json(json!({
        "baseUrl": next.upstream_base_url,
        "model": next.default_model,
        "apiKeyStatus": if next.api_key.trim().is_empty() { "not set" } else { "set" },
    })))
}

async fn test_model_settings(
    State(state): State<AppState>,
    user: AuthUser,
    body: Option<Json<UpdateModelSettingsRequest>>,
) -> AppResult<Json<Value>> {
    if !user.is_admin() {
        return Err(AppError::Forbidden("admin required"));
    }
    let current = state.run_engine.get_llm_config().await;
    let cfg = match body {
        Some(Json(req)) => LlmProxyConfig {
            upstream_base_url: req.base_url.trim().trim_end_matches('/').to_string(),
            default_model: req.model.trim().to_string(),
            api_key: if req.clear_api_key {
                String::new()
            } else if let Some(k) = req
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                k.to_string()
            } else {
                current.api_key
            },
            model_prices: current.model_prices,
        },
        None => current,
    };
    match llm_proxy::test_llm_connection(cfg).await {
        Ok(message) => Ok(Json(json!({ "ok": true, "message": message }))),
        Err(message) => Ok(Json(json!({ "ok": false, "message": message }))),
    }
}

#[derive(Debug, Deserialize)]
struct RefreshQuery {
    #[serde(default)]
    refresh: Option<u8>,
}

#[derive(Deserialize)]
struct LatestUpdateQuery {
    #[serde(default)]
    refresh: Option<bool>,
}

async fn get_latest_node_update(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Query(q): axum::extract::Query<LatestUpdateQuery>,
) -> AppResult<Json<Value>> {
    let can_run = has_any_ops_permission(&state.db, &user, OpsPerm::Run).await?;
    let can_manage = has_any_ops_permission(&state.db, &user, OpsPerm::NodesManage).await?;
    if !can_run && !can_manage {
        return Err(AppError::Forbidden(
            "missing ops.run or ops.nodes.manage permission",
        ));
    }
    let force = q.refresh.unwrap_or(false);
    match crate::ops::node_updates::refresh_and_publish(&state, force).await {
        Ok(meta) => Ok(Json(json!({
            "channel": state.config.update_channel.as_str(),
            "release": meta,
            "error": Value::Null,
        }))),
        Err(err) => Ok(Json(json!({
            "channel": state.config.update_channel.as_str(),
            "release": state.node_updates.get_cached_meta().await,
            "error": err,
        }))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestNodeUpdateBody {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    arch: Option<String>,
}

async fn request_node_self_update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<RequestNodeUpdateBody>,
) -> AppResult<Json<Value>> {
    require_node_permission(&state.db, &user, &id, OpsPerm::NodesManage).await?;
    let online_ids = state.node_registry.online_node_ids().await;
    let node_list = nodes::list_nodes_for_user(&state.db, &user, &online_ids).await?;
    let node = node_list
        .into_iter()
        .find(|n| n.id == id)
        .ok_or(AppError::NotFound("node not found"))?;

    let meta = state
        .node_updates
        .refresh_if_needed(&state.config, false)
        .await
        .map_err(|e| AppError::BadRequest(format!("release metadata unavailable: {e}")))?
        .ok_or(AppError::NotFound(
            "no matching release available on update channel",
        ))?;

    let target_ver = body
        .version
        .as_deref()
        .unwrap_or(&meta.latest_version)
        .trim()
        .trim_start_matches('v')
        .to_string();
    if target_ver != meta.latest_version {
        return Err(AppError::BadRequest(format!(
            "requested version '{target_ver}' is not the cached release '{}'",
            meta.latest_version
        )));
    }
    let cur_ver = if node.agent_version.trim().is_empty() {
        "0.0.0"
    } else {
        node.agent_version.as_str()
    };
    if !astermon_proto::protocol::is_semver_newer(&target_ver, cur_ver)
        .map_err(AppError::BadRequest)?
    {
        return Err(AppError::BadRequest(format!(
            "node is already at '{cur_ver}' (not older than '{target_ver}')"
        )));
    }
    crate::ops::node_updates::check_hub_node_compatibility(env!("CARGO_PKG_VERSION"), &target_ver)
        .map_err(AppError::BadRequest)?;

    let arch = body.arch.as_deref().unwrap_or("x86_64").trim().to_string();
    let asset = meta.assets.get(&arch).ok_or_else(|| {
        AppError::BadRequest(format!("no release tarball cached for arch '{arch}'"))
    })?;

    let outcome = crate::ops::dispatch::dispatch_action(
        crate::ops::dispatch::DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &user,
            run_id: None,
            timeout: crate::ops::dispatch::DEFAULT_ACTION_TIMEOUT,
        },
        &id,
        "node.self_update",
        json!({
            "version": target_ver,
            "sha256": asset.sha256,
        }),
    )
    .await?;

    match outcome {
        crate::ops::dispatch::DispatchOutcome::ApprovalRequired {
            approval_id,
            action_hash,
            risk_level,
            ..
        } => Ok(Json(json!({
            "status": "approval_required",
            "approvalId": approval_id,
            "actionHash": action_hash,
            "riskLevel": risk_level,
            "version": target_ver,
            "sha256": asset.sha256,
        }))),
        crate::ops::dispatch::DispatchOutcome::Executed { .. } => Err(AppError::Internal(
            "node.self_update unexpectedly bypassed approval".into(),
        )),
    }
}

async fn get_node_status(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<RefreshQuery>,
) -> AppResult<Json<Value>> {
    let report =
        fleet_status::fetch_node_status(&state, &user, &id, q.refresh.unwrap_or(0) != 0).await?;
    Ok(Json(json!({ "status": report })))
}

async fn get_fleet_status(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<RefreshQuery>,
) -> AppResult<Json<Value>> {
    let summary =
        fleet_status::fetch_fleet_summary(&state, &user, q.refresh.unwrap_or(0) != 0).await?;
    Ok(Json(json!({ "nodes": summary })))
}

async fn get_fleet_summaries(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<RefreshQuery>,
) -> AppResult<Json<Value>> {
    let items =
        fleet_status::fetch_fleet_summaries(&state, &user, q.refresh.unwrap_or(0) != 0).await?;
    let meta = state.node_updates.get_cached_meta().await;
    let latest_version = meta.as_ref().map(|m| m.latest_version.clone());
    Ok(Json(json!({
        "items": items,
        "hubVersion": env!("CARGO_PKG_VERSION"),
        "channel": state.config.update_channel.as_str(),
        "latestVersion": latest_version,
        "thresholds": crate::ops::attention::AttentionThresholds::public(),
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryQuery {
    range: Option<String>,
}

async fn get_attention(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let snapshot = crate::ops::attention::evaluate_attention_for_user(&state, &user).await?;
    Ok(Json(serde_json::to_value(snapshot).map_err(|e| {
        AppError::internal(format!("attention serialize error: {e}"))
    })?))
}

async fn get_node_history(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> AppResult<Json<Value>> {
    crate::ops::rbac::require_node_permission(&state.db, &user, &id, OpsPerm::Run).await?;
    let range = q.range.as_deref().unwrap_or("1h");
    let ring = fleet_status::get_node_ring_samples(&id).await;
    let hist =
        crate::ops::rollups::query_node_history(&state.db, &id, range, crate::db::now_ms(), &ring)
            .await?;
    Ok(Json(serde_json::to_value(hist).map_err(|e| {
        AppError::internal(format!("history serialize error: {e}"))
    })?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeepToolBody {
    tool: String,
    #[serde(default)]
    args: Value,
}

async fn run_node_deep_tool(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<DeepToolBody>,
) -> AppResult<Json<Value>> {
    let tool = body.tool.trim();
    if !matches!(
        tool,
        "top_processes" | "listening_ports" | "journal_read" | "service_status" | "pm2_status"
    ) {
        return Err(AppError::bad_request(format!(
            "unsupported deep inspection tool '{tool}'"
        )));
    }
    crate::ops::rbac::require_node_permission(&state.db, &user, &id, OpsPerm::Run).await?;

    let online_ids = state.node_registry.online_node_ids().await;
    let node = nodes::list_nodes_for_user(&state.db, &user, &online_ids)
        .await?
        .into_iter()
        .find(|n| n.id == id)
        .ok_or(AppError::NotFound("node not found"))?;

    if !node.agent_version.trim().is_empty()
        && astermon_proto::protocol::is_semver_newer("0.10.0", &node.agent_version).unwrap_or(false)
    {
        return Ok(Json(json!({
            "state": "not_supported",
            "tool": tool,
            "message": format!("Requires agent v0.10.0+ (current: {}).", node.agent_version),
        })));
    }

    if !node.supported_tools.is_empty() && !node.supported_tools.iter().any(|t| t == tool) {
        return Ok(Json(json!({
            "state": "not_allowed_by_policy",
            "tool": tool,
            "message": format!(
                "Blocked by node policy.toml. Add '{tool}' to allowed_tools on the node and restart astermon-node."
            ),
        })));
    }

    let args = if body.args.is_null() {
        json!({})
    } else {
        body.args
    };
    let outcome = crate::ops::dispatch::dispatch_action(
        crate::ops::dispatch::DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &user,
            run_id: None,
            timeout: std::time::Duration::from_secs(12),
        },
        &id,
        tool,
        args,
    )
    .await?;

    match outcome {
        crate::ops::dispatch::DispatchOutcome::Executed {
            action_id,
            action_hash,
            result,
        } => {
            let err_text = result
                .error
                .as_deref()
                .or(result.stderr.as_deref())
                .unwrap_or("");
            if !result.ok && err_text.contains("denied by local policy.toml") {
                return Ok(Json(json!({
                    "state": "not_allowed_by_policy",
                    "tool": tool,
                    "actionId": action_id,
                    "actionHash": action_hash,
                    "message": format!(
                        "Blocked by node policy.toml. Add '{tool}' to allowed_tools on the node and restart astermon-node."
                    ),
                })));
            }
            Ok(Json(json!({
                "state": if result.ok { "ok" } else { "error" },
                "tool": tool,
                "actionId": action_id,
                "actionHash": action_hash,
                "result": result,
            })))
        }
        crate::ops::dispatch::DispatchOutcome::ApprovalRequired { .. } => Err(AppError::internal(
            "unexpected approval requirement for read tool",
        )),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameNodeBody {
    label: String,
}

async fn rename_node(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<RenameNodeBody>,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    require_node_permission(&state.db, &user, &id, OpsPerm::NodesManage).await?;
    let label = nodes::rename_node(&state.db, &id, &body.label).await?;
    let _ = crate::ops::audit::append_audit(
        &state.db,
        crate::ops::audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: Some(&id),
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "node.renamed",
            status: "ok",
            summary: &format!("renamed node {id} to {label}"),
        },
    )
    .await;
    state
        .events
        .publish("ops.node", json!({ "nodeId": id, "label": label }));
    Ok(Json(json!({ "ok": true, "nodeId": id, "label": label })))
}

async fn list_enrollment_tokens(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    let tokens = nodes::list_pending_enrollment_tokens(&state.db).await?;
    Ok(Json(json!({ "tokens": tokens })))
}

async fn delete_enrollment_token(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    nodes::revoke_enrollment_token(&state.db, &id).await?;
    let _ = crate::ops::audit::append_audit(
        &state.db,
        crate::ops::audit::NewAuditEntry {
            user_id: Some(user.id),
            run_id: None,
            node_id: None,
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "enrollment_token.revoked",
            status: "ok",
            summary: &format!("revoked pending enrollment token {id}"),
        },
    )
    .await;
    Ok(Json(json!({ "ok": true, "id": id })))
}

static ROLLOUT_STATE: std::sync::OnceLock<
    tokio::sync::Mutex<Option<crate::ops::node_updates::RolloutState>>,
> = std::sync::OnceLock::new();

fn rollout_store() -> &'static tokio::sync::Mutex<Option<crate::ops::node_updates::RolloutState>> {
    ROLLOUT_STATE.get_or_init(|| tokio::sync::Mutex::new(None))
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StartRolloutBody {
    node_ids: Option<Vec<String>>,
    arch: Option<String>,
}

async fn get_update_rollout(
    State(_state): State<AppState>,
    _user: AuthUser,
) -> AppResult<Json<Value>> {
    let guard = rollout_store().lock().await;
    Ok(Json(json!({ "rollout": guard.as_ref() })))
}

async fn start_update_rollout(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<StartRolloutBody>,
) -> AppResult<Json<Value>> {
    user.require_admin()?;
    let meta = state
        .node_updates
        .refresh_if_needed(&state.config, false)
        .await
        .map_err(|e| AppError::BadRequest(format!("release metadata unavailable: {e}")))?
        .ok_or(AppError::NotFound(
            "no matching release available on update channel",
        ))?;

    crate::ops::node_updates::check_hub_node_compatibility(
        env!("CARGO_PKG_VERSION"),
        &meta.latest_version,
    )
    .map_err(AppError::BadRequest)?;

    let arch = body.arch.as_deref().unwrap_or("x86_64").trim().to_string();
    let asset = meta.assets.get(&arch).ok_or_else(|| {
        AppError::BadRequest(format!("no release tarball cached for arch '{arch}'"))
    })?;

    let online_ids = state.node_registry.online_node_ids().await;
    let all_nodes = nodes::list_nodes_for_user(&state.db, &user, &online_ids).await?;
    let filter_set: Option<std::collections::HashSet<String>> =
        body.node_ids.map(|ids| ids.into_iter().collect());

    let mut eligible = Vec::new();
    for n in all_nodes {
        if n.revoked_at.is_some() || !n.online {
            continue;
        }
        if let Some(ref set) = filter_set {
            if !set.contains(&n.id) {
                continue;
            }
        }
        if !n.supported_tools.iter().any(|t| t == "node.self_update") {
            continue;
        }
        let cur = if n.agent_version.trim().is_empty() {
            "0.0.0"
        } else {
            n.agent_version.as_str()
        };
        if astermon_proto::protocol::is_semver_newer(&meta.latest_version, cur).unwrap_or(false) {
            eligible.push(n);
        }
    }

    if eligible.is_empty() {
        return Err(AppError::bad_request(
            "no eligible online nodes with self-update enabled need updating",
        ));
    }

    let mut items = Vec::with_capacity(eligible.len());
    let now = crate::db::now_ms();
    for (idx, n) in eligible.iter().enumerate() {
        let outcome = crate::ops::dispatch::dispatch_action(
            crate::ops::dispatch::DispatchContext {
                db: &state.db,
                hub_keys: &state.hub_keys,
                registry: &state.node_registry,
                user: &user,
                run_id: None,
                timeout: crate::ops::dispatch::DEFAULT_ACTION_TIMEOUT,
            },
            &n.id,
            "node.self_update",
            json!({
                "version": meta.latest_version,
                "sha256": asset.sha256,
            }),
        )
        .await?;
        let approval_id = match outcome {
            crate::ops::dispatch::DispatchOutcome::ApprovalRequired { approval_id, .. } => {
                approval_id
            }
            crate::ops::dispatch::DispatchOutcome::Executed { .. } => {
                return Err(AppError::Internal(
                    "node.self_update unexpectedly bypassed approval".into(),
                ));
            }
        };
        items.push(crate::ops::node_updates::RolloutNodeItem {
            node_id: n.id.clone(),
            label: n.label.clone(),
            approval_id,
            is_canary: idx == 0,
            stage: "awaiting_approval".to_string(),
            reason: None,
            updated_at: now,
        });
    }

    let rollout = crate::ops::node_updates::RolloutState {
        id: format!("ro_{now}"),
        target_version: meta.latest_version,
        status: "active".to_string(),
        stop_reason: None,
        created_at: now,
        items,
    };
    *rollout_store().lock().await = Some(rollout.clone());
    state.events.publish(
        "ops.rollout",
        json!({ "rolloutId": rollout.id, "status": rollout.status }),
    );
    Ok(Json(json!({ "rollout": rollout })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::node_updates::{RolloutNodeItem, RolloutState};

    #[tokio::test]
    async fn staged_but_never_applied_fails_bounded_and_stops_rollout() {
        let base =
            std::env::temp_dir().join(format!("astermon-ops-su-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let cfg = crate::config::Config::from_parts(
            None,
            crate::config::FileConfig {
                data_dir: Some(base.clone()),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        let state = AppState::new(cfg).await.unwrap();

        let now = crate::db::now_ms();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (1, 'admin', 'hash', 'admin', ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await
        .unwrap();
        for (nid, label) in [("n_canary", "canary-01"), ("n_rest", "web-02")] {
            sqlx::query(
                "INSERT INTO nodes (id, label, status, agent_version, supported_tools, last_seen_at, created_at) VALUES (?, ?, 'enrolled', '0.10.1', '[\"node.self_update\"]', ?, ?)",
            )
            .bind(nid)
            .bind(label)
            .bind(now)
            .bind(now)
            .execute(&state.db)
            .await
            .unwrap();
        }
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let (close_tx, _close_rx) = tokio::sync::watch::channel(false);
        state
            .node_registry
            .register("n_canary", "conn_1".to_string(), tx, close_tx)
            .await;

        for (aid, nid) in [("apr_canary", "n_canary"), ("apr_rest", "n_rest")] {
            sqlx::query(
                "INSERT INTO approvals (id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at) VALUES (?, ?, 'node.self_update', 1, '{\"version\":\"0.10.2\"}', ?, 'high', 1, 'pending', ?, ?)",
            )
            .bind(aid)
            .bind(nid)
            .bind(format!("hash_{aid}"))
            .bind(now)
            .bind(now + 60_000)
            .execute(&state.db)
            .await
            .unwrap();
        }

        *rollout_store().lock().await = Some(RolloutState {
            id: "ro_test_1".to_string(),
            target_version: "0.10.2".to_string(),
            status: "active".to_string(),
            stop_reason: None,
            created_at: now,
            items: vec![
                RolloutNodeItem {
                    node_id: "n_canary".to_string(),
                    label: "canary-01".to_string(),
                    approval_id: "apr_canary".to_string(),
                    is_canary: true,
                    stage: "staged".to_string(),
                    reason: Some("staged update".to_string()),
                    updated_at: now,
                },
                RolloutNodeItem {
                    node_id: "n_rest".to_string(),
                    label: "web-02".to_string(),
                    approval_id: "apr_rest".to_string(),
                    is_canary: false,
                    stage: "awaiting_approval".to_string(),
                    reason: None,
                    updated_at: now,
                },
            ],
        });

        let ok = verify_node_self_update_completion(
            state.clone(),
            "n_canary".to_string(),
            "apr_canary".to_string(),
            "0.10.2".to_string(),
            1,
            std::time::Duration::from_millis(120),
            std::time::Duration::from_millis(20),
        )
        .await;
        assert!(
            !ok,
            "0.10.1 node remaining on 0.10.1 must not verify as success"
        );

        let ro = rollout_store().lock().await.clone().unwrap();
        assert_eq!(ro.status, "stopped");
        assert_eq!(ro.items[0].stage, "failed");
        assert_eq!(ro.items[1].stage, "stopped");
        assert!(
            ro.stop_reason
                .as_deref()
                .unwrap_or("")
                .contains("remained on 0.10.1"),
            "unexpected stop_reason: {:?}",
            ro.stop_reason
        );

        let rest_status: String =
            sqlx::query_scalar("SELECT status FROM approvals WHERE id = 'apr_rest'")
                .fetch_one(&state.db)
                .await
                .unwrap();
        assert_eq!(rest_status, "expired");

        let node_ver: String =
            sqlx::query_scalar("SELECT agent_version FROM nodes WHERE id = 'n_canary'")
                .fetch_one(&state.db)
                .await
                .unwrap();
        assert_eq!(node_ver, "0.10.1");

        let audit_err: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM ops_audit WHERE node_id = 'n_canary' AND event_type = 'node.self_update.verify_failed' AND status = 'error'",
        )
        .fetch_one(&state.db)
        .await
        .unwrap();
        assert_eq!(audit_err, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn create_enrollment_token_writes_audit_entry() {
        use crate::auth::Role;

        let base =
            std::env::temp_dir().join(format!("astermon-ops-etok-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let cfg = crate::config::Config::from_parts(
            None,
            crate::config::FileConfig {
                data_dir: Some(base.clone()),
                ..Default::default()
            },
            |_| None,
        )
        .unwrap();
        let state = AppState::new(cfg).await.unwrap();
        let now = crate::db::now_ms();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (1, 'admin', 'x', 'admin', ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await
        .unwrap();
        let admin = crate::auth::AuthUser {
            id: 1,
            username: "admin".into(),
            display_name: "admin".into(),
            role: Role::Admin,
            session_id: "test".into(),
            quota_bytes: 0,
            must_change_password: false,
        };

        let response = create_enrollment_token(
            State(state.clone()),
            admin,
            Json(CreateEnrollmentTokenRequest {
                label: "test-node".into(),
            }),
        )
        .await
        .unwrap();

        let action: Option<String> = sqlx::query_scalar(
            "SELECT event_type FROM ops_audit WHERE event_type = 'enrollment_token.created' ORDER BY seq DESC LIMIT 1",
        )
        .fetch_optional(&state.db)
        .await
        .unwrap();
        assert_eq!(action.as_deref(), Some("enrollment_token.created"));

        // The enrollment token secret (enr_...) is a bearer credential. It must
        // never be written to the ops_audit ledger, which is hash-chained and
        // broadly readable by operators; the audit row carries only the token id
        // and label.
        let returned_token = response
            .0
            .get("token")
            .and_then(|t| t.as_str())
            .unwrap_or_default()
            .to_string();
        assert!(
            returned_token.starts_with("enr_"),
            "expected raw token in API response, got {returned_token:?}"
        );
        let summary: String = sqlx::query_scalar(
            "SELECT summary FROM ops_audit WHERE event_type = 'enrollment_token.created' ORDER BY seq DESC LIMIT 1",
        )
        .fetch_one(&state.db)
        .await
        .unwrap();
        assert!(!summary.contains(&returned_token));
        assert!(
            !summary.contains("enr_"),
            "audit summary must not contain a token secret: {summary}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
