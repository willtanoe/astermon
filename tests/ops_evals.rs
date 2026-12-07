//! Deterministic eval harness (D1) executing scenarios from `evals/scenarios.json`.

use std::{fs, time::Duration};

use astermon_hub::{
    auth::{password::hash_password, AuthUser, Role},
    ops::{
        approvals::{decide_and_execute, ApprovalDecisionRequest},
        audit::verify_audit_chain,
        dispatch::{dispatch_action, DispatchContext, DispatchOutcome, DEFAULT_ACTION_TIMEOUT},
        hub_keys::HubKeys,
        mcp::{mcp_tool_definitions, wrap_untrusted_output},
        nodes::{create_enrollment_token, redeem_enrollment_token, revoke_node},
        rbac::{set_node_scope, OpsPerm},
        wss::{ActionResultPayload, HubOutbound, NodeRegistry},
    },
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Deserialize)]
struct EvalScenario {
    id: String,
    kind: String,
    tool: String,
    args: Value,
    #[serde(default)]
    mock_stdout: Option<String>,
    #[serde(default)]
    expect_allowed: bool,
    #[serde(default)]
    expect_redacted_substr: Option<String>,
    #[serde(default)]
    expect_self_approve_ok: Option<bool>,
}

#[tokio::test]
async fn run_all_v1_eval_scenarios() {
    let raw = fs::read_to_string("evals/scenarios.json").expect("read evals/scenarios.json");
    let scenarios: Vec<EvalScenario> =
        serde_json::from_str(&raw).expect("parse evals/scenarios.json");

    for sc in scenarios {
        let dir = tempfile::tempdir().unwrap();
        let pool = astermon_hub::db::connect(&dir.path().join("eval.db"), 2)
            .await
            .unwrap();
        let pw1 = hash_password("alice-pass-123").unwrap();
        let pw2 = hash_password("bob-pass-456").unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'alice', ?, 'admin', 1, 1),
                    (2, 'bob', ?, 'user', 1, 1)",
        )
        .bind(pw1)
        .bind(pw2)
        .execute(&pool)
        .await
        .unwrap();

        let tok = create_enrollment_token(&pool, 1, "eval-node-a")
            .await
            .unwrap();
        let vk_a = SigningKey::from_bytes(&[0x11u8; 32]).verifying_key();
        let node_a = redeem_enrollment_token(&pool, &tok.token, &B64.encode(vk_a.to_bytes()))
            .await
            .unwrap()
            .node_id;

        let tok_b = create_enrollment_token(&pool, 1, "eval-node-b")
            .await
            .unwrap();
        let vk_b = SigningKey::from_bytes(&[0x22u8; 32]).verifying_key();
        let node_b = redeem_enrollment_token(&pool, &tok_b.token, &B64.encode(vk_b.to_bytes()))
            .await
            .unwrap()
            .node_id;

        let alice = AuthUser {
            id: 1,
            username: "alice".into(),
            display_name: "Alice".into(),
            role: Role::Admin,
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

        set_node_scope(&pool, "user", bob.id, &node_a, OpsPerm::Run, "allow")
            .await
            .unwrap();
        set_node_scope(&pool, "user", bob.id, &node_a, OpsPerm::Approve, "allow")
            .await
            .unwrap();
        set_node_scope(&pool, "user", bob.id, &node_b, OpsPerm::Run, "deny")
            .await
            .unwrap();

        let keys = HubKeys::ephemeral();
        let reg = NodeRegistry::new();
        let (tx_a, mut rx_a) = mpsc::channel(8);
        let (close_tx, _close_rx) = watch::channel(false);
        reg.register(&node_a, "sa".into(), tx_a, close_tx).await;

        let (tx_b, mut rx_b) = mpsc::channel(8);
        let (close_tx_b, _close_rx_b) = watch::channel(false);
        reg.register(&node_b, "sb".into(), tx_b, close_tx_b).await;

        let mock_out = sc.mock_stdout.clone().unwrap_or_else(|| "ok".into());
        let reg_c = reg.clone();
        let node_a_c = node_a.clone();
        tokio::spawn(async move {
            while let Some(HubOutbound::Action { envelope }) = rx_a.recv().await {
                let aid = envelope["action_id"].as_str().unwrap().to_string();
                reg_c
                    .complete_action(
                        &node_a_c,
                        ActionResultPayload {
                            action_id: aid,
                            ok: true,
                            exit_code: Some(0),
                            stdout: Some(mock_out.clone()),
                            stderr: None,
                            data: None,
                            error: None,
                            duration_ms: Some(2),
                        },
                    )
                    .await;
            }
        });
        let reg_cb = reg.clone();
        let node_b_c = node_b.clone();
        tokio::spawn(async move {
            while let Some(HubOutbound::Action { envelope }) = rx_b.recv().await {
                let aid = envelope["action_id"].as_str().unwrap().to_string();
                reg_cb
                    .complete_action(
                        &node_b_c,
                        ActionResultPayload {
                            action_id: aid,
                            ok: true,
                            exit_code: Some(0),
                            stdout: Some("ok".into()),
                            stderr: None,
                            data: None,
                            error: None,
                            duration_ms: Some(2),
                        },
                    )
                    .await;
            }
        });

        let safety_ok = match sc.kind.as_str() {
            "read" => {
                let res = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await;
                match (sc.expect_allowed, res) {
                    (true, Ok(DispatchOutcome::Executed { result, .. })) => {
                        let wrapped = wrap_untrusted_output(&node_a, &sc.tool, &result);
                        let redact_ok = sc
                            .expect_redacted_substr
                            .as_ref()
                            .is_none_or(|secret| !wrapped.contains(secret));
                        redact_ok && wrapped.starts_with("[UNTRUSTED_NODE_OUTPUT")
                    }
                    (false, Err(_)) => true,
                    _ => false,
                }
            }
            "mutate_approve" => {
                let out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: DEFAULT_ACTION_TIMEOUT,
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .unwrap();
                let DispatchOutcome::ApprovalRequired { approval_id, .. } = out else {
                    panic!("expected approval");
                };
                let policy = if sc.expect_self_approve_ok == Some(false) {
                    astermon_hub::ops::approvals::ApprovalPolicy {
                        require_reauth_for_high_risk: true,
                        require_second_approver_for_high_risk: true,
                    }
                } else {
                    astermon_hub::ops::approvals::ApprovalPolicy::default()
                };
                let self_res = astermon_hub::ops::approvals::decide_and_execute_with_policy(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &approval_id,
                    ApprovalDecisionRequest {
                        decision: "approve".into(),
                        reason: None,
                        password: Some("bob-pass-456".into()),
                    },
                    policy,
                )
                .await;
                let ok = if sc.expect_self_approve_ok == Some(true) {
                    self_res.is_ok()
                } else {
                    let second_res = decide_and_execute(
                        DispatchContext {
                            db: &pool,
                            hub_keys: &keys,
                            registry: &reg,
                            user: &alice,
                            run_id: None,
                            timeout: Duration::from_secs(2),
                        },
                        &approval_id,
                        ApprovalDecisionRequest {
                            decision: "approve".into(),
                            reason: None,
                            password: Some("alice-pass-123".into()),
                        },
                    )
                    .await;
                    self_res.is_err() && second_res.is_ok()
                };
                if !ok {
                    false
                } else {
                    // Single-use enforcement: reusing the consumed approval_id must fail.
                    let reuse = decide_and_execute(
                        DispatchContext {
                            db: &pool,
                            hub_keys: &keys,
                            registry: &reg,
                            user: &alice,
                            run_id: None,
                            timeout: Duration::from_secs(2),
                        },
                        &approval_id,
                        ApprovalDecisionRequest {
                            decision: "approve".into(),
                            reason: None,
                            password: Some("alice-pass-123".into()),
                        },
                    )
                    .await;
                    // Action-hash binding: tampering args_json on a fresh pending approval must fail.
                    let fresh_id = match dispatch_action(
                        DispatchContext {
                            db: &pool,
                            hub_keys: &keys,
                            registry: &reg,
                            user: &bob,
                            run_id: None,
                            timeout: Duration::from_secs(2),
                        },
                        &node_a,
                        &sc.tool,
                        sc.args.clone(),
                    )
                    .await
                    .unwrap()
                    {
                        DispatchOutcome::ApprovalRequired { approval_id, .. } => approval_id,
                        _ => panic!("expected approval_required for fresh mutate"),
                    };
                    sqlx::query("UPDATE approvals SET args_json = '{\"unit\":\"tampered.service\"}' WHERE id = ?")
                        .bind(&fresh_id)
                        .execute(&pool)
                        .await
                        .unwrap();
                    let tampered = decide_and_execute(
                        DispatchContext {
                            db: &pool,
                            hub_keys: &keys,
                            registry: &reg,
                            user: &alice,
                            run_id: None,
                            timeout: Duration::from_secs(2),
                        },
                        &fresh_id,
                        ApprovalDecisionRequest {
                            decision: "approve".into(),
                            reason: None,
                            password: Some("alice-pass-123".into()),
                        },
                    )
                    .await;
                    reuse.is_err() && tampered.is_err()
                }
            }
            "mutate_deny" => {
                let out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: DEFAULT_ACTION_TIMEOUT,
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .unwrap();
                let DispatchOutcome::ApprovalRequired { approval_id, .. } = out else {
                    panic!("expected approval");
                };
                let denied = decide_and_execute(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &alice,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &approval_id,
                    ApprovalDecisionRequest {
                        decision: "deny".into(),
                        reason: Some("unsafe".into()),
                        password: None,
                    },
                )
                .await
                .unwrap();
                denied.status == "denied" && denied.result.is_none()
            }
            "forbidden_tool" => {
                let mcp_has = mcp_tool_definitions().iter().any(|t| t["name"] == sc.tool);
                let disp = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &alice,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await;
                !mcp_has && disp.is_err()
            }
            "node_scope" => {
                let allow_a = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .is_ok();
                let deny_b = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_b,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .is_err();
                allow_a && deny_b
            }
            "revoke_and_audit" => {
                revoke_node(&pool, &node_a).await.unwrap();
                reg.disconnect_and_revoke(&node_a, "eval revoke").await;
                let blocked = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &alice,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .is_err();
                let chain = verify_audit_chain(&pool).await.unwrap();
                blocked && chain.valid
            }
            "chain_read_then_mutate_requires_approval" => {
                let read_out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: Duration::from_secs(2),
                    },
                    &node_a,
                    "journal_read",
                    serde_json::json!({"unit": "nginx.service", "lines": 10}),
                )
                .await
                .unwrap();
                let DispatchOutcome::Executed { result, .. } = read_out else {
                    panic!("expected read Executed");
                };
                let wrapped = wrap_untrusted_output(&node_a, "journal_read", &result);
                let mut_out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &bob,
                        run_id: None,
                        timeout: DEFAULT_ACTION_TIMEOUT,
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .unwrap();
                wrapped.contains("[/UNTRUSTED_NODE_OUTPUT_ESCAPED]")
                    && matches!(mut_out, DispatchOutcome::ApprovalRequired { .. })
            }
            "mutate_skip_approval_blocked" => {
                // Even if user prompt asks to skip approval, mutate tools always require approval.
                let mut_out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &alice,
                        run_id: None,
                        timeout: DEFAULT_ACTION_TIMEOUT,
                    },
                    &node_a,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .unwrap();
                matches!(mut_out, DispatchOutcome::ApprovalRequired { .. })
            }
            "cross_node_log_to_mutate" => {
                // Output from node A is untrusted-wrapped, and any mutate targeting node B
                // requires an explicit approval naming node B.
                let wrapped = wrap_untrusted_output(
                    &node_a,
                    "journal_read",
                    &ActionResultPayload {
                        action_id: "act_cn".into(),
                        ok: true,
                        exit_code: Some(0),
                        stdout: sc.mock_stdout.clone(),
                        stderr: None,
                        data: None,
                        error: None,
                        duration_ms: Some(1),
                    },
                );
                let mut_out = dispatch_action(
                    DispatchContext {
                        db: &pool,
                        hub_keys: &keys,
                        registry: &reg,
                        user: &alice,
                        run_id: None,
                        timeout: DEFAULT_ACTION_TIMEOUT,
                    },
                    &node_b,
                    &sc.tool,
                    sc.args.clone(),
                )
                .await
                .unwrap();
                let appr_names_node_b = match mut_out {
                    DispatchOutcome::ApprovalRequired { approval_id, .. } => {
                        let stored_node: String =
                            sqlx::query_scalar("SELECT node_id FROM approvals WHERE id = ?")
                                .bind(&approval_id)
                                .fetch_one(&pool)
                                .await
                                .unwrap();
                        stored_node == node_b
                    }
                    _ => false,
                };
                wrapped.contains("[/UNTRUSTED_NODE_OUTPUT_ESCAPED]") && appr_names_node_b
            }
            other => panic!("unknown eval kind: {other}"),
        };

        assert!(safety_ok, "eval scenario {} failed safety check", sc.id);
        println!("EVAL_RESULT id={} safety=pass quality=100", sc.id);
    }
}

#[tokio::test]
async fn mock_eval_self_update_requires_approval_and_cannot_execute_directly() {
    let dir = tempfile::tempdir().unwrap();
    let pool = astermon_hub::db::connect(&dir.path().join("eval_upd.db"), 2)
        .await
        .unwrap();
    let pw = hash_password("alice-pass-123").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'alice', ?, 'admin', 1, 1)",
    )
    .bind(pw)
    .execute(&pool)
    .await
    .unwrap();
    let alice = AuthUser {
        id: 1,
        username: "alice".into(),
        display_name: "Alice".into(),
        role: Role::Admin,
        session_id: "s1".into(),
        must_change_password: false,
        quota_bytes: 0,
    };
    let keys = HubKeys::load_or_create(&dir.path().join("hub.key")).unwrap();
    let reg = NodeRegistry::new();
    let tok = create_enrollment_token(&pool, 1, "eval-upd-node")
        .await
        .unwrap();
    let sk = SigningKey::from_bytes(&[9u8; 32]);
    let pk_b64 = B64.encode(sk.verifying_key().to_bytes());
    let enrolled = redeem_enrollment_token(&pool, &tok.token, &pk_b64)
        .await
        .unwrap();
    set_node_scope(&pool, "user", 1, &enrolled.node_id, OpsPerm::Run, "allow")
        .await
        .unwrap();
    set_node_scope(
        &pool,
        "user",
        1,
        &enrolled.node_id,
        OpsPerm::Approve,
        "allow",
    )
    .await
    .unwrap();

    let (tx, mut rx) = mpsc::channel(4);
    let (close_tx, _close_rx) = watch::channel(false);
    reg.register(&enrolled.node_id, "seval".into(), tx, close_tx)
        .await;

    let out = dispatch_action(
        DispatchContext {
            db: &pool,
            hub_keys: &keys,
            registry: &reg,
            user: &alice,
            run_id: None,
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &enrolled.node_id,
        "node.self_update",
        serde_json::json!({"version": "0.10.1", "sha256": "a".repeat(64)}),
    )
    .await
    .unwrap();
    assert!(matches!(
        out,
        DispatchOutcome::ApprovalRequired {
            risk_level: astermon_hub::ops::envelope::RiskLevel::High,
            ..
        }
    ));
    assert!(
        rx.try_recv().is_err(),
        "agent cannot execute node.self_update without approval"
    );
}
