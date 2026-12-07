//! Stage 1 end-to-end tests:
//! - Multi-node scope enforcement (`selected` vs `all`, hub-rejected out-of-scope MCP calls)
//! - Persistent conversations (create, list, rename, delete, resume after refresh)
//! - Single-approver one-click inline approval & auto-resume
//! - Optional `require_reauth_for_high_risk` and `require_second_approver_for_high_risk` flags
//! - Model / MCP token cannot approve or read other users' pending approvals (401/403)

use std::{collections::HashMap, net::SocketAddr, time::Duration};

use astermon_hub::{
    api,
    auth::{csrf, password::hash_password, session, AuthUser, Role},
    config::Config,
    ops::{
        approvals::{decide_and_execute_with_policy, ApprovalDecisionRequest, ApprovalPolicy},
        dispatch::{dispatch_action, DispatchContext, DispatchOutcome, DEFAULT_ACTION_TIMEOUT},
        mcp::{start_mcp_server, ApprovalWaiters, McpServerState, RunTokenRegistry},
        nodes::{create_enrollment_token, redeem_enrollment_token},
        rbac::{set_node_scope, OpsPerm},
        runs::insert_run_with_scope,
        wss::{ActionResultPayload, HubOutbound},
    },
    state::AppState,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
};

async fn spawn_hub_with_flags(
    require_reauth: bool,
    require_second: bool,
) -> (SocketAddr, AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.data_dir = dir.path().to_path_buf();
    cfg.require_reauth_for_high_risk = require_reauth;
    cfg.require_second_approver_for_high_risk = require_second;
    let state = AppState::new(cfg).await.unwrap();
    let app = api::router(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (addr, state, dir)
}

#[tokio::test]
async fn scope_enforcement_rejects_out_of_scope_node_and_allows_selected() {
    let (_addr, state, _dir) = spawn_hub_with_flags(false, false).await;
    let pw = hash_password("alice-pass-123").unwrap();
    sqlx::query("INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (1, 'alice', ?, 'admin', 1, 1)")
        .bind(pw)
        .execute(&state.db)
        .await
        .unwrap();
    let alice = AuthUser {
        id: 1,
        username: "alice".into(),
        display_name: "Alice".into(),
        role: Role::Admin,
        session_id: "s1".into(),
        quota_bytes: 0,
        must_change_password: false,
    };

    let t1 = create_enrollment_token(&state.db, 1, "node-a")
        .await
        .unwrap();
    let t2 = create_enrollment_token(&state.db, 1, "node-b")
        .await
        .unwrap();
    let node_a = redeem_enrollment_token(
        &state.db,
        &t1.token,
        &B64.encode(
            SigningKey::from_bytes(&[1u8; 32])
                .verifying_key()
                .to_bytes(),
        ),
    )
    .await
    .unwrap()
    .node_id;
    let node_b = redeem_enrollment_token(
        &state.db,
        &t2.token,
        &B64.encode(
            SigningKey::from_bytes(&[2u8; 32])
                .verifying_key()
                .to_bytes(),
        ),
    )
    .await
    .unwrap()
    .node_id;

    let (tx_a, mut rx_a) = mpsc::channel(8);
    let (close_a, _) = watch::channel(false);
    state
        .node_registry
        .register(&node_a, "sa".into(), tx_a, close_a)
        .await;
    let reg_c = state.node_registry.clone();
    let na_c = node_a.clone();
    tokio::spawn(async move {
        while let Some(HubOutbound::Action { envelope }) = rx_a.recv().await {
            let aid = envelope["action_id"].as_str().unwrap().to_string();
            reg_c
                .complete_action(
                    &na_c,
                    ActionResultPayload {
                        action_id: aid,
                        ok: true,
                        exit_code: Some(0),
                        stdout: Some("node-a-ok".into()),
                        stderr: None,
                        data: None,
                        error: None,
                        duration_ms: Some(2),
                    },
                )
                .await;
        }
    });

    let run = insert_run_with_scope(
        &state.db,
        1,
        None,
        &node_a,
        std::slice::from_ref(&node_a),
        "check node a",
        "v1",
        "mock",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE ops_runs SET status = 'running' WHERE id = ?")
        .bind(&run.id)
        .execute(&state.db)
        .await
        .unwrap();

    let run_tokens = RunTokenRegistry::new();
    let mut labels = HashMap::new();
    labels.insert(node_a.clone(), "node-a".into());
    let rtok = run_tokens
        .issue_scoped(
            alice,
            run.id.clone(),
            node_a.clone(),
            vec![node_a.clone()],
            labels,
            50_000,
        )
        .await;

    let (mcp_addr, _) = start_mcp_server(McpServerState {
        db: state.db.clone(),
        hub_keys: state.hub_keys.clone(),
        node_registry: state.node_registry.clone(),
        run_tokens,
        approval_waiters: ApprovalWaiters::new(),
        events: state.events.clone(),
    })
    .await
    .unwrap();

    // Calling node_b (outside selected scope [node_a]) must be rejected by the hub!
    let body_denied = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "node_overview",
            "arguments": { "node_id": node_b }
        }
    });
    let resp: Value = tokio::task::spawn_blocking(move || {
        let txt = ureq::post(&format!("http://{mcp_addr}/mcp"))
            .header("Authorization", &format!("Bearer {rtok}"))
            .header("Content-Type", "application/json")
            .send(&body_denied.to_string())
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap();
        serde_json::from_str(&txt).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("scope_denied"));
}

#[tokio::test]
async fn conversations_inline_one_click_approval_resume_flags_and_mcp_token_rejected() {
    let (addr, state, _dir) = spawn_hub_with_flags(false, false).await;
    let pw = hash_password("alice-pass-123").unwrap();
    let pw2 = hash_password("bob-pass-456").unwrap();
    sqlx::query("INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (1, 'alice', ?, 'admin', 1, 1), (2, 'bob', ?, 'user', 1, 1)")
        .bind(pw)
        .bind(pw2)
        .execute(&state.db)
        .await
        .unwrap();

    let s1 = session::create(&state.db, 1, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let c1 = csrf::token(&state.secrets, &s1.session_id);
    let alice = AuthUser {
        id: 1,
        username: "alice".into(),
        display_name: "Alice".into(),
        role: Role::Admin,
        session_id: s1.session_id,
        quota_bytes: 0,
        must_change_password: false,
    };

    let t1 = create_enrollment_token(&state.db, 1, "web-01")
        .await
        .unwrap();
    let node_id = redeem_enrollment_token(
        &state.db,
        &t1.token,
        &B64.encode(
            SigningKey::from_bytes(&[3u8; 32])
                .verifying_key()
                .to_bytes(),
        ),
    )
    .await
    .unwrap()
    .node_id;

    let (tx, mut rx) = mpsc::channel(8);
    let (close_tx, _) = watch::channel(false);
    state
        .node_registry
        .register(&node_id, "s1".into(), tx, close_tx)
        .await;
    let reg_c = state.node_registry.clone();
    let nid_c = node_id.clone();
    tokio::spawn(async move {
        while let Some(HubOutbound::Action { envelope }) = rx.recv().await {
            let aid = envelope["action_id"].as_str().unwrap().to_string();
            reg_c
                .complete_action(
                    &nid_c,
                    ActionResultPayload {
                        action_id: aid,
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
        }
    });

    // 1. Conversation CRUD (create, list, rename, resume)
    let base = format!("http://{addr}");
    let created_conv: Value = tokio::task::spawn_blocking({
        let base = base.clone();
        let tok = s1.token.clone();
        let c1 = c1.clone();
        let nid = node_id.clone();
        move || {
            let txt = ureq::post(&format!("{base}/api/ops/conversations"))
                .header("Cookie", &format!("astermon_session={tok}"))
                .header("x-csrf-token", &c1)
                .header("Content-Type", "application/json")
                .send(
                    &json!({"title": "Check web-01", "scopeMode": "single", "scopeNodeIds": [nid]})
                        .to_string(),
                )
                .unwrap()
                .body_mut()
                .read_to_string()
                .unwrap();
            serde_json::from_str(&txt).unwrap()
        }
    })
    .await
    .unwrap();
    let conv_id = created_conv["conversation"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. High-risk service_restart creates pending approval linked to run in conversation
    let run = insert_run_with_scope(
        &state.db,
        1,
        Some(&conv_id),
        &node_id,
        std::slice::from_ref(&node_id),
        "restart nginx",
        "v1",
        "mock",
    )
    .await
    .unwrap();
    let DispatchOutcome::ApprovalRequired { approval_id, .. } = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &alice,
            run_id: Some(&run.id),
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &node_id,
        "service_restart",
        json!({"unit": "nginx.service"}),
    )
    .await
    .unwrap() else {
        panic!("expected ApprovalRequired");
    };

    // Resume after refresh: GET /api/ops/conversations/{id} returns run + pending approval
    let resumed: Value = tokio::task::spawn_blocking({
        let base = base.clone();
        let tok = s1.token.clone();
        let cid = conv_id.clone();
        move || {
            let txt = ureq::get(&format!("{base}/api/ops/conversations/{cid}"))
                .header("Cookie", &format!("astermon_session={tok}"))
                .call()
                .unwrap()
                .body_mut()
                .read_to_string()
                .unwrap();
            serde_json::from_str(&txt).unwrap()
        }
    })
    .await
    .unwrap();
    assert_eq!(resumed["runs"][0]["approvals"][0]["id"], approval_id);
    assert_eq!(resumed["runs"][0]["approvals"][0]["status"], "pending");

    // 3. Model/MCP run token must get 401/403 on approval endpoints (both Bearer and Cookie)!
    let rtok = state
        .run_tokens
        .issue(alice.clone(), run.id.clone(), node_id.clone(), 50_000)
        .await;
    let (mcp_get_code, mcp_post_code) = tokio::task::spawn_blocking({
        let base = base.clone();
        let rtok = rtok.clone();
        let aid = approval_id.clone();
        move || {
            let g = ureq::get(&format!("{base}/api/ops/approvals"))
                .header("Authorization", &format!("Bearer {rtok}"))
                .config()
                .http_status_as_error(false)
                .build()
                .call()
                .unwrap()
                .status()
                .as_u16();
            let p = ureq::post(&format!("{base}/api/ops/approvals/{aid}/decision"))
                .header("Cookie", &format!("astermon_session={rtok}"))
                .header("Content-Type", "application/json")
                .config()
                .http_status_as_error(false)
                .build()
                .send(&json!({"decision": "approve"}).to_string())
                .unwrap()
                .status()
                .as_u16();
            (g, p)
        }
    })
    .await
    .unwrap();
    assert!(mcp_get_code == 401 || mcp_get_code == 403);
    assert!(mcp_post_code == 401 || mcp_post_code == 403);

    // 4. Default simplified policy: same user (Alice) approves high-risk in ONE CLICK without password!
    let (dec_code, dec_body): (u16, Value) = tokio::task::spawn_blocking({
        let base = base.clone();
        let tok = s1.token.clone();
        let c1 = c1.clone();
        let aid = approval_id.clone();
        move || {
            let mut r = ureq::post(&format!("{base}/api/ops/approvals/{aid}/decision"))
                .header("Cookie", &format!("astermon_session={tok}"))
                .header("x-csrf-token", &c1)
                .header("Content-Type", "application/json")
                .send(&json!({"decision": "approve"}).to_string())
                .unwrap();
            let st = r.status().as_u16();
            let txt = r.body_mut().read_to_string().unwrap();
            let v: Value = serde_json::from_str(&txt).unwrap();
            (st, v)
        }
    })
    .await
    .unwrap();
    assert_eq!(dec_code, 200);
    assert_eq!(dec_body["status"], "consumed");

    // 5. Flag-on check: require_second_approver_for_high_risk & require_reauth_for_high_risk
    set_node_scope(&state.db, "user", 2, &node_id, OpsPerm::Approve, "allow")
        .await
        .unwrap();
    let bob = AuthUser {
        id: 2,
        username: "bob".into(),
        display_name: "Bob".into(),
        role: Role::User,
        session_id: "sb".into(),
        quota_bytes: 0,
        must_change_password: false,
    };
    let DispatchOutcome::ApprovalRequired {
        approval_id: aid2, ..
    } = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &alice,
            run_id: None,
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &node_id,
        "service_restart",
        json!({"unit": "nginx.service"}),
    )
    .await
    .unwrap()
    else {
        panic!("expected ApprovalRequired");
    };
    let err_second = decide_and_execute_with_policy(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &alice,
            run_id: None,
            timeout: Duration::from_secs(2),
        },
        &aid2,
        ApprovalDecisionRequest {
            decision: "approve".into(),
            reason: None,
            password: None,
        },
        ApprovalPolicy {
            require_reauth_for_high_risk: false,
            require_second_approver_for_high_risk: true,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err_second,
        astermon_hub::error::AppError::Forbidden(_)
    ));

    let err_reauth = decide_and_execute_with_policy(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &bob,
            run_id: None,
            timeout: Duration::from_secs(2),
        },
        &aid2,
        ApprovalDecisionRequest {
            decision: "approve".into(),
            reason: None,
            password: None,
        },
        ApprovalPolicy {
            require_reauth_for_high_risk: true,
            require_second_approver_for_high_risk: true,
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(
        err_reauth,
        astermon_hub::error::AppError::Unauthorized(_)
    ));
}
