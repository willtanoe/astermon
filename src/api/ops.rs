//! HTTP API handlers for `/api/ops/*`.

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    ops::{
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
