//! Shared WebSocket protocol frames between Hub (`/api/ops/ws`) and `astermon-node`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Domain-separated message signed by a node in response to a `challenge`.
pub fn auth_challenge_message(node_id: &str, nonce: &str) -> String {
    format!("astermon-node-auth:v1:{node_id}:{nonce}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeInbound {
    Enroll {
        token: String,
        pubkey_b64: String,
    },
    Hello {
        node_id: String,
        #[serde(default)]
        agent_version: String,
        #[serde(default)]
        supported_tools: Vec<String>,
    },
    Proof {
        node_id: String,
        nonce: String,
        signature_b64: String,
    },
    Heartbeat {
        #[serde(default)]
        ts: Option<i64>,
    },
    Result {
        action_id: String,
        ok: bool,
        #[serde(default)]
        exit_code: Option<i32>,
        #[serde(default)]
        stdout: Option<String>,
        #[serde(default)]
        stderr: Option<String>,
        #[serde(default)]
        data: Option<Value>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        duration_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HubOutbound {
    Enrolled {
        node_id: String,
        label: String,
        hub_pubkey_b64: String,
    },
    Challenge {
        nonce: String,
        hub_pubkey_b64: String,
    },
    Authenticated {
        node_id: String,
        hub_pubkey_b64: String,
    },
    HeartbeatAck {
        ts: i64,
    },
    Action {
        envelope: Value,
    },
    Revoke {
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionResultPayload {
    pub action_id: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub data: Option<Value>,
    pub error: Option<String>,
    pub duration_ms: Option<u64>,
}

/// Compute the canonical SHA-256 fingerprint (`sha256:<64-lowercase-hex>`) of a base64-encoded
/// 32-byte Ed25519 hub verifying key.
pub fn hub_pubkey_fingerprint(pubkey_b64: &str) -> Result<String, String> {
    use base64::Engine as _;
    use sha2::Digest as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(pubkey_b64.trim())
        .map_err(|e| format!("invalid hub_pubkey_b64: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "invalid hub_pubkey_b64 length: expected 32 bytes, got {}",
            bytes.len()
        ));
    }
    let digest = sha2::Sha256::digest(&bytes);
    Ok(format!("sha256:{}", hex::encode(digest)))
}

/// Verify a base64-encoded Ed25519 hub verifying key against an expected fingerprint
/// (`sha256:<64-hex>` or bare `<64-hex>`, case-insensitive).
pub fn verify_hub_pubkey_fingerprint(pubkey_b64: &str, expected: &str) -> Result<(), String> {
    let trimmed = expected.trim();
    let hex_part = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if hex_part.len() != 64 || !hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "invalid hub fingerprint '{trimmed}': expected sha256:<64-hex>"
        ));
    }
    let normalized_expected = format!("sha256:{}", hex_part.to_ascii_lowercase());
    let actual = hub_pubkey_fingerprint(pubkey_b64)?;
    if actual != normalized_expected {
        return Err(format!(
            "hub public key fingerprint mismatch: expected {normalized_expected}, got {actual}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_computes_and_verifies_case_insensitively() {
        let pk = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let fp = hub_pubkey_fingerprint(pk).unwrap();
        assert!(fp.starts_with("sha256:"));
        assert_eq!(fp.len(), 7 + 64);
        verify_hub_pubkey_fingerprint(pk, &fp).unwrap();
        verify_hub_pubkey_fingerprint(pk, &fp.strip_prefix("sha256:").unwrap().to_uppercase())
            .unwrap();
        let wrong = format!("sha256:{}", "0".repeat(64));
        let err = verify_hub_pubkey_fingerprint(pk, &wrong).unwrap_err();
        assert!(err.contains("mismatch"), "unexpected err: {err}");
    }
}
