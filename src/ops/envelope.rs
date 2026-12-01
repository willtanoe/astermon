//! Shared `ActionEnvelope` (S2), RFC 8785 JCS canonicalization, Ed25519 signing,
//! and embedded JSON Schema Draft-07 validation against `schemas/` (S3).

use std::{collections::HashMap, sync::OnceLock};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use jsonschema::Validator;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};

pub const TOOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolClass {
    Read,
    Mutate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    High,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub name: &'static str,
    pub class: ToolClass,
    pub risk: RiskLevel,
}

impl ToolSpec {
    pub fn as_class_str(&self) -> &'static str {
        match self.class {
            ToolClass::Read => "read",
            ToolClass::Mutate => "mutate",
        }
    }

    pub fn as_risk_str(&self) -> &'static str {
        match self.risk {
            RiskLevel::Low => "low",
            RiskLevel::High => "high",
        }
    }
}

/// Hub-local source of truth for v1 tool classification & risk.
/// `shell_command` is intentionally absent.
pub fn tool_spec(tool: &str) -> Option<ToolSpec> {
    match tool {
        "node_overview" => Some(ToolSpec {
            name: "node_overview",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "service_status" => Some(ToolSpec {
            name: "service_status",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "failed_units" => Some(ToolSpec {
            name: "failed_units",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "journal_read" => Some(ToolSpec {
            name: "journal_read",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "disk_usage" => Some(ToolSpec {
            name: "disk_usage",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "top_processes" => Some(ToolSpec {
            name: "top_processes",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "listening_ports" => Some(ToolSpec {
            name: "listening_ports",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "firewall_summary" => Some(ToolSpec {
            name: "firewall_summary",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "fail2ban_status" => Some(ToolSpec {
            name: "fail2ban_status",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "config_read" => Some(ToolSpec {
            name: "config_read",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "service_reload" => Some(ToolSpec {
            name: "service_reload",
            class: ToolClass::Mutate,
            risk: RiskLevel::Low,
        }),
        "fail2ban_unban" => Some(ToolSpec {
            name: "fail2ban_unban",
            class: ToolClass::Mutate,
            risk: RiskLevel::Low,
        }),
        "service_restart" => Some(ToolSpec {
            name: "service_restart",
            class: ToolClass::Mutate,
            risk: RiskLevel::High,
        }),
        "firewall_block_ip" => Some(ToolSpec {
            name: "firewall_block_ip",
            class: ToolClass::Mutate,
            risk: RiskLevel::High,
        }),
        "fail2ban_ban" => Some(ToolSpec {
            name: "fail2ban_ban",
            class: ToolClass::Mutate,
            risk: RiskLevel::High,
        }),
        _ => None,
    }
}

fn tool_validators() -> &'static HashMap<&'static str, Validator> {
    static VALIDATORS: OnceLock<HashMap<&'static str, Validator>> = OnceLock::new();
    VALIDATORS.get_or_init(|| {
        let raw_schemas: [(&str, &str); 15] = [
            (
                "node_overview",
                include_str!("../../schemas/tools/node_overview.json"),
            ),
            (
                "service_status",
                include_str!("../../schemas/tools/service_status.json"),
            ),
            (
                "failed_units",
                include_str!("../../schemas/tools/failed_units.json"),
            ),
            (
                "journal_read",
                include_str!("../../schemas/tools/journal_read.json"),
            ),
            (
                "disk_usage",
                include_str!("../../schemas/tools/disk_usage.json"),
            ),
            (
                "top_processes",
                include_str!("../../schemas/tools/top_processes.json"),
            ),
            (
                "listening_ports",
                include_str!("../../schemas/tools/listening_ports.json"),
            ),
            (
                "firewall_summary",
                include_str!("../../schemas/tools/firewall_summary.json"),
            ),
            (
                "fail2ban_status",
                include_str!("../../schemas/tools/fail2ban_status.json"),
            ),
            (
                "config_read",
                include_str!("../../schemas/tools/config_read.json"),
            ),
            (
                "service_reload",
                include_str!("../../schemas/tools/service_reload.json"),
            ),
            (
                "fail2ban_unban",
                include_str!("../../schemas/tools/fail2ban_unban.json"),
            ),
            (
                "service_restart",
                include_str!("../../schemas/tools/service_restart.json"),
            ),
            (
                "firewall_block_ip",
                include_str!("../../schemas/tools/firewall_block_ip.json"),
            ),
            (
                "fail2ban_ban",
                include_str!("../../schemas/tools/fail2ban_ban.json"),
            ),
        ];
        let mut map = HashMap::new();
        for (name, src) in raw_schemas {
            let schema_val: Value = serde_json::from_str(src)
                .unwrap_or_else(|e| panic!("invalid embedded schema {name}: {e}"));
            let validator = jsonschema::validator_for(&schema_val)
                .unwrap_or_else(|e| panic!("cannot compile schema {name}: {e}"));
            map.insert(name, validator);
        }
        map
    })
}

pub fn validate_tool_args(tool: &str, args: &Value) -> AppResult<()> {
    let validator = tool_validators()
        .get(tool)
        .ok_or_else(|| AppError::bad_request(format!("unknown tool: {tool}")))?;
    let errors: Vec<String> = validator.iter_errors(args).map(|e| e.to_string()).collect();
    if !errors.is_empty() {
        return Err(AppError::bad_request(format!(
            "invalid args for {tool}: {}",
            errors.join("; ")
        )));
    }
    if tool == "config_read" {
        if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
            if p.split('/').any(|seg| seg == "..") {
                return Err(AppError::bad_request(
                    "invalid args for config_read: '..' path traversal segments are forbidden",
                ));
            }
        }
    }
    Ok(())
}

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

pub fn jcs(value: &Value) -> String {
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

pub fn verify_envelope_at(verifying_key: &VerifyingKey, env: &ActionEnvelope, now_ms: i64) -> bool {
    if now_ms >= env.expires_at {
        return false;
    }
    verify_envelope_rust(verifying_key, env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_and_tool_specs_cover_all_v1_tools() {
        assert!(tool_spec("shell_command").is_none());
        assert_eq!(tool_spec("service_status").unwrap().class, ToolClass::Read);
        assert_eq!(tool_spec("service_reload").unwrap().risk, RiskLevel::Low);
        assert_eq!(tool_spec("service_restart").unwrap().risk, RiskLevel::High);

        assert!(validate_tool_args("service_status", &json!({"unit": "nginx.service"})).is_ok());
        assert!(validate_tool_args("service_status", &json!({"unit": "$(rm -rf /)"})).is_err());
        assert!(validate_tool_args("node_overview", &json!({})).is_ok());
    }
}
