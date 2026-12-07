//! End-to-end integration test pairing a real Astermon Hub (`api::router`)
//! with the real `astermon-node` daemon (`astermon_node::client::{enroll, run_daemon}`).

use std::{net::SocketAddr, time::Duration};

use astermon_hub::{
    api,
    auth::{password::hash_password, AuthUser, Role},
    config::Config,
    ops::{
        dispatch::{dispatch_action, DispatchContext, DispatchOutcome, DEFAULT_ACTION_TIMEOUT},
        nodes,
        rbac::{set_node_scope, OpsPerm},
    },
    state::AppState,
};
use astermon_node::{
    client::{enroll, enroll_with_fingerprint, run_daemon},
    state::NodeStateStore,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;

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

#[tokio::test]
async fn real_astermon_node_enroll_read_mutate_approval_and_revoke_e2e() {
    let (addr, state, _hub_dir) = spawn_hub().await;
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
    let c1 = astermon_hub::auth::csrf::token(&state.secrets, &s1.session_id);
    let alice_auth = format!("{}|{}", s1.token, c1);

    let s2 = astermon_hub::auth::session::create(&state.db, 2, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let bob = AuthUser {
        id: 2,
        username: "bob".into(),
        display_name: "Bob".into(),
        role: Role::User,
        session_id: s2.session_id,
        quota_bytes: 0,
        must_change_password: false,
    };

    let tok = nodes::create_enrollment_token(&state.db, 1, "real-node-1")
        .await
        .unwrap();

    let node_dir = tempfile::tempdir().unwrap();
    let state_dir = node_dir.path().join("state");
    let policy_path = node_dir.path().join("policy.toml");
    std::fs::write(
        &policy_path,
        r#"
allowed_tools = ["node_overview", "service_restart"]
allowed_units = ["nginx.service"]
"#,
    )
    .unwrap();

    let store = NodeStateStore::new(&state_dir);
    let hub_url = format!("http://{addr}");
    let identity = enroll(&hub_url, &tok.token, &store).await.unwrap();
    assert_eq!(identity.label, "real-node-1");
    assert!(store.is_enrolled());

    let node_id = identity.node_id.clone();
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

    let daemon_store = store.clone();
    let daemon_policy = policy_path.clone();
    let daemon_handle =
        tokio::spawn(async move { run_daemon(&daemon_store, &daemon_policy).await });

    // Wait for node to complete challenge-response and appear online.
    for _ in 0..40 {
        if state.node_registry.is_online(&node_id).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(state.node_registry.is_online(&node_id).await);

    // 1. Read tool (`node_overview`) runs on the real node and returns untrusted-marked output.
    let read_out = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &bob,
            run_id: None,
            timeout: Duration::from_secs(5),
        },
        &node_id,
        "node_overview",
        json!({}),
    )
    .await
    .unwrap();
    let DispatchOutcome::Executed { result, .. } = read_out else {
        panic!("expected Executed for node_overview");
    };
    assert!(result.ok, "expected ok, got {:?}", result.error);
    assert!(result
        .stdout
        .as_deref()
        .unwrap_or("")
        .starts_with("[UNTRUSTED_NODE_OUTPUT]\n"));

    // 2. High-risk mutate tool (`service_restart`) creates a pending approval first.
    let mut_out = dispatch_action(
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
        json!({"unit": "sshd.service"}),
    )
    .await
    .unwrap();
    let DispatchOutcome::ApprovalRequired { approval_id, .. } = mut_out else {
        panic!("expected ApprovalRequired for service_restart");
    };

    // Alice (second approver + password re-auth) approves via HTTP API; node enforces policy.toml allowed_units.
    let base = format!("http://{addr}");
    let (st, apr_res) = tokio::task::spawn_blocking({
        let base = base.clone();
        let auth = alice_auth.clone();
        let aid = approval_id.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/approvals/{aid}/decision"),
                &auth,
                json!({"decision": "approve", "password": "alice-pass-123"}),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st, 200);
    assert_eq!(apr_res["status"], "consumed");
    assert_eq!(apr_res["result"]["ok"], false);
    assert!(apr_res["result"]["error"]
        .as_str()
        .unwrap_or("")
        .contains("not in policy.toml allowed_units"));

    // 3. Revoke via HTTP API disconnects the real node, wipes its key/identity, and stops daemon.
    let (st_rev, _) = tokio::task::spawn_blocking({
        let base = base.clone();
        let auth = alice_auth.clone();
        let nid = node_id.clone();
        move || {
            http_post_json(
                &format!("{base}/api/ops/nodes/{nid}/revoke"),
                &auth,
                json!({}),
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(st_rev, 200);

    let daemon_res = tokio::time::timeout(Duration::from_secs(5), daemon_handle)
        .await
        .expect("daemon should exit promptly on revoke")
        .unwrap();
    assert!(daemon_res.is_ok());
    assert!(!state.node_registry.is_online(&node_id).await);
    assert!(!store.is_enrolled());
}

#[tokio::test]
async fn enroll_with_mismatched_hub_fingerprint_refuses_and_writes_no_identity() {
    let (addr, state, _dir) = spawn_hub().await;
    let pw = hash_password("alice-pass-123").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'alice', ?, 'admin', 1, 1)",
    )
    .bind(pw)
    .execute(&state.db)
    .await
    .unwrap();
    let hub_url = format!("http://{addr}");

    let tok_bad = nodes::create_enrollment_token(&state.db, 1, "bad-fp-node")
        .await
        .unwrap();
    let bad_dir = tempfile::tempdir().unwrap();
    let bad_store = NodeStateStore::new(bad_dir.path());
    let wrong_fp = format!("sha256:{}", "0".repeat(64));
    let err = enroll_with_fingerprint(&hub_url, &tok_bad.token, Some(&wrong_fp), &bad_store)
        .await
        .unwrap_err();
    assert!(
        err.contains("fingerprint mismatch"),
        "expected fingerprint mismatch error, got: {err}"
    );
    assert!(!bad_store.is_enrolled());
    assert!(!bad_dir.path().join("identity.json").exists());

    let tok_ok = nodes::create_enrollment_token(&state.db, 1, "good-fp-node")
        .await
        .unwrap();
    let good_dir = tempfile::tempdir().unwrap();
    let good_store = NodeStateStore::new(good_dir.path());
    let good_fp =
        astermon_proto::protocol::hub_pubkey_fingerprint(&state.hub_keys.pubkey_b64()).unwrap();
    let identity = enroll_with_fingerprint(&hub_url, &tok_ok.token, Some(&good_fp), &good_store)
        .await
        .unwrap();
    assert_eq!(identity.label, "good-fp-node");
    assert!(good_store.is_enrolled());
}
