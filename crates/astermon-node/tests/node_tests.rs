use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    process::Command,
};

use astermon_node::{
    nonce_cache::NonceCache,
    policy::Policy,
    state::NodeStateStore,
    tools::{verify_and_execute, verify_envelope_for_node},
};
use astermon_proto::envelope::{build_signed_envelope, validate_tool_args, TOOL_VERSION};
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

#[allow(clippy::too_many_arguments)]
fn sign_env(
    hub_sk: &SigningKey,
    action_id: &str,
    node_id: &str,
    tool: &str,
    args: Value,
    approval_id: Option<&str>,
    nonce: &str,
    issued_at: i64,
    expires_at: i64,
) -> astermon_proto::envelope::ActionEnvelope {
    build_signed_envelope(
        hub_sk,
        action_id,
        node_id,
        tool,
        TOOL_VERSION,
        args,
        nonce,
        issued_at,
        expires_at,
        approval_id,
    )
}

fn test_hub_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("astermon-node-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[tokio::test]
async fn positive_and_negative_envelope_vectors() {
    let hub_sk = test_hub_key();
    let hub_vk = hub_sk.verifying_key();
    let policy = Policy::from_toml_str(
        r#"
allowed_tools = ["node_overview", "service_restart"]
allowed_units = ["nginx.service"]
"#,
    )
    .unwrap();
    let mut nonces = NonceCache::new();
    let now = 1_700_000_000_000i64;

    // 1. Positive read envelope executes and marks output untrusted.
    let env_ok = sign_env(
        &hub_sk,
        "act-1",
        "node-1",
        "node_overview",
        json!({}),
        None,
        "nonce-1",
        now,
        now + 60_000,
    );
    let res = verify_and_execute(&env_ok, &hub_vk, "node-1", &policy, &mut nonces, now, &[]).await;
    assert!(res.ok, "expected ok, got {:?}", res.error);
    assert!(res
        .stdout
        .as_deref()
        .unwrap_or("")
        .starts_with("[UNTRUSTED_NODE_OUTPUT]\n"));

    // 2. Nonce replay rejected.
    let replay = verify_envelope_for_node(&env_ok, &hub_vk, "node-1", &policy, &mut nonces, now);
    assert!(replay.is_err());

    // 3. Wrong node_id rejected.
    let env_node = sign_env(
        &hub_sk,
        "act-2",
        "node-other",
        "node_overview",
        json!({}),
        None,
        "nonce-2",
        now,
        now + 60_000,
    );
    assert!(
        verify_envelope_for_node(&env_node, &hub_vk, "node-1", &policy, &mut nonces, now).is_err()
    );

    // 4. Expired envelope rejected.
    let env_exp = sign_env(
        &hub_sk,
        "act-3",
        "node-1",
        "node_overview",
        json!({}),
        None,
        "nonce-3",
        now - 10_000,
        now - 1,
    );
    assert!(
        verify_envelope_for_node(&env_exp, &hub_vk, "node-1", &policy, &mut nonces, now).is_err()
    );

    // 5. Wrong hub signing key rejected.
    let rogue_sk = SigningKey::from_bytes(&[9u8; 32]);
    let env_rogue = sign_env(
        &rogue_sk,
        "act-4",
        "node-1",
        "node_overview",
        json!({}),
        None,
        "nonce-4",
        now,
        now + 60_000,
    );
    assert!(
        verify_envelope_for_node(&env_rogue, &hub_vk, "node-1", &policy, &mut nonces, now).is_err()
    );

    // 6. Tampered action_hash rejected.
    let mut env_tampered = sign_env(
        &hub_sk,
        "act-5",
        "node-1",
        "node_overview",
        json!({}),
        None,
        "nonce-5",
        now,
        now + 60_000,
    );
    env_tampered.action_hash = "0".repeat(64);
    assert!(
        verify_envelope_for_node(&env_tampered, &hub_vk, "node-1", &policy, &mut nonces, now)
            .is_err()
    );

    // 7. Mutate tool without approval_id rejected.
    let env_no_appr = sign_env(
        &hub_sk,
        "act-6",
        "node-1",
        "service_restart",
        json!({"unit": "nginx.service"}),
        None,
        "nonce-6",
        now,
        now + 60_000,
    );
    assert!(
        verify_envelope_for_node(&env_no_appr, &hub_vk, "node-1", &policy, &mut nonces, now)
            .is_err()
    );

    // 8. Unknown tool rejected.
    let env_shell = sign_env(
        &hub_sk,
        "act-7",
        "node-1",
        "shell_command",
        json!({"cmd": "id"}),
        None,
        "nonce-7",
        now,
        now + 60_000,
    );
    assert!(
        verify_envelope_for_node(&env_shell, &hub_vk, "node-1", &policy, &mut nonces, now).is_err()
    );
}

#[tokio::test]
async fn fail_closed_policy_symlinks_protected_ips_and_redaction() {
    assert!(Policy::load(Path::new("/nonexistent/policy.toml")).is_err());
    assert!(Policy::from_toml_str("unknown_key = true").is_err());
    assert!(Policy::from_toml_str("allowed_tools = [\"shell_command\"]").is_err());
    assert!(!Policy::deny_all().allows_tool("node_overview"));

    let dir = temp_dir("policy");
    let etc_dir = dir.join("etc/nginx");
    let secret_dir = dir.join("secret");
    std::fs::create_dir_all(&etc_dir).unwrap();
    std::fs::create_dir_all(&secret_dir).unwrap();
    let ok_conf = etc_dir.join("site.conf");
    std::fs::write(
        &ok_conf,
        "server_name example.com;\nDEEPSEEK_API_KEY=sk-1234567890abcdef123456\n",
    )
    .unwrap();
    let secret_file = secret_dir.join("llm.env");
    std::fs::write(&secret_file, "SECRET=topsecret\n").unwrap();
    let escape_link = etc_dir.join("escape.conf");
    std::os::unix::fs::symlink(&secret_file, &escape_link).unwrap();

    let policy = Policy::from_toml_str(&format!(
        r#"
allowed_tools = ["config_read", "firewall_block_ip", "service_restart"]
allowed_units = ["nginx.service"]
allowed_config_paths = ["{}"]
protected_ips = ["198.51.100.10"]
"#,
        etc_dir.display()
    ))
    .unwrap();

    let hub_sk = test_hub_key();
    let hub_vk = hub_sk.verifying_key();
    let mut nonces = NonceCache::new();
    let now = 1_700_000_000_000i64;
    let protected_runtime: Vec<IpAddr> = vec!["192.0.2.42".parse().unwrap()];

    // Symlink escape must fail canonicalize check AND verify_and_execute.
    let resolved_escape = std::fs::canonicalize(&escape_link).unwrap();
    assert!(!policy.allows_config_path(&resolved_escape));

    let env_escape = sign_env(
        &hub_sk,
        "act-esc",
        "node-1",
        "config_read",
        json!({"path": escape_link.to_str().unwrap()}),
        None,
        "n-esc",
        now,
        now + 60_000,
    );
    let res_esc = verify_and_execute(
        &env_escape,
        &hub_vk,
        "node-1",
        &policy,
        &mut nonces,
        now,
        &protected_runtime,
    )
    .await;
    assert!(!res_esc.ok);

    // Valid canonical path inside allowed_config_paths is accepted by policy.
    let resolved_ok = std::fs::canonicalize(&ok_conf).unwrap();
    assert!(policy.allows_config_path(&resolved_ok));

    // Secret-bearing output is redacted by astermon_proto::redact.
    let redacted = astermon_proto::redact::redact_str(
        "server_name example.com;\nDEEPSEEK_API_KEY=sk-1234567890abcdef123456\n",
    );
    assert!(!redacted.contains("sk-1234567890abcdef123456"));
    assert!(redacted.contains("[REDACTED]"));

    // Protected hub IP or CIDR containing it must be refused.
    for target in ["192.0.2.42", "192.0.2.0/24", "198.51.100.10"] {
        let env_fw = sign_env(
            &hub_sk,
            "act-fw",
            "node-1",
            "firewall_block_ip",
            json!({"target": target, "ttl_seconds": 300}),
            Some("appr-1"),
            &format!("n-fw-{target}"),
            now,
            now + 60_000,
        );
        let res_fw = verify_and_execute(
            &env_fw,
            &hub_vk,
            "node-1",
            &policy,
            &mut nonces,
            now,
            &protected_runtime,
        )
        .await;
        assert!(!res_fw.ok, "expected refusal for protected target {target}");
    }

    // Disallowed unit for service_restart must be refused.
    let env_unit = sign_env(
        &hub_sk,
        "act-unit",
        "node-1",
        "service_restart",
        json!({"unit": "sshd.service"}),
        Some("appr-2"),
        "n-unit",
        now,
        now + 60_000,
    );
    let res_unit = verify_and_execute(
        &env_unit,
        &hub_vk,
        "node-1",
        &policy,
        &mut nonces,
        now,
        &protected_runtime,
    )
    .await;
    assert!(!res_unit.ok);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn state_key_permissions_and_revoke_wipe() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("state");
    let store = NodeStateStore::new(&dir);
    let _sk = store.load_or_create_signing_key().unwrap();
    let mode = std::fs::metadata(store.key_path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    store
        .save_identity(&astermon_node::state::NodeIdentity {
            node_id: "node-1".to_string(),
            label: "web-1".to_string(),
            hub_url: "ws://127.0.0.1:8270/api/ops/ws".to_string(),
            hub_pubkey_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_string(),
        })
        .unwrap();
    assert!(store.is_enrolled());

    store.clear_on_revoke().unwrap();
    assert!(!store.is_enrolled());
    assert!(!store.identity_path().exists());
    assert!(!store.key_path().exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schema_fixtures_agree_with_node_validator() {
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fixtures");
    assert!(fixtures_dir.is_dir(), "missing schemas/fixtures");

    let mut checked = 0usize;
    for (kind, expect_ok) in [("valid", true), ("invalid", false)] {
        let dir = fixtures_dir.join(kind);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(tool) = stem.strip_prefix("tools.") else {
                continue;
            };
            let raw = std::fs::read_to_string(&path).unwrap();
            let case: Value = serde_json::from_str(&raw).unwrap();
            let res = validate_tool_args(tool, &case);
            assert_eq!(
                res.is_ok(),
                expect_ok,
                "fixture mismatch for {tool} in {}: {case} -> {:?}",
                path.display(),
                res
            );
            checked += 1;
        }
    }
    assert!(checked >= 30, "expected >=30 tool fixtures, got {checked}");
}

#[test]
fn astermon_node_has_no_hub_axum_or_sqlx_dependencies() {
    let cargo_bin = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let out = Command::new(cargo_bin)
        .args(["metadata", "--format-version", "1", "--offline"])
        .current_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("cargo metadata");
    assert!(out.status.success(), "cargo metadata failed");
    let meta: Value = serde_json::from_slice(&out.stdout).unwrap();
    let resolve = meta["resolve"]["nodes"].as_array().unwrap();
    let node_pkg = resolve
        .iter()
        .find(|n| n["id"].as_str().unwrap_or("").contains("astermon-node"))
        .expect("astermon-node in resolve");

    let mut queue = vec![node_pkg["id"].as_str().unwrap().to_string()];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = queue.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if let Some(node) = resolve
            .iter()
            .find(|n| n["id"].as_str() == Some(id.as_str()))
        {
            for dep in node["dependencies"].as_array().unwrap() {
                queue.push(dep.as_str().unwrap().to_string());
            }
        }
    }

    let forbidden = ["axum", "sqlx", "tower-http", "reqwest", "astermon#"];
    for pkg_id in &visited {
        for bad in forbidden {
            assert!(
                !pkg_id.contains(bad),
                "astermon-node must not depend on {bad} (found {pkg_id})"
            );
        }
    }
}

#[tokio::test]
async fn local_node_self_protection_blocks_hub_units_and_variants() {
    let policy = Policy::from_toml_str(
        r#"
allowed_tools = ["service_restart", "service_reload"]
allowed_units = [
  "nginx.service",
  "astermon-hub.service",
  "astermon-node.service",
  "astermon-opencode-sidecar.service",
]
"#,
    )
    .unwrap();

    assert!(policy.allows_mutate_unit("nginx.service"));

    for blocked in [
        "astermon",
        "astermon.service",
        "ASTERMON.SERVICE",
        "astermon@1.service",
        "/etc/systemd/system/astermon.service",
        "--now astermon",
        "astermon-backup",
        "astermon-backup.service",
        "ASTERMON-BACKUP.TIMER",
        "astermon-backup@daily.service",
        "/etc/systemd/system/astermon-backup.timer",
        "astermon-hub",
        "astermon-hub.service",
        "ASTERMON-HUB.SERVICE",
        "astermon-hub@1.service",
        "/etc/systemd/system/astermon-hub.service",
        "--now astermon-hub",
        "astermon-hub-backup",
        "astermon-hub-backup.service",
        "ASTERMON-HUB-BACKUP.TIMER",
        "astermon-hub-backup@daily.service",
        "/etc/systemd/system/astermon-hub-backup.timer",
        "astermon-node",
        "astermon-node.service",
        "astermon-opencode-sidecar",
        "astermon-opencode-sidecar.service",
        "nginx.service --now",
    ] {
        assert!(
            !policy.allows_mutate_unit(blocked),
            "self-protection must reject mutate unit variant '{blocked}'"
        );
    }

    let hub_sk = SigningKey::from_bytes(&[7u8; 32]);
    let hub_vk = hub_sk.verifying_key();
    let mut nonces = NonceCache::new();
    let now = 1_700_000_000_000i64;
    let env = sign_env(
        &hub_sk,
        "act-self-prot",
        "node-local",
        "service_restart",
        json!({"unit": "astermon-hub.service"}),
        Some("appr-sp"),
        "n-sp-1",
        now,
        now + 60_000,
    );
    let res = verify_and_execute(&env, &hub_vk, "node-local", &policy, &mut nonces, now, &[]).await;
    assert!(!res.ok);
    assert!(
        res.error
            .as_deref()
            .unwrap_or("")
            .contains("not in policy.toml allowed_units"),
        "unexpected error: {:?}",
        res.error
    );
}

#[tokio::test]
async fn fail2ban_and_firewall_graceful_absence_when_missing() {
    let policy = Policy::from_toml_str(
        r#"
allowed_tools = ["fail2ban_status", "firewall_summary"]
sudo_firewall = false
"#,
    )
    .unwrap();
    let hub_sk = SigningKey::from_bytes(&[7u8; 32]);
    let hub_vk = hub_sk.verifying_key();
    let mut nonces = NonceCache::new();
    let now = 1_700_000_000_000i64;

    // On minimal CI/container hosts without fail2ban-client, fail2ban_status returns ok=true with status=not_installed or not_permitted (or real status if installed).
    let env_f2b = sign_env(
        &hub_sk,
        "act-f2b",
        "node-1",
        "fail2ban_status",
        json!({}),
        None,
        "n-f2b-1",
        now,
        now + 60_000,
    );
    let res_f2b =
        verify_and_execute(&env_f2b, &hub_vk, "node-1", &policy, &mut nonces, now, &[]).await;
    assert!(
        res_f2b.ok,
        "fail2ban_status must degrade gracefully: {:?}",
        res_f2b.error
    );
    if let Some(data) = res_f2b.data {
        if data.get("available") == Some(&json!(false)) {
            let st = data.get("status").and_then(|v| v.as_str()).unwrap_or("");
            assert!(
                st == "not_installed" || st == "not_permitted",
                "unexpected status: {st}"
            );
        }
    }
}
