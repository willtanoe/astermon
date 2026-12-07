//! Spike S2: ActionEnvelope builder, RFC 8785 JCS canonicalization,
//! SHA-256 action_hash, Ed25519 signing, and cross-language test vectors.

use std::{fs, path::Path};

use astermon_hub::ops::envelope::{
    build_signed_envelope, jcs, signing_payload, verify_envelope_rust, ActionEnvelope,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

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

#[test]
fn v0104_cross_version_golden_vectors_match_and_verify() {
    use astermon_hub::ops::envelope::verify_envelope_at;
    use ed25519_dalek::VerifyingKey;

    let sk = test_signing_key();
    let fixture_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/fixtures/v0.10.4-signed-actions.json");
    let doc: Value = serde_json::from_str(&fs::read_to_string(&fixture_path).unwrap()).unwrap();
    let pubkey_bytes = B64.decode(doc["hub_pubkey_b64"].as_str().unwrap()).unwrap();
    let vk = VerifyingKey::from_bytes(&pubkey_bytes.try_into().unwrap()).unwrap();
    let now_ms = doc["now_ms"].as_i64().unwrap();

    let vectors = doc["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), 3);

    for entry in vectors {
        let name = entry["name"].as_str().unwrap();
        let expected_canonical = entry["canonical_bytes"].as_str().unwrap();
        let env: ActionEnvelope = serde_json::from_value(entry["envelope"].clone()).unwrap();

        assert!(
            verify_envelope_rust(&vk, &env),
            "{name}: verify_envelope_rust failed"
        );
        assert!(
            verify_envelope_at(&vk, &env, now_ms),
            "{name}: verify_envelope_at failed"
        );

        let rebuilt = build_signed_envelope(
            &sk,
            &env.action_id,
            &env.node_id,
            &env.tool,
            env.tool_version,
            env.args.clone(),
            &env.nonce,
            env.issued_at,
            env.expires_at,
            env.approval_id.as_deref(),
        );
        assert_eq!(
            signing_payload(&rebuilt),
            expected_canonical,
            "{name}: canonical_bytes mismatch"
        );
        assert_eq!(
            rebuilt.action_hash, env.action_hash,
            "{name}: action_hash mismatch"
        );
        assert_eq!(
            rebuilt.signature, env.signature,
            "{name}: signature mismatch"
        );
    }
}
