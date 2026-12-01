//! HTTP API handlers for `/api/ops/*`.

use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    ops::{
        approvals::{self, ApprovalDecisionRequest},
        audit::{self, AuditQuery},
        dispatch::{DispatchContext, DEFAULT_ACTION_TIMEOUT},
        nodes,
        rbac::{has_any_ops_permission, require_node_permission, OpsPerm},
    },
    state::AppState,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/ops/enrollment-tokens", post(create_enrollment_token))
        .route("/api/ops/nodes", get(list_nodes))
        .route("/api/ops/nodes/{id}/revoke", post(revoke_node))
        .route("/api/ops/approvals", get(list_approvals))
        .route("/api/ops/approvals/{id}/decision", post(decide_approval))
        .route("/api/ops/audit", get(list_audit))
        .route("/api/ops/audit/verify", get(verify_audit))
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
    let created = nodes::create_enrollment_token(&state.db, user.id, &req.label).await?;
    Ok(Json(json!(created)))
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
    Ok(Json(json!({ "ok": true, "nodeId": id })))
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
    let items = approvals::list_approvals_for_user(&state.db, &user, q.status.as_deref()).await?;
    Ok(Json(json!({ "items": items })))
}

async fn decide_approval(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<ApprovalDecisionRequest>,
) -> AppResult<Json<Value>> {
    let outcome = approvals::decide_and_execute(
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
    Ok(Json(json!(outcome)))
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
    Ok(Json(json!(res)))
}
