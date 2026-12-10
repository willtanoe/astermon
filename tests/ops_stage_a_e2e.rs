//! Stage A end-to-end integration test with a real TCP/WSS Astermon Hub
//! and a test-only mock WSS node agent.

use std::{net::SocketAddr, time::Duration};

use astermon_hub::{
    api,
    auth::{password::hash_password, AuthUser, Role},
    config::Config,
    ops::{
        dispatch::{dispatch_action, DispatchContext, DispatchOutcome, DEFAULT_ACTION_TIMEOUT},
        envelope::{verify_envelope_rust, ActionEnvelope},
        rbac::{set_node_scope, OpsPerm},
        wss::{auth_challenge_message, HubOutbound},
    },
    state::AppState,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMsg};

async fn spawn_hub() -> (SocketAddr, AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.data_dir = dir.path().to_path_buf();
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

async fn seed_users(state: &AppState) -> (AuthUser, AuthUser, String, String) {
    let pw1 = hash_password("alice-pass-123").unwrap();
    let pw2 = hash_password("bob-pass-456").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'alice', ?, 'admin', 1, 1),
                (2, 'bob', ?, 'user', 1, 1)",
    )
    .bind(pw1)
    .bind(pw2)
    .execute(&state.db)
    .await
    .unwrap();

    // Create real sessions for HTTP API calls.
    let s1 = astermon_hub::auth::session::create(&state.db, 1, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let s2 = astermon_hub::auth::session::create(&state.db, 2, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let c1 = astermon_hub::auth::csrf::token(&state.secrets, &s1.session_id);
    let c2 = astermon_hub::auth::csrf::token(&state.secrets, &s2.session_id);

    let alice = AuthUser {
        id: 1,
        username: "alice".into(),
        display_name: "Alice".into(),
        role: Role::Admin,
        session_id: s1.session_id,
        quota_bytes: 0,
        must_change_password: false,
    };
    let bob = AuthUser {
        id: 2,
        username: "bob".into(),
        display_name: "Bob".into(),
        role: Role::User,
        session_id: s2.session_id,
        quota_bytes: 0,
        must_change_password: false,
    };
    (
        alice,
        bob,
        format!("{}|{}", s1.token, c1),
        format!("{}|{}", s2.token, c2),
    )
}

fn http_post_json(url: &str, auth: &str, body: Value) -> (u16, Value) {
    let (cookie, csrf) = auth.split_once('|').unwrap();
    let mut resp = ureq::post(url)
        .header("Cookie", &format!("astermon_session={cookie}"))
        .header("x-csrf-token", csrf)
        .header("Content-Type", "application/json")
        .send(&serde_json::to_string(&body).unwrap())
        .unwrap();
    let status = resp.status().as_u16();
    let txt = resp.body_mut().read_to_string().unwrap();
    let val: Value = serde_json::from_str(&txt).unwrap();
    (status, val)
}

fn http_get_json(url: &str, auth: &str) -> (u16, Value) {
    let (cookie, _) = auth.split_once('|').unwrap();
    let mut resp = ureq::get(url)
        .header("Cookie", &format!("astermon_session={cookie}"))
        .call()
        .unwrap();
    let status = resp.status().as_u16();
    let txt = resp.body_mut().read_to_string().unwrap();
    let val: Value = serde_json::from_str(&txt).unwrap();
    (status, val)
}

#[tokio::test]
async fn stage_a_full_wss_dispatch_approval_revoke_and_audit_e2e() {
    let (addr, state, _dir) = spawn_hub().await;
    let (_alice, bob, alice_cookie, bob_cookie) = seed_users(&state).await;
    let base = format!("http://{addr}");

    // 1. Admin creates enrollment token via HTTP API.
    let (st, created) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = alice_cookie.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/enrollment-tokens"),
                &c,
                json!({"label": "edge-01"}),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    let enroll_token = created["token"].as_str().unwrap().to_string();

    // 2. Mock WSS node connects, enrolls, authenticates via challenge-response.
    let node_sk = SigningKey::from_bytes(&[0x77u8; 32]);
    let node_pub_b64 = B64.encode(node_sk.verifying_key().to_bytes());
    let ws_url = format!("ws://{addr}/api/ops/ws");
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();

    ws.send(WsMsg::Text(
        json!({
            "type": "enroll",
            "token": enroll_token,
            "pubkey_b64": node_pub_b64,
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let enrolled_msg: HubOutbound = match ws.next().await.unwrap().unwrap() {
        WsMsg::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected ws frame: {other:?}"),
    };
    let (node_id, hub_pub_b64) = match enrolled_msg {
        HubOutbound::Enrolled {
            node_id,
            hub_pubkey_b64,
            ..
        } => (node_id, hub_pubkey_b64),
        other => panic!("expected Enrolled, got {other:?}"),
    };
    let hub_vk_bytes: [u8; 32] = B64.decode(hub_pub_b64).unwrap().try_into().unwrap();
    let hub_vk = VerifyingKey::from_bytes(&hub_vk_bytes).unwrap();

    ws.send(WsMsg::Text(
        json!({
            "type": "hello",
            "node_id": node_id,
            "agent_version": "0.1.0-mock",
            "supported_tools": ["service_status", "service_restart"]
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let nonce = match serde_json::from_str::<HubOutbound>(
        ws.next().await.unwrap().unwrap().to_text().unwrap(),
    )
    .unwrap()
    {
        HubOutbound::Challenge { nonce, .. } => nonce,
        other => panic!("expected Challenge, got {other:?}"),
    };
    let sig = node_sk.sign(auth_challenge_message(&node_id, &nonce).as_bytes());
    ws.send(WsMsg::Text(
        json!({
            "type": "proof",
            "node_id": node_id,
            "nonce": nonce,
            "signature_b64": B64.encode(sig.to_bytes()),
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let authed: HubOutbound =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(authed, HubOutbound::Authenticated { .. }));

    // Grant bob ops.run and ops.approve on this node.
    set_node_scope(&state.db, "user", bob.id, &node_id, OpsPerm::Run, "allow")
        .await
        .unwrap();
    set_node_scope(
        &state.db,
        "user",
        bob.id,
        &node_id,
        OpsPerm::Approve,
        "allow",
    )
    .await
    .unwrap();
    set_node_scope(
        &state.db,
        "user",
        bob.id,
        &node_id,
        OpsPerm::AuditRead,
        "allow",
    )
    .await
    .unwrap();

    // 3. Verify GET /api/ops/nodes reports online: true.
    let (_, nodes_resp) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = bob_cookie.clone();
        move || http_get_json(&format!("{base}/api/ops/nodes"), &c)
    })
    .await
    .unwrap();
    assert_eq!(nodes_resp["items"][0]["online"], true);

    // 4. Spawn mock node action handler loop for read + mutate.
    let node_task = tokio::spawn(async move {
        let mut saw_revoked = false;
        while let Some(Ok(frame)) = ws.next().await {
            if let WsMsg::Text(t) = frame {
                let msg: HubOutbound = serde_json::from_str(&t).unwrap();
                match msg {
                    HubOutbound::Action { envelope } => {
                        let env: ActionEnvelope = serde_json::from_value(envelope).unwrap();
                        assert!(verify_envelope_rust(&hub_vk, &env));
                        let mut tampered = env.clone();
                        tampered.args = json!({"unit": "evil.service"});
                        assert!(!verify_envelope_rust(&hub_vk, &tampered));

                        let stdout = if env.tool == "service_status" {
                            "nginx active\nDEEPSEEK_API_KEY=sk-1234567890abcdef123456\n"
                        } else {
                            "restarted ok"
                        };
                        ws.send(WsMsg::Text(
                            json!({
                                "type": "result",
                                "action_id": env.action_id,
                                "ok": true,
                                "exit_code": 0,
                                "stdout": stdout,
                                "duration_ms": 7
                            })
                            .to_string()
                            .into(),
                        ))
                        .await
                        .unwrap();
                    }
                    HubOutbound::Revoke { .. } => {
                        saw_revoked = true;
                    }
                    _ => {}
                }
            } else if matches!(frame, WsMsg::Close(_)) {
                break;
            }
        }
        saw_revoked
    });

    // 5. Read tool dispatch -> secret redacted + audited.
    let read_out = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &bob,
            run_id: None,
            timeout: Duration::from_secs(3),
        },
        &node_id,
        "service_status",
        json!({"unit": "nginx.service"}),
    )
    .await
    .unwrap();
    let DispatchOutcome::Executed { result, .. } = read_out else {
        panic!("expected Executed");
    };
    let stdout = result.stdout.unwrap();
    assert!(!stdout.contains("sk-1234567890"));
    assert!(stdout.contains("[REDACTED]"));

    // 6. High-risk mutate requested by bob -> approved by alice (second approver + password).
    let mutate_out = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &bob,
            run_id: None,
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &node_id,
        "service_restart",
        json!({"unit": "nginx.service"}),
    )
    .await
    .unwrap();
    let DispatchOutcome::ApprovalRequired { approval_id, .. } = mutate_out else {
        panic!("expected ApprovalRequired");
    };

    let (st, apr_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = alice_cookie.clone();
        let aid = approval_id.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/approvals/{aid}/decision"),
                &c,
                json!({"decision": "approve", "reason": "approved", "password": "alice-pass-123"}),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(apr_res["status"], "consumed");

    // 7. Verify audit chain via HTTP API.
    let (st, verify_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = bob_cookie.clone();
        move || http_get_json(&format!("{base}/api/ops/audit/verify"), &c)
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(verify_res["valid"], true);
    // The endpoint's own count: three chained rows at this point.
    assert_eq!(verify_res["checkedRows"], 3);
    // Dump the ledger so the count is proven by rows, not argued.
    let rows: Vec<(i64, String, Option<String>, String)> =
        sqlx::query_as("SELECT seq, event_type, tool, summary FROM ops_audit ORDER BY seq")
            .fetch_all(&state.db)
            .await
            .unwrap();
    eprintln!("ops_audit at verify 1: {rows:?}");
    let event_types: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(
        event_types,
        vec!["enrollment_token.created", "tool_read", "tool_mutate"],
        "ledger contents at the first verify must be token, tool run and approval"
    );
    assert_eq!(rows.len(), 3);
    // seq is dense here: the rows are exactly seq 1, 2, 3.
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), vec![1, 2, 3]);

    // 8. Revoke node via HTTP API -> immediate WSS Revoke + Close.
    let (st, rev_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = alice_cookie.clone();
        let nid = node_id.clone();
        move || http_post_json(&format!("{base}/api/ops/nodes/{nid}/revoke"), &c, json!({}))
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(rev_res["ok"], true);

    let saw_revoked = tokio::time::timeout(Duration::from_secs(3), node_task)
        .await
        .unwrap()
        .unwrap();
    assert!(saw_revoked);

    // 9. Corrupt audit row -> /api/ops/audit/verify detects firstBrokenSeq.
    sqlx::query(
        "INSERT INTO ops_audit (ts, event_type, status, summary, prev_hash, hash)
         VALUES (999, 'tamper', 'ok', 'forged', 'BAD_PREV', 'BAD_HASH')",
    )
    .execute(&state.db)
    .await
    .unwrap();

    let (st, verify_bad) = tokio::task::spawn_blocking({
        let base = base.clone();
        let c = bob_cookie.clone();
        move || http_get_json(&format!("{base}/api/ops/audit/verify"), &c)
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(verify_bad["valid"], false);
    // Dump again: four real rows (token, tool run, approval, revoke) plus the
    // forged one. Prove the forged row's seq from the rows themselves.
    let rows2: Vec<(i64, String, Option<String>, String)> =
        sqlx::query_as("SELECT seq, event_type, tool, summary FROM ops_audit ORDER BY seq")
            .fetch_all(&state.db)
            .await
            .unwrap();
    eprintln!("ops_audit at verify 2: {rows2:?}");
    let forged = rows2
        .iter()
        .find(|r| r.1 == "tamper")
        .expect("forged row present");
    assert_eq!(rows2.len(), 5, "four real rows plus the forged row");
    assert_eq!(forged.0, 5, "forged row seq is 5");
    // checked starts at 0 (src/ops/audit.rs:331) and increments after each good
    // row (:384). The forged row at seq 5 fails the prev_hash check first
    // (:351), returning checked_rows as the 4 rows before it.
    assert_eq!(verify_bad["checkedRows"], 4);
    assert_eq!(verify_bad["firstBrokenSeq"], 5);
}
