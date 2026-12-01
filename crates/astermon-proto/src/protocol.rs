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
