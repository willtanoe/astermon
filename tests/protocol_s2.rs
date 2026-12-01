//! Spike S2: ActionEnvelope builder, RFC 8785 JCS canonicalization,
//! SHA-256 action_hash, Ed25519 signing, and cross-language test vectors.

use std::{fs, path::Path};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionEnvelope {
    pub action_id: String,
    pub node_id: String,
    pub tool: String,
    pub tool_version: u32,
    pub args: Value,
    pub nonce: String,
    pub issued_at: i64,
    pub expires_at: i64,
    pub action_hash: String,
    pub approval_id: Option<String>,
    pub signature: String,
}

fn jcs(value: &Value) -> String {
    serde_json_canonicalizer::to_string(value).expect("JCS canonicalization")
}

pub fn compute_action_hash(node_id: &str, tool: &str, tool_version: u32, args: &Value) -> String {
    let canonical = jcs(&json!({
        "node_id": node_id,
        "tool": tool,
        "tool_version": tool_version,
        "args": args,
    }));
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

pub fn signing_payload(env: &ActionEnvelope) -> String {
    jcs(&json!({
        "action_id": env.action_id,
        "node_id": env.node_id,
        "tool": env.tool,
        "tool_version": env.tool_version,
        "args": env.args,
        "nonce": env.nonce,
        "issued_at": env.issued_at,
        "expires_at": env.expires_at,
        "action_hash": env.action_hash,
        "approval_id": env.approval_id,
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn build_signed_envelope(
    signing_key: &SigningKey,
    action_id: &str,
    node_id: &str,
    tool: &str,
    tool_version: u32,
    args: Value,
    nonce: &str,
    issued_at: i64,
    expires_at: i64,
    approval_id: Option<&str>,
) -> ActionEnvelope {
    let action_hash = compute_action_hash(node_id, tool, tool_version, &args);
    let mut env = ActionEnvelope {
        action_id: action_id.to_string(),
        node_id: node_id.to_string(),
        tool: tool.to_string(),
        tool_version,
        args,
        nonce: nonce.to_string(),
        issued_at,
        expires_at,
        action_hash,
        approval_id: approval_id.map(str::to_string),
        signature: String::new(),
    };
    let payload = signing_payload(&env);
    let sig: Signature = signing_key.sign(payload.as_bytes());
    env.signature = B64.encode(sig.to_bytes());
    env
}

pub fn verify_envelope_rust(verifying_key: &VerifyingKey, env: &ActionEnvelope) -> bool {
    let expected_hash = compute_action_hash(&env.node_id, &env.tool, env.tool_version, &env.args);
    if expected_hash != env.action_hash {
        return false;
    }
    let Ok(sig_bytes) = B64.decode(env.signature.as_bytes()) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig_bytes) else {
        return false;
    };
    let payload = signing_payload(env);
    verifying_key.verify(payload.as_bytes(), &sig).is_ok()
}

fn test_signing_key() -> SigningKey {
    SigningKey::from_bytes(&[0x42u8; 32])
}

const ISSUED_AT: i64 = 1_796_137_200_000;

fn sample_read_envelope(signing_key: &SigningKey) -> ActionEnvelope {
    build_signed_envelope(
        signing_key,
        "act_01J0000000000000000101",
        "web-01",
        "service_status",
        1,
        json!({"unit": "nginx.service"}),
        "nonce_read_0123456789abcdef",
        ISSUED_AT,
        ISSUED_AT + 60_000,
        None,
    )
}

fn sample_mutate_envelope(signing_key: &SigningKey) -> ActionEnvelope {
    build_signed_envelope(
        signing_key,
        "act_01J0000000000000000102",
        "web-01",
        "service_restart",
        1,
        json!({"unit": "nginx.service"}),
        "nonce_mut_0123456789abcdef",
        ISSUED_AT,
        ISSUED_AT + 600_000,
        Some("apr_01J0000000000000000201"),
    )
}

#[test]
fn s2_read_envelope_signs_and_verifies() {
    let sk = test_signing_key();
    let vk = sk.verifying_key();
    let env = sample_read_envelope(&sk);
    assert!(verify_envelope_rust(&vk, &env));
}

#[test]
fn s2_mutate_envelope_signs_and_verifies() {
    let sk = test_signing_key();
    let vk = sk.verifying_key();
    let env = sample_mutate_envelope(&sk);
    assert!(verify_envelope_rust(&vk, &env));
}

#[test]
fn s2_bad_hash_signed_envelope_is_rejected() {
    let sk = test_signing_key();
    let vk = sk.verifying_key();
    let mut env = sample_read_envelope(&sk);
    env.nonce = "nonce_badhash_0123456789abcd".to_string();
    env.action_hash = "0".repeat(64);
    let sig = sk.sign(signing_payload(&env).as_bytes());
    env.signature = B64.encode(sig.to_bytes());
    assert!(!verify_envelope_rust(&vk, &env));
}

#[test]
fn s2_jcs_canonicalization_matches_shared_vector() {
    let jcs_sample = json!({
        "z": 1.0,
        "a": {"d": true, "b": [3, 1, 2], "c": "halo\n"},
        "m": null
    });
    let jcs_canonical = jcs(&jcs_sample);
    let vector_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/fixtures/s2-vectors.json");
    let on_disk: Value = serde_json::from_str(&fs::read_to_string(&vector_path).unwrap()).unwrap();
    assert_eq!(on_disk["jcs_canonical"].as_str().unwrap(), jcs_canonical);
}

#[test]
fn s2_shared_vectors_file_matches_rust_output() {
    let sk = test_signing_key();
    let vk = sk.verifying_key();
    let read_env = sample_read_envelope(&sk);
    let mutate_env = sample_mutate_envelope(&sk);
    let mut bad_hash_env = read_env.clone();
    bad_hash_env.nonce = "nonce_badhash_0123456789abcd".to_string();
    bad_hash_env.action_hash = "0".repeat(64);
    let bad_hash_sig = sk.sign(signing_payload(&bad_hash_env).as_bytes());
    bad_hash_env.signature = B64.encode(bad_hash_sig.to_bytes());

    let jcs_sample = json!({
        "z": 1.0,
        "a": {"d": true, "b": [3, 1, 2], "c": "halo\n"},
        "m": null
    });
    let expected_doc = json!({
        "hub_pubkey_b64": B64.encode(vk.to_bytes()),
        "now_ms": ISSUED_AT + 10_000,
        "jcs_sample": jcs_sample,
        "jcs_canonical": jcs(&jcs_sample),
        "read_envelope": read_env,
        "mutate_envelope": mutate_env,
        "bad_hash_signed_envelope": bad_hash_env,
    });

    let vector_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/fixtures/s2-vectors.json");
    let on_disk: Value = serde_json::from_str(&fs::read_to_string(&vector_path).unwrap()).unwrap();
    assert_eq!(
        on_disk, expected_doc,
        "s2-vectors.json must match Rust output"
    );
}
