//! Shared WebSocket protocol frames between Hub (`/api/ops/ws`) and `astermon-node`.

use std::collections::HashMap;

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
        metrics: Option<Box<HeartbeatMetrics>>,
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

/// Reason codes for absent telemetry metrics (never reported as a fake `0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricReasonCode {
    AgentTooOld,
    NotSupported,
    CollectFailed,
    Pending,
}

impl MetricReasonCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AgentTooOld => "agent_too_old",
            Self::NotSupported => "not_supported",
            Self::CollectFailed => "collect_failed",
            Self::Pending => "pending",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CpuBreakdown {
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub steal: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MountMetric {
    pub mount: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub used_percent: f32,
    #[serde(default)]
    pub inode_used_percent: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NetMetric {
    pub name: String,
    #[serde(default)]
    pub rx_bps: Option<u64>,
    #[serde(default)]
    pub tx_bps: Option<u64>,
    #[serde(default)]
    pub rx_errors: Option<u64>,
    #[serde(default)]
    pub tx_errors: Option<u64>,
    #[serde(default)]
    pub rx_drops: Option<u64>,
    #[serde(default)]
    pub tx_drops: Option<u64>,
    #[serde(default)]
    pub link_up: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FailedUnitMetric {
    pub name: String,
    #[serde(default)]
    pub since_ts: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStateMetric {
    pub name: String,
    pub active_state: String,
    #[serde(default)]
    pub sub_state: Option<String>,
}

/// Maps each camelCase `HeartbeatMetrics` field to the agent version that introduced it.
pub const FIELD_INTRODUCED_IN: &[(&str, &str)] = &[
    ("osShort", "0.10.0"),
    ("kernelShort", "0.10.0"),
    ("arch", "0.10.0"),
    ("cores", "0.10.0"),
    ("uptimeSecs", "0.10.0"),
    ("load1", "0.10.0"),
    ("load5", "0.10.0"),
    ("load15", "0.10.0"),
    ("memTotalKb", "0.10.0"),
    ("memUsedPercent", "0.10.0"),
    ("swapTotalKb", "0.10.0"),
    ("swapUsedKb", "0.10.0"),
    ("selfUpdateHelperReady", "0.10.0"),
    ("cpuPercent", "0.12.0"),
    ("cpuBreakdown", "0.12.0"),
    ("cpuPerCore", "0.12.0"),
    ("memAvailableKb", "0.12.0"),
    ("memCachedBuffersKb", "0.12.0"),
    ("swapInBps", "0.12.0"),
    ("swapOutBps", "0.12.0"),
    ("mounts", "0.12.0"),
    ("diskReadBps", "0.12.0"),
    ("diskWriteBps", "0.12.0"),
    ("netInterfaces", "0.12.0"),
    ("bootTimeTs", "0.12.0"),
    ("processCount", "0.12.0"),
    ("zombieCount", "0.12.0"),
    ("failedUnits", "0.12.0"),
    ("watchlistServices", "0.12.0"),
    ("rebootRequired", "0.12.0"),
    ("timeSyncStatus", "0.12.0"),
    ("hostname", "0.12.0"),
    ("primaryIp", "0.12.0"),
    ("metricErrors", "0.12.0"),
];

pub fn field_introduced_in(camel_field: &str) -> Option<&'static str> {
    FIELD_INTRODUCED_IN
        .iter()
        .find(|(k, _)| *k == camel_field)
        .map(|(_, v)| *v)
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
    #[serde(default)]
    pub cpu_percent: Option<f32>,
    #[serde(default)]
    pub cpu_breakdown: Option<CpuBreakdown>,
    #[serde(default)]
    pub cpu_per_core: Option<Vec<f32>>,
    #[serde(default)]
    pub mem_available_kb: Option<u64>,
    #[serde(default)]
    pub mem_cached_buffers_kb: Option<u64>,
    #[serde(default)]
    pub swap_in_bps: Option<u64>,
    #[serde(default)]
    pub swap_out_bps: Option<u64>,
    #[serde(default)]
    pub mounts: Option<Vec<MountMetric>>,
    #[serde(default)]
    pub disk_read_bps: Option<u64>,
    #[serde(default)]
    pub disk_write_bps: Option<u64>,
    #[serde(default)]
    pub net_interfaces: Option<Vec<NetMetric>>,
    #[serde(default)]
    pub boot_time_ts: Option<i64>,
    #[serde(default)]
    pub process_count: Option<u32>,
    #[serde(default)]
    pub zombie_count: Option<u32>,
    #[serde(default)]
    pub failed_units: Option<Vec<FailedUnitMetric>>,
    #[serde(default)]
    pub watchlist_services: Option<Vec<ServiceStateMetric>>,
    #[serde(default)]
    pub reboot_required: Option<bool>,
    #[serde(default)]
    pub time_sync_status: Option<String>,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub primary_ip: Option<String>,
    #[serde(default)]
    pub metric_errors: Option<HashMap<String, String>>,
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

    #[test]
    fn heartbeat_v0111_old_node_to_new_hub_and_new_node_to_old_hub() {
        // Real serialized Heartbeat frame from a v0.11.1 node
        let v0111_json = r#"{
            "type": "heartbeat",
            "ts": 1733500000000,
            "metrics": {
                "osShort": "AlmaLinux 10.2 (Lavender Lion)",
                "kernelShort": "6.12.0-55.el10.x86_64",
                "arch": "x86_64",
                "cores": 4,
                "uptimeSecs": 86400,
                "load1": 0.42,
                "load5": 0.35,
                "load15": 0.28,
                "memTotalKb": 8192000,
                "memUsedPercent": 34.5,
                "swapTotalKb": 2097152,
                "swapUsedKb": 0,
                "selfUpdateHelperReady": true
            }
        }"#;

        let parsed: NodeInbound = serde_json::from_str(v0111_json).unwrap();
        match parsed {
            NodeInbound::Heartbeat {
                ts,
                metrics: Some(m),
            } => {
                assert_eq!(ts, Some(1_733_500_000_000));
                assert_eq!(m.cores, Some(4));
                assert_eq!(m.load1, Some(0.42));
                assert_eq!(m.self_update_helper_ready, Some(true));
                assert!(m.cpu_percent.is_none());
                assert!(m.mounts.is_none());
                assert!(m.failed_units.is_none());
                assert!(m.metric_errors.is_none());
            }
            other => panic!("expected Heartbeat with metrics, got {other:?}"),
        }

        // Exact v0.11.1 HeartbeatMetrics schema (without 0.12.0 fields)
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct V0111HeartbeatMetrics {
            #[serde(default)]
            os_short: Option<String>,
            #[serde(default)]
            kernel_short: Option<String>,
            #[serde(default)]
            arch: Option<String>,
            #[serde(default)]
            cores: Option<u64>,
            #[serde(default)]
            uptime_secs: Option<u64>,
            #[serde(default)]
            load1: Option<f64>,
            #[serde(default)]
            load5: Option<f64>,
            #[serde(default)]
            load15: Option<f64>,
            #[serde(default)]
            mem_total_kb: Option<u64>,
            #[serde(default)]
            mem_used_percent: Option<f64>,
            #[serde(default)]
            swap_total_kb: Option<u64>,
            #[serde(default)]
            swap_used_kb: Option<u64>,
            #[serde(default)]
            self_update_helper_ready: Option<bool>,
        }

        #[derive(Debug, Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum V0111NodeInbound {
            Heartbeat {
                #[serde(default)]
                ts: Option<i64>,
                #[serde(default)]
                metrics: Option<V0111HeartbeatMetrics>,
            },
        }

        let new_metrics = HeartbeatMetrics {
            os_short: Some("Ubuntu 24.04".into()),
            cores: Some(8),
            cpu_percent: Some(27.5),
            cpu_breakdown: Some(CpuBreakdown {
                user: 20.0,
                system: 5.0,
                iowait: 2.0,
                steal: 0.5,
            }),
            cpu_per_core: Some(vec![25.0, 30.0]),
            mounts: Some(vec![MountMetric {
                mount: "/".into(),
                fs_type: "ext4".into(),
                total_bytes: 100_000,
                used_bytes: 40_000,
                free_bytes: 60_000,
                used_percent: 40.0,
                inode_used_percent: Some(12.5),
            }]),
            failed_units: Some(vec![FailedUnitMetric {
                name: "nginx.service".into(),
                since_ts: None,
            }]),
            ..Default::default()
        };
        let new_frame = NodeInbound::Heartbeat {
            ts: Some(1_733_500_015_000),
            metrics: Some(Box::new(new_metrics)),
        };
        let new_json = serde_json::to_string(&new_frame).unwrap();
        let old_parsed: V0111NodeInbound = serde_json::from_str(&new_json).unwrap();
        match old_parsed {
            V0111NodeInbound::Heartbeat {
                ts,
                metrics: Some(m),
            } => {
                assert_eq!(ts, Some(1_733_500_015_000));
                assert_eq!(m.os_short.as_deref(), Some("Ubuntu 24.04"));
                assert_eq!(m.cores, Some(8));
            }
            other => panic!("expected old hub to parse new heartbeat, got {other:?}"),
        }
    }

    #[test]
    fn field_introduced_in_covers_all_heartbeat_metrics_fields() {
        let full_json = serde_json::to_value(HeartbeatMetrics::default()).unwrap();
        let obj = full_json.as_object().unwrap();
        for key in obj.keys() {
            assert!(
                field_introduced_in(key).is_some(),
                "FIELD_INTRODUCED_IN missing entry for '{key}'"
            );
        }
        assert!(!obj.contains_key("osUpdatesPending"));
    }
}
