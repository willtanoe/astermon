//! Negative controls and integration tests for safe `astermon-node` self-update.

use std::{
    fs, net::SocketAddr, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Duration,
};

use astermon::{
    api,
    auth::{password::hash_password, AuthUser, Role},
    config::Config,
    ops::{
        dispatch::{dispatch_action, DispatchContext, DispatchOutcome, DEFAULT_ACTION_TIMEOUT},
        envelope::{RiskLevel, TOOL_VERSION},
        hub_keys::HubKeys,
        nodes,
        rbac::{set_node_scope, OpsPerm},
        wss::HubOutbound,
    },
    state::AppState,
};
use astermon_node::{
    nonce_cache::NonceCache,
    policy::Policy,
    self_update::{sha256_hex, verify_and_stage_tarball, verify_static_musl_elf},
    state::NodeStateStore,
    tools::verify_envelope_for_node,
};
use astermon_proto::envelope::build_signed_envelope;
use ed25519_dalek::SigningKey;
use serde_json::json;
use tokio::net::TcpListener;

fn make_fake_tarball(dir: &Path, version: &str) -> (Vec<u8>, String) {
    let stage = dir.join("tb_src");
    fs::create_dir_all(&stage).unwrap();
    let bin = stage.join("astermon-node");
    // Minimal 64-byte ELF64 header (x86_64) + 1 PT_LOAD program header (no PT_INTERP),
    // wait: verify_and_stage_tarball executes `--version`, so for ELF-only tests we use
    // `verify_static_musl_elf`, and for full tarball tests we use a real static ELF or
    // test ELF check directly.
    fs::write(&bin, b"#!/bin/sh\necho \"astermon-node 0.10.1\"\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let out_tb = dir.join(format!("astermon-node-{version}-linux-x86_64.tar.gz"));
    let st = Command::new("tar")
        .args([
            "-czf",
            &out_tb.to_string_lossy(),
            "-C",
            &stage.to_string_lossy(),
            "astermon-node",
        ])
        .status()
        .unwrap();
    assert!(st.success());
    let bytes = fs::read(&out_tb).unwrap();
    let sha = sha256_hex(&bytes);
    (bytes, sha)
}

fn write_minimal_static_elf64(path: &Path, e_machine: u16, with_pt_interp: bool) {
    let mut buf = vec![0u8; 64 + 56];
    buf[0..4].copy_from_slice(b"\x7fELF");
    buf[4] = 2; // ELFCLASS64
    buf[5] = 1; // ELFDATA2LSB
    buf[6] = 1; // EV_CURRENT
    buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    buf[18..20].copy_from_slice(&e_machine.to_le_bytes());
    buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    buf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
    let p_type: u32 = if with_pt_interp { 3 } else { 1 }; // PT_INTERP vs PT_LOAD
    buf[64..68].copy_from_slice(&p_type.to_le_bytes());
    fs::write(path, buf).unwrap();
}

#[test]
fn neg_wrong_sha256_and_tampered_tarball() {
    let dir = tempfile::tempdir().unwrap();
    let store = NodeStateStore::new(dir.path().join("state"));
    let (mut bytes, sha) = make_fake_tarball(dir.path(), "0.10.1");

    let wrong_sha = "0".repeat(64);
    let err = verify_and_stage_tarball(
        &store, "0.10.1", &wrong_sha, "x86_64", "0.10.0", &bytes, 1000,
    )
    .unwrap_err();
    assert!(err.contains("sha256 mismatch"), "unexpected err: {err}");

    // Flip 1 byte in tarball while keeping original expected sha256
    bytes[0] ^= 0xff;
    let err_tamper =
        verify_and_stage_tarball(&store, "0.10.1", &sha, "x86_64", "0.10.0", &bytes, 1000)
            .unwrap_err();
    assert!(
        err_tamper.contains("sha256 mismatch"),
        "unexpected tamper err: {err_tamper}"
    );
}

#[test]
fn neg_wrong_architecture_and_dynamic_binary_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let elf_x86 = dir.path().join("bin_x86");
    write_minimal_static_elf64(&elf_x86, 62, false);
    assert!(verify_static_musl_elf(&elf_x86, "x86_64").is_ok());

    let err_arch = verify_static_musl_elf(&elf_x86, "aarch64").unwrap_err();
    assert!(
        err_arch.contains("architecture mismatch"),
        "unexpected arch err: {err_arch}"
    );

    let elf_dyn = dir.path().join("bin_dyn");
    write_minimal_static_elf64(&elf_dyn, 62, true);
    let err_dyn = verify_static_musl_elf(&elf_dyn, "x86_64").unwrap_err();
    assert!(
        err_dyn.contains("PT_INTERP"),
        "expected PT_INTERP rejection, got: {err_dyn}"
    );
}

#[test]
fn neg_downgrade_and_same_version_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = NodeStateStore::new(dir.path().join("state"));
    let (bytes, sha) = make_fake_tarball(dir.path(), "0.9.9");

    let err_down =
        verify_and_stage_tarball(&store, "0.9.9", &sha, "x86_64", "0.10.0", &bytes, 1000)
            .unwrap_err();
    assert!(
        err_down.contains("not newer than running"),
        "unexpected downgrade err: {err_down}"
    );

    let err_same =
        verify_and_stage_tarball(&store, "0.10.0", &sha, "x86_64", "0.10.0", &bytes, 1000)
            .unwrap_err();
    assert!(
        err_same.contains("not newer than running"),
        "unexpected same-version err: {err_same}"
    );
}

#[test]
fn neg_envelope_security_controls_for_self_update() {
    let dir = tempfile::tempdir().unwrap();
    let keys = HubKeys::load_or_create(&dir.path().join("hub.key")).unwrap();
    let other_keys = HubKeys::load_or_create(&dir.path().join("other.key")).unwrap();

    let policy_disabled = Policy::from_toml_str("allowed_tools = [\"node_overview\"]\n").unwrap();
    let policy_enabled = Policy::from_toml_str("allow_self_update = true\n").unwrap();

    let args = json!({
        "version": "0.10.1",
        "sha256": "a".repeat(64),
    });
    let make_env = |k: &HubKeys, exp: i64, nonce: &str, approval_id: Option<&str>| {
        build_signed_envelope(
            k.signing_key(),
            "act_1",
            "node_1",
            "node.self_update",
            TOOL_VERSION,
            args.clone(),
            nonce,
            1000,
            exp,
            approval_id,
        )
    };

    // 1. Node without allow_self_update refuses
    let mut nonces = NonceCache::new();
    let valid_env = make_env(&keys, 10_000, "n1", Some("appr_1"));
    let err_pol = verify_envelope_for_node(
        &valid_env,
        &keys.verifying_key(),
        "node_1",
        &policy_disabled,
        &mut nonces,
        2000,
    )
    .unwrap_err();
    assert!(err_pol.contains("denied by local policy.toml"), "{err_pol}");

    // 2. Action without approval refuses
    let no_appr = make_env(&keys, 10_000, "n2", None);
    let err_appr = verify_envelope_for_node(
        &no_appr,
        &keys.verifying_key(),
        "node_1",
        &policy_enabled,
        &mut nonces,
        2000,
    )
    .unwrap_err();
    assert!(err_appr.contains("requires approval_id"), "{err_appr}");

    // 3. Envelope signed by wrong key refuses
    let wrong_sig = make_env(&other_keys, 10_000, "n3", Some("appr_1"));
    let err_sig = verify_envelope_for_node(
        &wrong_sig,
        &keys.verifying_key(),
        "node_1",
        &policy_enabled,
        &mut nonces,
        2000,
    )
    .unwrap_err();
    assert!(
        err_sig.to_ascii_lowercase().contains("signature"),
        "{err_sig}"
    );

    // 4. Expired envelope refuses
    let expired = make_env(&keys, 1500, "n4", Some("appr_1"));
    let err_exp = verify_envelope_for_node(
        &expired,
        &keys.verifying_key(),
        "node_1",
        &policy_enabled,
        &mut nonces,
        2000,
    )
    .unwrap_err();
    assert!(err_exp.contains("expired"), "{err_exp}");

    // 5. Replayed nonce refuses on second check
    let replay_env = make_env(&keys, 10_000, "n5", Some("appr_1"));
    verify_envelope_for_node(
        &replay_env,
        &keys.verifying_key(),
        "node_1",
        &policy_enabled,
        &mut nonces,
        2000,
    )
    .unwrap();
    let err_rep = verify_envelope_for_node(
        &replay_env,
        &keys.verifying_key(),
        "node_1",
        &policy_enabled,
        &mut nonces,
        2000,
    )
    .unwrap_err();
    assert!(err_rep.contains("replay"), "{err_rep}");
}

#[tokio::test]
async fn neg_dispatch_requires_approval_and_model_token_cannot_approve() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.data_dir = dir.path().to_path_buf();
    let state = AppState::new(cfg).await.unwrap();
    let pw = hash_password("alice-pass-123").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'alice', ?, 'admin', 1, 1)",
    )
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
        must_change_password: false,
        quota_bytes: 0,
    };
    let tok = nodes::create_enrollment_token(&state.db, 1, "upd-node")
        .await
        .unwrap();
    let sk = SigningKey::from_bytes(&[7u8; 32]);
    let pk_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        sk.verifying_key().to_bytes(),
    );
    let enrolled = nodes::redeem_enrollment_token(&state.db, &tok.token, &pk_b64)
        .await
        .unwrap();
    set_node_scope(
        &state.db,
        "user",
        1,
        &enrolled.node_id,
        OpsPerm::Run,
        "allow",
    )
    .await
    .unwrap();
    set_node_scope(
        &state.db,
        "user",
        1,
        &enrolled.node_id,
        OpsPerm::Approve,
        "allow",
    )
    .await
    .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::channel::<HubOutbound>(8);
    let (close_tx, _close_rx) = tokio::sync::watch::channel(false);
    state
        .node_registry
        .register(&enrolled.node_id, "sess_1".into(), tx, close_tx)
        .await;

    let outcome = dispatch_action(
        DispatchContext {
            db: &state.db,
            hub_keys: &state.hub_keys,
            registry: &state.node_registry,
            user: &alice,
            run_id: None,
            timeout: DEFAULT_ACTION_TIMEOUT,
        },
        &enrolled.node_id,
        "node.self_update",
        json!({"version": "0.10.1", "sha256": "a".repeat(64)}),
    )
    .await
    .unwrap();

    let approval_id = match outcome {
        DispatchOutcome::ApprovalRequired {
            approval_id,
            risk_level,
            ..
        } => {
            assert_eq!(risk_level, RiskLevel::High);
            approval_id
        }
        DispatchOutcome::Executed { .. } => panic!("node.self_update must require approval"),
    };
    assert!(rx.try_recv().is_err(), "must not dispatch before approval");

    // Model/MCP run token must NEVER be able to approve via HTTP API
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let app = api::router(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let model_tok = state
        .run_tokens
        .issue(alice, "run_mcp".into(), enrolled.node_id, 10_000)
        .await;
    let status = tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::new_with_config(
            ureq::config::Config::builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(5)))
                .build(),
        );
        agent
            .post(&format!(
                "http://{addr}/api/ops/approvals/{approval_id}/decision"
            ))
            .header("Authorization", &format!("Bearer {model_tok}"))
            .header("Content-Type", "application/json")
            .send(&json!({"decision": "approve"}).to_string())
            .unwrap()
            .status()
            .as_u16()
    })
    .await
    .unwrap();
    assert_eq!(
        status, 401,
        "model/MCP token must be rejected from approval endpoint"
    );
}

#[test]
fn neg_rollback_on_crash_and_on_never_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let install_dir = dir.path().join("opt");
    let state_dir = dir.path().join("var");
    let staged_dir = state_dir.join("staged");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&staged_dir).unwrap();

    let cur_user = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_string();

    let prev_bin = install_dir.join("astermon-node");
    fs::write(&prev_bin, "#!/bin/sh\necho 'astermon-node 0.10.0'\n").unwrap();
    fs::set_permissions(&prev_bin, fs::Permissions::from_mode(0o755)).unwrap();

    // Compile a tiny real ELF binary that prints `astermon-node 0.10.1` on `--version`.
    let staged_elf_src = dir.path().join("fake_node.rs");
    fs::write(
        &staged_elf_src,
        "fn main() { println!(\"astermon-node 0.10.1\"); }\n",
    )
    .unwrap();
    let staged_bin = staged_dir.join("astermon-node");
    let rustc_st = Command::new("rustc")
        .args([
            &staged_elf_src.to_string_lossy(),
            "-o",
            &staged_bin.to_string_lossy(),
        ])
        .status()
        .unwrap();
    assert!(rustc_st.success());
    let bin_bytes = fs::read(&staged_bin).unwrap();
    let bin_sha = sha256_hex(&bin_bytes);

    // Case 1: new binary crashes on start (--start-cmd fails)
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
    let pending_path = state_dir.join("pending-update.json");
    fs::write(
        &pending_path,
        json!({
            "version": "0.10.1",
            "sha256": "a".repeat(64),
            "binary_sha256": bin_sha,
            "staged_binary": staged_bin.display().to_string(),
            "previous_version": "0.10.0",
            "rollback_timeout_secs": 2,
            "requested_at_ms": 1000
        })
        .to_string(),
    )
    .unwrap();
    fs::set_permissions(&pending_path, fs::Permissions::from_mode(0o600)).unwrap();

    let out1 = Command::new("bash")
        .args([
            "deploy/apply-node-update.sh",
            "--install-dir",
            &install_dir.to_string_lossy(),
            "--state-dir",
            &state_dir.to_string_lossy(),
            "--node-user",
            &cur_user,
            "--skip-systemd",
            "--stop-cmd",
            "true",
            "--start-cmd",
            "false",
            "--status-cmd",
            "false",
        ])
        .output()
        .unwrap();
    assert!(
        !out1.status.success(),
        "crash-on-start must trigger rollback exit 1"
    );
    let err1 = String::from_utf8_lossy(&out1.stderr);
    assert!(
        err1.contains("ROLLBACK_COMPLETE"),
        "expected rollback: {err1}"
    );
    let restored1 = fs::read_to_string(&prev_bin).unwrap();
    assert!(
        restored1.contains("0.10.0"),
        "expected 0.10.0 restored: {restored1}"
    );

    // Case 2: new binary starts and stays running, but never writes healthy-version (never reconnects)
    fs::write(&staged_bin, &bin_bytes).unwrap();
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        &pending_path,
        json!({
            "version": "0.10.1",
            "sha256": "a".repeat(64),
            "binary_sha256": bin_sha,
            "staged_binary": staged_bin.display().to_string(),
            "previous_version": "0.10.0",
            "rollback_timeout_secs": 1,
            "requested_at_ms": 1000
        })
        .to_string(),
    )
    .unwrap();
    fs::set_permissions(&pending_path, fs::Permissions::from_mode(0o600)).unwrap();

    let out2 = Command::new("bash")
        .args([
            "deploy/apply-node-update.sh",
            "--install-dir",
            &install_dir.to_string_lossy(),
            "--state-dir",
            &state_dir.to_string_lossy(),
            "--node-user",
            &cur_user,
            "--skip-systemd",
            "--stop-cmd",
            "true",
            "--start-cmd",
            "true",
            "--status-cmd",
            "true",
        ])
        .output()
        .unwrap();
    assert!(
        !out2.status.success(),
        "never-reconnect must trigger rollback exit 1"
    );
    let err2 = String::from_utf8_lossy(&out2.stderr);
    assert!(
        err2.contains("did not reconnect and authenticate"),
        "expected timeout rollback message: {err2}"
    );
    assert!(
        err2.contains("ROLLBACK_COMPLETE"),
        "expected rollback: {err2}"
    );
    let restored2 = fs::read_to_string(&prev_bin).unwrap();
    assert!(
        restored2.contains("0.10.0"),
        "expected 0.10.0 restored: {restored2}"
    );
}

#[test]
fn neg_apply_helper_rejects_untrusted_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let install_dir = dir.path().join("opt");
    let state_dir = dir.path().join("var");
    let staged_dir = state_dir.join("staged");
    fs::create_dir_all(&install_dir).unwrap();
    fs::create_dir_all(&staged_dir).unwrap();

    let cur_user = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_string();
    let staged_bin = staged_dir.join("astermon-node");

    let run_helper = |user: &str| {
        Command::new("bash")
            .args([
                "deploy/apply-node-update.sh",
                "--install-dir",
                &install_dir.to_string_lossy(),
                "--state-dir",
                &state_dir.to_string_lossy(),
                "--node-user",
                user,
                "--skip-systemd",
                "--stop-cmd",
                "true",
                "--start-cmd",
                "true",
                "--status-cmd",
                "true",
            ])
            .output()
            .unwrap()
    };

    let write_pending = |val: serde_json::Value| {
        let p = state_dir.join("pending-update.json");
        fs::write(&p, val.to_string()).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    };

    // 1. Staged path is a symlink to /etc/passwd
    std::os::unix::fs::symlink("/etc/passwd", &staged_bin).unwrap();
    let passwd_sha = sha256_hex(&fs::read("/etc/passwd").unwrap());
    write_pending(json!({
        "version": "0.10.1",
        "sha256": "a".repeat(64),
        "binary_sha256": passwd_sha,
        "staged_binary": staged_bin.display().to_string(),
        "previous_version": "0.10.0",
        "rollback_timeout_secs": 2,
        "requested_at_ms": 1000
    }));
    let out_sym = run_helper(&cur_user);
    assert!(!out_sym.status.success());
    let err_sym = String::from_utf8_lossy(&out_sym.stderr);
    assert!(
        err_sym.contains("must not be a symlink"),
        "expected symlink rejection, got: {err_sym}"
    );
    let _ = fs::remove_file(&staged_bin);

    // 2. Malicious version string (path traversal / shell metacharacters)
    for bad_ver in ["../0.10.1", "0.10.1;id"] {
        fs::write(&staged_bin, b"\x7fELFdummy").unwrap();
        fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
        write_pending(json!({
            "version": bad_ver,
            "sha256": "a".repeat(64),
            "binary_sha256": sha256_hex(b"\x7fELFdummy"),
            "staged_binary": staged_bin.display().to_string(),
            "previous_version": "0.10.0",
            "rollback_timeout_secs": 2,
            "requested_at_ms": 1000
        }));
        let out_ver = run_helper(&cur_user);
        assert!(!out_ver.status.success());
        let err_ver = String::from_utf8_lossy(&out_ver.stderr);
        assert!(
            err_ver.contains("invalid version"),
            "expected invalid version rejection for {bad_ver}, got: {err_ver}"
        );
    }

    // 3. Staged file replaced after validation (binary_sha256 mismatch)
    fs::write(&staged_bin, b"\x7fELFtampered").unwrap();
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
    write_pending(json!({
        "version": "0.10.1",
        "sha256": "a".repeat(64),
        "binary_sha256": "b".repeat(64),
        "staged_binary": staged_bin.display().to_string(),
        "previous_version": "0.10.0",
        "rollback_timeout_secs": 2,
        "requested_at_ms": 1000
    }));
    let out_hash = run_helper(&cur_user);
    assert!(!out_hash.status.success());
    let err_hash = String::from_utf8_lossy(&out_hash.stderr);
    assert!(
        err_hash.contains("copied binary sha256 mismatch"),
        "expected sha256 mismatch rejection, got: {err_hash}"
    );

    // 4. Staged file is not an ELF executable
    let script = b"#!/bin/sh\necho 'astermon-node 0.10.1'\n";
    fs::write(&staged_bin, script).unwrap();
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
    write_pending(json!({
        "version": "0.10.1",
        "sha256": "a".repeat(64),
        "binary_sha256": sha256_hex(script),
        "staged_binary": staged_bin.display().to_string(),
        "previous_version": "0.10.0",
        "rollback_timeout_secs": 2,
        "requested_at_ms": 1000
    }));
    let out_elf = run_helper(&cur_user);
    assert!(!out_elf.status.success());
    let err_elf = String::from_utf8_lossy(&out_elf.stderr);
    assert!(
        err_elf.contains("not an ELF executable"),
        "expected ELF rejection, got: {err_elf}"
    );

    // 5. pending-update.json owned by another user
    fs::write(&staged_bin, b"\x7fELFdummy").unwrap();
    fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755)).unwrap();
    write_pending(json!({
        "version": "0.10.1",
        "sha256": "a".repeat(64),
        "binary_sha256": sha256_hex(b"\x7fELFdummy"),
        "staged_binary": staged_bin.display().to_string(),
        "previous_version": "0.10.0",
        "rollback_timeout_secs": 2,
        "requested_at_ms": 1000
    }));
    let out_own = run_helper("nobody");
    assert!(!out_own.status.success());
    let err_own = String::from_utf8_lossy(&out_own.stderr);
    assert!(
        err_own.contains("owner uid"),
        "expected owner uid rejection, got: {err_own}"
    );
}

#[tokio::test]
async fn auth_controls_for_rename_tokens_rollout_and_fleet_scope() {
    use tower::ServiceExt;

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
    cfg.data_dir = dir.path().to_path_buf();
    let state = AppState::new(cfg).await.unwrap();

    let pw = hash_password("pass-123456").unwrap();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
         VALUES (1, 'admin', ?, 'admin', 1, 1), (2, 'viewer', ?, 'user', 1, 1)",
    )
    .bind(&pw)
    .bind(&pw)
    .execute(&state.db)
    .await
    .unwrap();

    let sess_admin = astermon::auth::session::create(&state.db, 1, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let sess_viewer = astermon::auth::session::create(&state.db, 2, 24, "127.0.0.1", "test")
        .await
        .unwrap();
    let csrf_admin = astermon::auth::csrf::token(&state.secrets, &sess_admin.session_id);
    let csrf_viewer = astermon::auth::csrf::token(&state.secrets, &sess_viewer.session_id);

    let tok1 = nodes::create_enrollment_token(&state.db, 1, "node-a")
        .await
        .unwrap();
    let tok2 = nodes::create_enrollment_token(&state.db, 1, "node-b")
        .await
        .unwrap();
    let sk = SigningKey::from_bytes(&[9u8; 32]);
    let pk_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        sk.verifying_key().to_bytes(),
    );
    let n_a = nodes::redeem_enrollment_token(&state.db, &tok1.token, &pk_b64)
        .await
        .unwrap();
    let n_b = nodes::redeem_enrollment_token(&state.db, &tok2.token, &pk_b64)
        .await
        .unwrap();

    // Viewer has OpsPerm::Run on node-a ONLY (not node-b)
    set_node_scope(&state.db, "user", 2, &n_a.node_id, OpsPerm::Run, "allow")
        .await
        .unwrap();

    let app = api::router(state.clone());

    let req_with_cookie =
        |method: &str, uri: &str, cookie: &str, csrf: &str, body: Option<serde_json::Value>| {
            let mut builder = axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .header("cookie", format!("astermon_session={cookie}"))
                .header("x-csrf-token", csrf)
                .header("host", "localhost")
                .header("origin", "http://localhost")
                .header("sec-fetch-site", "same-origin");
            if body.is_some() {
                builder = builder.header("content-type", "application/json");
            }
            let b = match body {
                Some(v) => axum::body::Body::from(v.to_string()),
                None => axum::body::Body::empty(),
            };
            builder.body(b).unwrap()
        };

    // 1. Viewer cannot rename node, list pending tokens, or start rollout
    let r_rename = app
        .clone()
        .oneshot(req_with_cookie(
            "PATCH",
            &format!("/api/ops/nodes/{}", n_a.node_id),
            &sess_viewer.token,
            &csrf_viewer,
            Some(json!({ "label": "hacked" })),
        ))
        .await
        .unwrap();
    assert_eq!(r_rename.status(), axum::http::StatusCode::FORBIDDEN);

    let r_tokens = app
        .clone()
        .oneshot(req_with_cookie(
            "GET",
            "/api/ops/enrollment-tokens",
            &sess_viewer.token,
            &csrf_viewer,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(r_tokens.status(), axum::http::StatusCode::FORBIDDEN);

    let r_rollout = app
        .clone()
        .oneshot(req_with_cookie(
            "POST",
            "/api/ops/nodes/updates/rollout",
            &sess_viewer.token,
            &csrf_viewer,
            Some(json!({})),
        ))
        .await
        .unwrap();
    assert_eq!(r_rollout.status(), axum::http::StatusCode::FORBIDDEN);

    // 2. Model/MCP token is rejected on admin/human endpoints
    let admin_user = AuthUser {
        id: 1,
        username: "admin".into(),
        display_name: "Admin".into(),
        role: Role::Admin,
        session_id: "sess_admin".into(),
        must_change_password: false,
        quota_bytes: 0,
    };
    let mcp_tok = state
        .run_tokens
        .issue(admin_user, "run_test".into(), n_a.node_id.clone(), 10_000)
        .await;
    let r_mcp_rename = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("PATCH")
                .uri(format!("/api/ops/nodes/{}", n_a.node_id))
                .header("authorization", format!("Bearer {mcp_tok}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(r#"{"label":"mcp-hack"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        r_mcp_rename.status() == axum::http::StatusCode::UNAUTHORIZED
            || r_mcp_rename.status() == axum::http::StatusCode::FORBIDDEN
    );

    // 3. Viewer GET /api/ops/fleet/summaries sees only node-a (not node-b)
    let r_sum = app
        .clone()
        .oneshot(req_with_cookie(
            "GET",
            "/api/ops/fleet/summaries",
            &sess_viewer.token,
            &csrf_viewer,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(r_sum.status(), axum::http::StatusCode::OK);
    let body_bytes = axum::body::to_bytes(r_sum.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    let ids: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["nodeId"].as_str())
        .collect();
    assert!(ids.contains(&n_a.node_id.as_str()));
    assert!(!ids.contains(&n_b.node_id.as_str()));

    // 4. Admin can rename node-a
    let r_admin_rename = app
        .oneshot(req_with_cookie(
            "PATCH",
            &format!("/api/ops/nodes/{}", n_a.node_id),
            &sess_admin.token,
            &csrf_admin,
            Some(json!({ "label": "web-renamed" })),
        ))
        .await
        .unwrap();
    assert_eq!(r_admin_rename.status(), axum::http::StatusCode::OK);
}
