//! Stage B end-to-end runtime tests:
//! - Mock WSS node + mock OpenAI provider + localhost MCP (`astermon-tools`) + local LLM proxy
//! - Read & Mutate tool calls through MCP with untrusted output wrapping
//! - Approval pause/resume clock, run cancel, token revocation, SSE snapshot, and Web Push subscribe.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use astermon_hub::{
    api,
    auth::{password::hash_password, AuthUser, Role},
    config::Config,
    ops::{
        llm_proxy::LlmProxyConfig,
        rbac::{set_node_scope, OpsPerm},
        runs::insert_run,
        wss::{auth_challenge_message, HubOutbound},
    },
    state::AppState,
};
use axum::{routing::post, Json, Router};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::Mutex};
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
async fn stage_b_mcp_llm_proxy_approval_pause_and_cancel_e2e() {
    let (addr, state, _dir) = spawn_hub().await;
    let (_alice, bob, alice_auth, bob_auth) = seed_users(&state).await;
    let base = format!("http://{addr}");

    // Mock upstream OpenAI provider.
    let llm_calls: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let llm_calls_c = llm_calls.clone();
    let mock_llm = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(v): Json<Value>| {
            let calls = llm_calls_c.clone();
            async move {
                calls.lock().await.push(v);
                Json(json!({
                    "id": "chatcmpl-b",
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": "checked"}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 12, "completion_tokens": 8}
                }))
            }
        }),
    );
    let llm_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_llm_addr = llm_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(llm_listener, mock_llm).await.unwrap();
    });

    state
        .run_engine
        .set_llm_config(LlmProxyConfig {
            upstream_base_url: format!("http://{mock_llm_addr}/v1"),
            api_key: "test-upstream-key".into(),
            default_model: "mock-model".into(),
            model_prices: std::collections::HashMap::from([(
                "mock-model".into(),
                astermon_hub::config::ModelPrice {
                    input_per_million: 0.1,
                    output_per_million: 0.2,
                },
            )]),
        })
        .await;

    // 1. Enroll and authenticate mock WSS node.
    let (_, created) = tokio::task::spawn_blocking({
        let base = base.clone();
        let a = alice_auth.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/enrollment-tokens"),
                &a,
                json!({"label": "app-01"}),
            )
        }
    })
    .await
    .unwrap();
    let enroll_token = created["token"].as_str().unwrap().to_string();

    let node_sk = SigningKey::from_bytes(&[0x55u8; 32]);
    let node_pub_b64 = B64.encode(node_sk.verifying_key().to_bytes());
    let (mut ws, _) = connect_async(format!("ws://{addr}/api/ops/ws"))
        .await
        .unwrap();
    ws.send(WsMsg::Text(
        json!({"type": "enroll", "token": enroll_token, "pubkey_b64": node_pub_b64})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let node_id = match serde_json::from_str::<HubOutbound>(
        ws.next().await.unwrap().unwrap().to_text().unwrap(),
    )
    .unwrap()
    {
        HubOutbound::Enrolled { node_id, .. } => node_id,
        other => panic!("expected Enrolled, got {other:?}"),
    };

    ws.send(WsMsg::Text(
        json!({"type": "hello", "node_id": node_id, "agent_version": "0.1.0-mock", "supported_tools": ["service_status", "service_restart"]})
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
        json!({"type": "proof", "node_id": node_id, "nonce": nonce, "signature_b64": B64.encode(sig.to_bytes())})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let authed: HubOutbound =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert!(matches!(authed, HubOutbound::Authenticated { .. }));

    // Grant bob ops.run and alice ops.approve already via admin.
    set_node_scope(&state.db, "user", bob.id, &node_id, OpsPerm::Run, "allow")
        .await
        .unwrap();

    // Mock node action responder loop.
    tokio::spawn(async move {
        while let Some(Ok(frame)) = ws.next().await {
            if let WsMsg::Text(t) = frame {
                if let Ok(HubOutbound::Action { envelope }) = serde_json::from_str(&t) {
                    let action_id = envelope["action_id"].as_str().unwrap().to_string();
                    let _ = ws
                        .send(WsMsg::Text(
                            json!({
                                "type": "result",
                                "action_id": action_id,
                                "ok": true,
                                "exit_code": 0,
                                "stdout": "ok-from-node",
                                "duration_ms": 5
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                }
            }
        }
    });

    // 2. Test Web Push subscribe endpoint.
    let (st, sub_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let a = alice_auth.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/push/subscribe"),
                &a,
                json!({
                    "endpoint": "https://push.example.test/alice",
                    "keys": {"p256dh": "k1", "auth": "k2"}
                }),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert!(sub_res["subscription"]["id"].as_str().is_some());

    // 3. Start localhost MCP + LLM proxy servers and insert a run row.
    let (mcp_addr, llm_addr) = state.run_engine.ensure_servers(&state).await.unwrap();
    let run = insert_run(
        &state.db,
        bob.id,
        &node_id,
        "Check and restart nginx",
        "v1",
        "mock-model",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE ops_runs SET status = 'running', started_at = 1000 WHERE id = ?")
        .bind(&run.id)
        .execute(&state.db)
        .await
        .unwrap();

    let run_token = state
        .run_tokens
        .issue(bob.clone(), run.id.clone(), node_id.clone(), 50_000)
        .await;

    // 4. Call MCP tools/list -> 15 tools, no shell_command.
    let list_res = tokio::task::spawn_blocking({
        let tok = run_token.clone();
        move || {
            let mut r = ureq::post(&format!("http://{mcp_addr}/mcp"))
                .header("Authorization", &format!("Bearer {tok}"))
                .header("Content-Type", "application/json")
                .send(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string())
                .unwrap();
            let s = r.body_mut().read_to_string().unwrap();
            serde_json::from_str::<Value>(&s).unwrap()
        }
    })
    .await
    .unwrap();
    let tools = list_res["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 17);
    assert!(tools.iter().all(|t| t["name"] != "shell_command"));

    // 5. Call MCP tools/call (read: service_status) -> untrusted wrapper.
    let read_res = tokio::task::spawn_blocking({
        let tok = run_token.clone();
        move || {
            let mut r = ureq::post(&format!("http://{mcp_addr}/mcp"))
                .header("Authorization", &format!("Bearer {tok}"))
                .header("Content-Type", "application/json")
                .send(
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/call",
                        "params": {"name": "service_status", "arguments": {"unit": "nginx.service"}}
                    })
                    .to_string(),
                )
                .unwrap();
            let s = r.body_mut().read_to_string().unwrap();
            serde_json::from_str::<Value>(&s).unwrap()
        }
    })
    .await
    .unwrap();
    let txt = read_res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("[UNTRUSTED_NODE_OUTPUT"));
    assert!(txt.contains("ok-from-node"));

    // 6. Call LLM proxy with run token -> forwards, records tokens on ops_runs.
    let llm_status = tokio::task::spawn_blocking({
        let tok = run_token.clone();
        move || {
            ureq::post(&format!("http://{llm_addr}/v1/chat/completions"))
                .header("Authorization", &format!("Bearer {tok}"))
                .header("Content-Type", "application/json")
                .send(
                    &json!({
                        "model": "mock-model",
                        "messages": [{"role": "user", "content": "status?"}]
                    })
                    .to_string(),
                )
                .unwrap()
                .status()
                .as_u16()
        }
    })
    .await
    .unwrap();
    assert_eq!(llm_status, 200);

    // 7. Call MCP tools/call (mutate: service_restart) in background -> pauses run for approval -> alice approves -> resumes & finishes.
    let mut_task = tokio::task::spawn_blocking({
        let tok = run_token.clone();
        move || {
            let mut r = ureq::post(&format!("http://{mcp_addr}/mcp"))
                .header("Authorization", &format!("Bearer {tok}"))
                .header("Content-Type", "application/json")
                .send(
                    &json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {"name": "service_restart", "arguments": {"unit": "nginx.service"}}
                    })
                    .to_string(),
                )
                .unwrap();
            let s = r.body_mut().read_to_string().unwrap();
            serde_json::from_str::<Value>(&s).unwrap()
        }
    });

    // Wait until run enters waiting_approval.
    let mut approval_id = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let row: Option<(String,)> =
            sqlx::query_as("SELECT id FROM approvals WHERE run_id = ? AND status = 'pending'")
                .bind(&run.id)
                .fetch_optional(&state.db)
                .await
                .unwrap();
        if let Some((aid,)) = row {
            approval_id = Some(aid);
            break;
        }
    }
    let aid = approval_id.expect("expected pending approval for run");

    let (st, dec_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let a = alice_auth.clone();
        let aid = aid.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/approvals/{aid}/decision"),
                &a,
                json!({"decision": "approve", "password": "alice-pass-123"}),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(dec_res["status"], "consumed");

    let mut_res = tokio::time::timeout(Duration::from_secs(5), mut_task)
        .await
        .unwrap()
        .unwrap();
    assert!(mut_res["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("ok-from-node"));

    // 8. GET /api/ops/runs/{id} reflects steps & token usage.
    let (st, run_detail) = tokio::task::spawn_blocking({
        let base = base.clone();
        let b = bob_auth.clone();
        let rid = run.id.clone();
        move || http_get_json(&format!("{base}/api/ops/runs/{rid}"), &b)
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(run_detail["run"]["inputTokens"], 12);
    assert_eq!(run_detail["run"]["outputTokens"], 8);
    assert!(run_detail["steps"].as_array().unwrap().len() >= 4);

    // 9. Cancel run via API -> transitions to cancelled.
    let (st, cancel_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let b = bob_auth.clone();
        let rid = run.id.clone();
        move || http_post_json(&format!("{base}/api/ops/runs/{rid}/cancel"), &b, json!({}))
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(cancel_res["run"]["status"], "cancelled");
}

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn regression_run_completes_when_sidecar_hangs_after_final_turn() {
    let _env_guard = ENV_LOCK.lock().await;
    let (_tmp, state, _addr) = spawn_hub().await;
    let (admin, _, _, _) = seed_users(&state).await;

    sqlx::query("INSERT INTO nodes (id, label, status, created_at) VALUES ('node_hang', 'hang-node', 'enrolled', 1)")
        .execute(&state.db)
        .await
        .unwrap();
    let (node_tx, _node_rx) = tokio::sync::mpsc::channel(4);
    let (rev_tx, _rev_rx) = tokio::sync::watch::channel(false);
    state
        .node_registry
        .register("node_hang", "hang-node".into(), node_tx, rev_tx)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let fake_oc = dir.path().join("fake-opencode");
    std::fs::write(
        &fake_oc,
        r#"#!/usr/bin/env bash
if [ "$1" = "--version" ]; then
  echo "opencode 2.4.3"
  exit 0
fi
printf '{"type":"step_start","part":{"type":"step-start"}}\n'
printf '{"type":"text","part":{"type":"text","text":"Final diagnostic summary."}}\n'
printf '{"type":"step_finish","part":{"reason":"stop","tokens":{"total":42}}}\n'
sleep 30
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_oc, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    unsafe {
        std::env::set_var("ASTERMON_OPENCODE_BIN", &fake_oc);
        std::env::set_var("ASTERMON_SIDECAR_FINAL_TURN_GRACE_MS", "250");
    }

    let run = state
        .run_engine
        .start_run(
            &state,
            &admin,
            astermon_hub::ops::run_engine::StartRunRequest {
                conversation_id: None,
                node_id: Some("node_hang".into()),
                scope_mode: Some("single".into()),
                scope_node_ids: None,
                prompt: "diagnose".into(),
                model: Some("opencode/glm-5.3-flash-free".into()),
            },
        )
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut final_status = String::new();
    let mut final_summary = None;
    while tokio::time::Instant::now() < deadline {
        let cur = astermon_hub::ops::runs::get_run_by_id(&state.db, &run.id)
            .await
            .unwrap()
            .unwrap();
        final_status = cur.status.clone();
        final_summary = cur.final_summary.clone();
        if final_status == "completed" || final_status == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    unsafe {
        std::env::remove_var("ASTERMON_OPENCODE_BIN");
        std::env::remove_var("ASTERMON_SIDECAR_FINAL_TURN_GRACE_MS");
    }

    assert_eq!(
        final_status, "completed",
        "run stayed in '{final_status}' past 5s bound after final turn"
    );
    assert_eq!(final_summary.as_deref(), Some("Final diagnostic summary."));
}

#[tokio::test]
async fn regression_run_timeout_kills_process_group_and_audits() {
    let _env_guard = ENV_LOCK.lock().await;
    let (_tmp, state, _addr) = spawn_hub().await;
    let (admin, _, _, _) = seed_users(&state).await;

    sqlx::query(
        "INSERT INTO nodes (id, label, status, created_at) VALUES ('node_to', 'to-node', 'enrolled', 1)",
    )
    .execute(&state.db)
    .await
    .unwrap();
    let (node_tx, _node_rx) = tokio::sync::mpsc::channel(4);
    let (rev_tx, _rev_rx) = tokio::sync::watch::channel(false);
    state
        .node_registry
        .register("node_to", "to-node".into(), node_tx, rev_tx)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("child.pid");
    let fake_oc = dir.path().join("fake-opencode-timeout");
    std::fs::write(
        &fake_oc,
        format!(
            "#!/usr/bin/env bash\nif [ \"$1\" = \"--version\" ]; then\n  echo \"opencode 2.4.3\"\n  exit 0\nfi\nsleep 60 &\necho $! > \"{}\"\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_oc, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    unsafe {
        std::env::set_var("ASTERMON_OPENCODE_BIN", &fake_oc);
        std::env::set_var("ASTERMON_RUN_TIMEOUT_SECS", "1");
    }

    let run = state
        .run_engine
        .start_run(
            &state,
            &admin,
            astermon_hub::ops::run_engine::StartRunRequest {
                conversation_id: None,
                node_id: Some("node_to".into()),
                scope_mode: Some("single".into()),
                scope_node_ids: None,
                prompt: "hang forever".into(),
                model: Some("opencode/glm-5.3-flash-free".into()),
            },
        )
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut final_status = String::new();
    let mut final_error = None;
    while tokio::time::Instant::now() < deadline {
        let cur = astermon_hub::ops::runs::get_run_by_id(&state.db, &run.id)
            .await
            .unwrap()
            .unwrap();
        final_status = cur.status.clone();
        final_error = cur.error.clone();
        if final_status == "failed" || final_status == "completed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    unsafe {
        std::env::remove_var("ASTERMON_OPENCODE_BIN");
        std::env::remove_var("ASTERMON_RUN_TIMEOUT_SECS");
    }

    assert_eq!(final_status, "failed");
    assert_eq!(final_error.as_deref(), Some("run_timeout"));

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ops_audit WHERE run_id = ? AND event_type = 'run_timeout' AND status = 'failed'",
    )
    .bind(&run.id)
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_eq!(audit_count, 1, "run_timeout audit row must be written");

    if let Ok(pid_str) = std::fs::read_to_string(&pid_file) {
        if let Ok(pid) = pid_str.trim().parse::<i32>() {
            tokio::time::sleep(Duration::from_millis(100)).await;
            #[cfg(unix)]
            {
                let alive = unsafe { libc::kill(pid, 0) } == 0;
                assert!(
                    !alive,
                    "grandchild pid {pid} must be killed with process group"
                );
            }
        }
    }
}

#[tokio::test]
async fn regression_idle_watchdog_kills_stalled_sidecar_and_audits() {
    let _env_guard = ENV_LOCK.lock().await;
    let (_tmp, state, _addr) = spawn_hub().await;
    let (admin, _, _, _) = seed_users(&state).await;

    sqlx::query(
        "INSERT INTO nodes (id, label, status, created_at) VALUES ('node_idle', 'idle-node', 'enrolled', 1)",
    )
    .execute(&state.db)
    .await
    .unwrap();
    let (node_tx, _node_rx) = tokio::sync::mpsc::channel(4);
    let (rev_tx, _rev_rx) = tokio::sync::watch::channel(false);
    state
        .node_registry
        .register("node_idle", "idle-node".into(), node_tx, rev_tx)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let fake_oc = dir.path().join("fake-opencode-idle");
    std::fs::write(
        &fake_oc,
        "#!/usr/bin/env bash\nif [ \"$1\" = \"--version\" ]; then\n  echo \"opencode 2.4.3\"\n  exit 0\nfi\nprintf '{\"type\":\"step_start\",\"part\":{\"type\":\"step-start\"}}\\n'\nsleep 60\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_oc, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    unsafe {
        std::env::set_var("ASTERMON_OPENCODE_BIN", &fake_oc);
        std::env::set_var("ASTERMON_SIDECAR_IDLE_SECS", "1");
    }

    let run = state
        .run_engine
        .start_run(
            &state,
            &admin,
            astermon_hub::ops::run_engine::StartRunRequest {
                conversation_id: None,
                node_id: Some("node_idle".into()),
                scope_mode: Some("single".into()),
                scope_node_ids: None,
                prompt: "idle stall".into(),
                model: Some("opencode/glm-5.3-flash-free".into()),
            },
        )
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut final_status = String::new();
    let mut final_error = None;
    while tokio::time::Instant::now() < deadline {
        let cur = astermon_hub::ops::runs::get_run_by_id(&state.db, &run.id)
            .await
            .unwrap()
            .unwrap();
        final_status = cur.status.clone();
        final_error = cur.error.clone();
        if final_status == "failed" || final_status == "completed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    unsafe {
        std::env::remove_var("ASTERMON_OPENCODE_BIN");
        std::env::remove_var("ASTERMON_SIDECAR_IDLE_SECS");
    }

    assert_eq!(final_status, "failed");
    assert_eq!(final_error.as_deref(), Some("sidecar_stalled"));
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ops_audit WHERE run_id = ? AND event_type = 'sidecar_stalled' AND status = 'failed'",
    )
    .bind(&run.id)
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert_eq!(audit_count, 1);
}

#[tokio::test]
async fn regression_idle_watchdog_does_not_kill_pending_approval_or_slow_tool() {
    let _env_guard = ENV_LOCK.lock().await;
    let (_tmp, state, _addr) = spawn_hub().await;
    let (admin, _, _, _) = seed_users(&state).await;

    sqlx::query(
        "INSERT INTO nodes (id, label, status, created_at) VALUES ('node_slow', 'slow-node', 'enrolled', 1)",
    )
    .execute(&state.db)
    .await
    .unwrap();
    let (node_tx, _node_rx) = tokio::sync::mpsc::channel(4);
    let (rev_tx, _rev_rx) = tokio::sync::watch::channel(false);
    state
        .node_registry
        .register("node_slow", "slow-node".into(), node_tx, rev_tx)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let fake_oc = dir.path().join("fake-opencode-slow");
    std::fs::write(
        &fake_oc,
        "#!/usr/bin/env bash\nif [ \"$1\" = \"--version\" ]; then\n  echo \"opencode 2.4.3\"\n  exit 0\nfi\nprintf '{\"type\":\"step_start\",\"part\":{\"type\":\"step-start\"}}\\n'\nsleep 2.5\nprintf '{\"type\":\"text\",\"part\":{\"type\":\"text\",\"text\":\"Slow tool finished.\"}}\\n'\nprintf '{\"type\":\"step_finish\",\"part\":{\"reason\":\"stop\",\"tokens\":{\"total\":10}}}\\n'\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_oc, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    unsafe {
        std::env::set_var("ASTERMON_OPENCODE_BIN", &fake_oc);
        std::env::set_var("ASTERMON_SIDECAR_IDLE_SECS", "1");
    }

    let run = state
        .run_engine
        .start_run(
            &state,
            &admin,
            astermon_hub::ops::run_engine::StartRunRequest {
                conversation_id: None,
                node_id: Some("node_slow".into()),
                scope_mode: Some("single".into()),
                scope_node_ids: None,
                prompt: "slow tool".into(),
                model: Some("opencode/glm-5.3-flash-free".into()),
            },
        )
        .await
        .unwrap();

    // Hold an in-flight guard (simulating slow MCP/LLM call) and pending approval (paused_at) for 2.2s (> 1s idle limit).
    let guard = state.run_tokens.begin_in_flight(&run.id);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    sqlx::query("UPDATE ops_runs SET paused_at = 1, status = 'waiting_approval' WHERE id = ?")
        .bind(&run.id)
        .execute(&state.db)
        .await
        .unwrap();
    drop(guard);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    sqlx::query("UPDATE ops_runs SET paused_at = NULL, status = 'running' WHERE id = ?")
        .bind(&run.id)
        .execute(&state.db)
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut final_status = String::new();
    while tokio::time::Instant::now() < deadline {
        let cur = astermon_hub::ops::runs::get_run_by_id(&state.db, &run.id)
            .await
            .unwrap()
            .unwrap();
        final_status = cur.status.clone();
        if final_status == "completed" || final_status == "failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    unsafe {
        std::env::remove_var("ASTERMON_OPENCODE_BIN");
        std::env::remove_var("ASTERMON_SIDECAR_IDLE_SECS");
    }

    assert_eq!(
        final_status, "completed",
        "idle watchdog must not kill run during in-flight work or pending approval"
    );
}

#[tokio::test]
async fn regression_startup_recovery_marks_running_and_waiting_approval_failed_and_never_reruns_mutates(
) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.data_dir = dir.path().to_path_buf();

    let (user_id, run_running_id, run_waiting_id, run_queued_id, apr_id) = {
        let state = AppState::new(cfg.clone()).await.unwrap();
        let pw = hash_password("Recovery-Pass-123!").unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'rec_admin', ?, 'admin', 1, 1)",
        )
        .bind(pw)
        .execute(&state.db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO nodes (id, label, status, created_at)
             VALUES ('node_rec', 'rec-node', 'enrolled', 1000)",
        )
        .execute(&state.db)
        .await
        .unwrap();

        let r_running = astermon_hub::ops::runs::insert_run(
            &state.db,
            1,
            "node_rec",
            "restart nginx",
            "v1",
            "mock",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE ops_runs SET status = 'running' WHERE id = ?")
            .bind(&r_running.id)
            .execute(&state.db)
            .await
            .unwrap();

        let r_waiting = astermon_hub::ops::runs::insert_run(
            &state.db,
            1,
            "node_rec",
            "restart nginx",
            "v1",
            "mock",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE ops_runs SET status = 'waiting_approval' WHERE id = ?")
            .bind(&r_waiting.id)
            .execute(&state.db)
            .await
            .unwrap();
        astermon_hub::ops::runs::append_step(
            &state.db,
            &r_waiting.id,
            "approval_wait",
            Some("service_restart"),
            None,
            None,
            Some("apr_rec_1"),
            "waiting_approval",
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO approvals
             (id, run_id, node_id, tool, tool_version, args_json, action_hash, risk_level, requested_by, status, created_at, expires_at)
             VALUES ('apr_rec_1', ?, 'node_rec', 'service_restart', 1, '{}', 'hash1', 'high', 1, 'pending', 1000, 9999999999999)",
        )
        .bind(&r_waiting.id)
        .execute(&state.db)
        .await
        .unwrap();

        let r_queued =
            astermon_hub::ops::runs::insert_run(&state.db, 1, "node_rec", "overview", "v1", "mock")
                .await
                .unwrap();
        (
            1i64,
            r_running.id,
            r_waiting.id,
            r_queued.id,
            "apr_rec_1".to_string(),
        )
    };

    // Simulate hub restart by constructing a fresh AppState on the same DB.
    let state2 = AppState::new(cfg).await.unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;

    let r_run = astermon_hub::ops::runs::get_run_by_id(&state2.db, &run_running_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r_run.status, "failed");
    assert_eq!(r_run.error.as_deref(), Some("hub_restarted"));

    let r_wait = astermon_hub::ops::runs::get_run_by_id(&state2.db, &run_waiting_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r_wait.status, "failed");
    assert_eq!(r_wait.error.as_deref(), Some("hub_restarted"));

    let apr_status: String = sqlx::query_scalar("SELECT status FROM approvals WHERE id = ?")
        .bind(&apr_id)
        .fetch_one(&state2.db)
        .await
        .unwrap();
    assert_eq!(apr_status, "expired");

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ops_audit WHERE event_type = 'hub_restarted' AND user_id = ?",
    )
    .bind(user_id)
    .fetch_one(&state2.db)
    .await
    .unwrap();
    assert!(audit_count >= 2, "expected hub_restarted audit rows");

    // Queued run with 0 steps was re-enqueued (and without opencode binary in temp env, failed cleanly instead of staying queued forever).
    let r_q = astermon_hub::ops::runs::get_run_by_id(&state2.db, &run_queued_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        r_q.status, "queued",
        "queued run must not stay queued forever after restart"
    );
}

#[tokio::test]
async fn regression_sse_run_events_sets_no_buffer_headers_and_enforces_auth() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.bind = "127.0.0.1:0".parse().unwrap();
    cfg.data_dir = dir.path().to_path_buf();
    let state = AppState::new(cfg).await.unwrap();

    let pw1 = hash_password("Sse-Owner-Pass-123!").unwrap();
    let pw2 = hash_password("Sse-Other-Pass-123!").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'sse_owner', ?, 'user', 1, 1),
                (2, 'sse_other', ?, 'user', 1, 1)",
    )
    .bind(pw1)
    .bind(pw2)
    .execute(&state.db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO nodes (id, label, status, created_at)
         VALUES ('node_sse', 'sse-node', 'enrolled', 1000)",
    )
    .execute(&state.db)
    .await
    .unwrap();

    let run =
        astermon_hub::ops::runs::insert_run(&state.db, 1, "node_sse", "overview", "v1", "mock")
            .await
            .unwrap();

    let s1 = astermon_hub::auth::session::create(&state.db, 1, 3600, "127.0.0.1", "ua")
        .await
        .unwrap();
    let s2 = astermon_hub::auth::session::create(&state.db, 2, 3600, "127.0.0.1", "ua")
        .await
        .unwrap();

    let app = astermon_hub::api::router(state.clone());

    // Owner gets 200 + no-cache + X-Accel-Buffering: no
    let resp_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/ops/runs/{}/events", run.id))
                .header("cookie", format!("astermon_session={}", s1.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ok.status(), axum::http::StatusCode::OK);
    assert_eq!(
        resp_ok
            .headers()
            .get("x-accel-buffering")
            .and_then(|v| v.to_str().ok()),
        Some("no")
    );
    assert!(resp_ok
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("no-cache"));

    // Unauthorized user without ops.run on node_sse gets 403
    let resp_forbidden = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/ops/runs/{}/events", run.id))
                .header("cookie", format!("astermon_session={}", s2.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_forbidden.status(), axum::http::StatusCode::FORBIDDEN);
}

#[test]
fn regression_local_node_installer_token_dir_permissions_and_cleanup() {
    let install_sh = std::fs::read_to_string("installer/install.sh").unwrap();
    // Regression: $ASTERMON_TMP is mktemp -d (0700 root:root), so astermon-node
    // cannot traverse it. The token file must live in /var/lib/astermon-node.
    assert!(
        !install_sh.contains("$ASTERMON_TMP/local-node.tok"),
        "local-node token must not be written under root-only ASTERMON_TMP"
    );
    assert!(
        install_sh.contains("/var/lib/astermon-node/.local-node.tok"),
        "local-node token must live in astermon-node state dir"
    );
    assert!(
        install_sh.contains("ASTERMON_LOCAL_TOK_FILE")
            && install_sh.contains("rm -f -- \"$ASTERMON_LOCAL_TOK_FILE\""),
        "astermon_cleanup trap must remove ASTERMON_LOCAL_TOK_FILE on every error path"
    );
}

#[test]
fn regression_install_node_verifies_checksum_and_aborts_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let tarball = dir.path().join("astermon-node-test.tar.gz");
    std::fs::write(&tarball, b"not-a-real-tarball").unwrap();
    let sha_file = dir.path().join("astermon-node-test.tar.gz.sha256");
    std::fs::write(
        &sha_file,
        "0000000000000000000000000000000000000000000000000000000000000000  astermon-node-test.tar.gz\n",
    )
    .unwrap();

    let install_dir = dir.path().join("opt");
    let config_dir = dir.path().join("etc");
    let state_dir = dir.path().join("var");
    let unit_dir = dir.path().join("unit");

    let out = std::process::Command::new("bash")
        .arg("deploy/install-node.sh")
        .args(["--hub-url", "http://127.0.0.1:8270"])
        .args(["--tarball", tarball.to_str().unwrap()])
        .args(["--token", "enr_dummy"])
        .args(["--install-dir", install_dir.to_str().unwrap()])
        .args(["--config-dir", config_dir.to_str().unwrap()])
        .args(["--state-dir", state_dir.to_str().unwrap()])
        .args(["--unit-dir", unit_dir.to_str().unwrap()])
        .output()
        .unwrap();

    assert!(!out.status.success(), "tampered checksum must abort");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Checksum verification failed"),
        "expected checksum failure message, got: {stderr}"
    );
    assert!(!install_dir.exists(), "must leave nothing installed");
    assert!(!config_dir.exists(), "must leave no config installed");
    assert!(!state_dir.exists(), "must leave no state dir created");
    assert!(!unit_dir.exists(), "must leave no systemd unit installed");

    // Also verify missing checksum fails closed
    std::fs::remove_file(&sha_file).unwrap();
    let out_missing = std::process::Command::new("bash")
        .arg("deploy/install-node.sh")
        .args(["--hub-url", "http://127.0.0.1:8270"])
        .args(["--tarball", tarball.to_str().unwrap()])
        .args(["--token", "enr_dummy"])
        .args(["--install-dir", install_dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out_missing.status.success(), "missing checksum must abort");
    assert!(
        String::from_utf8_lossy(&out_missing.stderr).contains("Checksum verification failed"),
        "expected fail-closed checksum error"
    );
    assert!(!install_dir.exists());
}

#[test]
fn regression_install_node_creates_missing_custom_unit_dir() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pkg").join("astermon-node-test");
    std::fs::create_dir_all(&pkg).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fake_node = pkg.join("astermon-node");
        std::fs::write(
            &fake_node,
            "#!/bin/sh\nif [ \"$1\" = \"enroll\" ]; then\n  while [ $# -gt 0 ]; do\n    if [ \"$1\" = \"--state-dir\" ]; then touch \"$2/identity.json\"; fi\n    shift\n  done\nfi\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_node, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::copy(
        "deploy/astermon-node.service",
        pkg.join("astermon-node.service"),
    )
    .unwrap();
    std::fs::copy(
        "deploy/policy.toml.example",
        pkg.join("policy.toml.example"),
    )
    .unwrap();

    let tarball = dir.path().join("astermon-node-test.tar.gz");
    let tar_status = std::process::Command::new("tar")
        .args([
            "-czf",
            tarball.to_str().unwrap(),
            "-C",
            dir.path().join("pkg").to_str().unwrap(),
            "astermon-node-test",
        ])
        .status()
        .unwrap();
    assert!(tar_status.success());

    let is_root = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false);
    let has_sudo = !is_root
        && std::process::Command::new("sudo")
            .args(["-n", "true"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    if !is_root && !has_sudo {
        // Unprivileged environment without passwordless sudo cannot exercise root-only install-node.sh
        return;
    }

    let install_dir = dir.path().join("opt");
    let config_dir = dir.path().join("etc");
    let state_dir = dir.path().join("var");
    let unit_dir = dir.path().join("nested").join("missing").join("unit");
    assert!(!unit_dir.exists());

    let mut cmd = if is_root {
        let mut c = std::process::Command::new("bash");
        c.arg("deploy/install-node.sh");
        c
    } else {
        let mut c = std::process::Command::new("sudo");
        c.args(["-n", "bash", "deploy/install-node.sh"]);
        c
    };

    let out = cmd
        .args(["--hub-url", "http://127.0.0.1:8270"])
        .args(["--tarball", tarball.to_str().unwrap()])
        .args(["--skip-checksum", "--skip-service"])
        .args(["--token", "enr_dummy"])
        .args(["--user", "root"])
        .args(["--install-dir", install_dir.to_str().unwrap()])
        .args(["--config-dir", config_dir.to_str().unwrap()])
        .args(["--state-dir", state_dir.to_str().unwrap()])
        .args(["--unit-dir", unit_dir.to_str().unwrap()])
        .output()
        .unwrap();

    let unit_file = unit_dir.join("astermon-node.service");
    let unit_ok = unit_file.exists();
    let unit_body = std::fs::read_to_string(&unit_file).unwrap_or_default();

    if has_sudo {
        let _ = std::process::Command::new("sudo")
            .args(["-n", "rm", "-rf", dir.path().to_str().unwrap()])
            .status();
    }

    assert!(
        out.status.success(),
        "install-node.sh failed with custom missing unit-dir: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(unit_ok, "custom unit file was not created at {unit_file:?}");
    assert!(
        unit_body.contains(install_dir.to_str().unwrap()),
        "unit file should reference custom install dir"
    );
}
