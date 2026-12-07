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
        #[serde(default)]
        metrics: Option<HeartbeatMetrics>,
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
    RequestUpdateTarball {
        action_id: String,
        version: String,
        arch: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatMetrics {
    #[serde(default)]
    pub os_short: Option<String>,
    #[serde(default)]
    pub kernel_short: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub cores: Option<u64>,
    #[serde(default)]
    pub uptime_secs: Option<u64>,
    #[serde(default)]
    pub load1: Option<f64>,
    #[serde(default)]
    pub load5: Option<f64>,
    #[serde(default)]
    pub load15: Option<f64>,
    #[serde(default)]
    pub mem_total_kb: Option<u64>,
    #[serde(default)]
    pub mem_used_percent: Option<f64>,
    #[serde(default)]
    pub swap_total_kb: Option<u64>,
    #[serde(default)]
    pub swap_used_kb: Option<u64>,
    #[serde(default)]
    pub self_update_helper_ready: Option<bool>,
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
    UpdateTarballChunk {
        action_id: String,
        index: u32,
        total_chunks: u32,
        sha256: String,
        data_b64: String,
    },
    UpdateTarballError {
        action_id: String,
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

/// Parse a release version (`X.Y.Z` or `X.Y.Z-rcN` with `N >= 1`) into a comparable tuple.
pub fn parse_release_semver(v: &str) -> Result<(u64, u64, u64, u8, u64), String> {
    let trimmed = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let (core, rc_part) = match trimmed.split_once("-rc") {
        Some((c, r)) => (c, Some(r)),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let maj: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid semver '{v}'"))?;
    let min: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid semver '{v}'"))?;
    let pat: u64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid semver '{v}'"))?;
    if parts.next().is_some() {
        return Err(format!("invalid semver '{v}'"));
    }
    if let Some(rc_s) = rc_part {
        let rc_num: u64 = rc_s
            .parse()
            .ok()
            .filter(|&n| n >= 1)
            .ok_or_else(|| format!("invalid rc semver '{v}'"))?;
        Ok((maj, min, pat, 0, rc_num))
    } else {
        Ok((maj, min, pat, 1, 0))
    }
}

/// Returns `true` iff `candidate` is strictly newer than `current`.
pub fn is_semver_newer(candidate: &str, current: &str) -> Result<bool, String> {
    Ok(parse_release_semver(candidate)? > parse_release_semver(current)?)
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

    #[test]
    fn heartbeat_0101_payload_and_unknown_fields_deserialize_cleanly() {
        // Exact 0.10.1 heartbeat JSON (no metrics field)
        let old_hb = r#"{"type":"heartbeat","ts":1700000000}"#;
        let parsed: NodeInbound = serde_json::from_str(old_hb).unwrap();
        match parsed {
            NodeInbound::Heartbeat { ts, metrics } => {
                assert_eq!(ts, Some(1_700_000_000));
                assert!(metrics.is_none());
            }
            other => panic!("expected Heartbeat, got {other:?}"),
        }

        // Future extra unknown fields on both NodeInbound and HubOutbound are ignored, not rejected
        let extra_in = r#"{"type":"heartbeat","ts":1700000001,"futureField":{"nested":true}}"#;
        let parsed_extra: NodeInbound = serde_json::from_str(extra_in).unwrap();
        assert!(matches!(
            parsed_extra,
            NodeInbound::Heartbeat {
                ts: Some(1_700_000_001),
                metrics: None
            }
        ));

        let extra_out = r#"{"type":"heartbeat_ack","ts":1700000002,"serverExtra":"ok"}"#;
        let parsed_out: HubOutbound = serde_json::from_str(extra_out).unwrap();
        assert!(matches!(
            parsed_out,
            HubOutbound::HeartbeatAck { ts: 1_700_000_002 }
        ));
    }
}
