//! Shared `ActionEnvelope` (S2), RFC 8785 JCS canonicalization, Ed25519 signing/verification,
//! and embedded JSON Schema Draft-07 validation against `schemas/` (S3).

use std::{collections::HashMap, sync::OnceLock};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use jsonschema::Validator;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const TOOL_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ValidationError {
    #[error("{0}")]
    Invalid(String),
}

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

/// Canonical source of truth for v1 tool classification & risk.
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
        "services_list" => Some(ToolSpec {
            name: "services_list",
            class: ToolClass::Read,
            risk: RiskLevel::Low,
        }),
        "pm2_status" => Some(ToolSpec {
            name: "pm2_status",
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
        "node.self_update" => Some(ToolSpec {
            name: "node.self_update",
            class: ToolClass::Mutate,
            risk: RiskLevel::High,
        }),
        _ => None,
    }
}

fn tool_validators() -> &'static HashMap<&'static str, Validator> {
    static VALIDATORS: OnceLock<HashMap<&'static str, Validator>> = OnceLock::new();
    VALIDATORS.get_or_init(|| {
        let raw_schemas: [(&str, &str); 18] = [
            (
                "node_overview",
                include_str!("../../../schemas/tools/node_overview.json"),
            ),
            (
                "service_status",
                include_str!("../../../schemas/tools/service_status.json"),
            ),
            (
                "failed_units",
                include_str!("../../../schemas/tools/failed_units.json"),
            ),
            (
                "journal_read",
                include_str!("../../../schemas/tools/journal_read.json"),
            ),
            (
                "disk_usage",
                include_str!("../../../schemas/tools/disk_usage.json"),
            ),
            (
                "top_processes",
                include_str!("../../../schemas/tools/top_processes.json"),
            ),
            (
                "listening_ports",
                include_str!("../../../schemas/tools/listening_ports.json"),
            ),
            (
                "firewall_summary",
                include_str!("../../../schemas/tools/firewall_summary.json"),
            ),
            (
                "fail2ban_status",
                include_str!("../../../schemas/tools/fail2ban_status.json"),
            ),
            (
                "config_read",
                include_str!("../../../schemas/tools/config_read.json"),
            ),
            (
                "service_reload",
                include_str!("../../../schemas/tools/service_reload.json"),
            ),
            (
                "fail2ban_unban",
                include_str!("../../../schemas/tools/fail2ban_unban.json"),
            ),
            (
                "service_restart",
                include_str!("../../../schemas/tools/service_restart.json"),
            ),
            (
                "firewall_block_ip",
                include_str!("../../../schemas/tools/firewall_block_ip.json"),
            ),
            (
                "fail2ban_ban",
                include_str!("../../../schemas/tools/fail2ban_ban.json"),
            ),
            (
                "services_list",
                include_str!("../../../schemas/tools/services_list.json"),
            ),
            (
                "pm2_status",
                include_str!("../../../schemas/tools/pm2_status.json"),
            ),
            (
                "node.self_update",
                include_str!("../../../schemas/tools/node.self_update.json"),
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

pub fn validate_tool_args(tool: &str, args: &Value) -> Result<(), ValidationError> {
    let validator = tool_validators()
        .get(tool)
        .ok_or_else(|| ValidationError::Invalid(format!("unknown tool: {tool}")))?;
    let errors: Vec<String> = validator.iter_errors(args).map(|e| e.to_string()).collect();
    if !errors.is_empty() {
        return Err(ValidationError::Invalid(format!(
            "invalid args for {tool}: {}",
            errors.join("; ")
        )));
    }
    if tool == "config_read" {
        if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
            validate_config_path(p)?;
        }
    }
    if matches!(
        tool,
        "service_status" | "service_reload" | "service_restart" | "journal_read"
    ) {
        if let Some(u) = args.get("unit").and_then(|v| v.as_str()) {
            validate_unit_name(u)?;
            if tool == "journal_read" {
                validate_journal_unit_allowlist(u)?;
            }
        }
    }
    if matches!(
        tool,
        "firewall_block_ip" | "fail2ban_ban" | "fail2ban_unban"
    ) {
        let field = if tool == "firewall_block_ip" {
            "target"
        } else {
            "ip"
        };
        if let Some(raw) = args.get(field).and_then(|v| v.as_str()) {
            validate_non_special_ipv4(raw, tool)?;
        }
    }
    Ok(())
}

pub fn validate_config_path(p: &str) -> Result<(), ValidationError> {
    if !p.starts_with('/')
        || p.ends_with('/')
        || p.ends_with('.')
        || p.contains("//")
        || p.contains('\0')
        || p.contains('%')
        || !p.is_ascii()
        || p.split('/').any(|seg| seg == ".." || seg == ".")
    {
        return Err(ValidationError::Invalid(
            "invalid args for config_read: non-canonical or unsafe path".into(),
        ));
    }

    let lower = p.to_ascii_lowercase();
    let denied_fragments = [
        ".key",
        ".pem",
        ".env",
        "htpasswd",
        "shadow",
        "sudoers",
        "secret",
        "id_rsa",
        "id_ed25519",
        "astermon.env",
        "astermon-hub.env",
    ];
    if denied_fragments.iter().any(|frag| lower.contains(frag)) {
        return Err(ValidationError::Invalid(
            "config_read denied: secret-bearing path excluded".into(),
        ));
    }

    const ALLOWED_PREFIXES: &[&str] = &[
        "/etc/nginx/",
        "/etc/fail2ban/",
        "/etc/systemd/system/",
        "/etc/astermon-hub/astermon-hub.toml",
        "/etc/ssh/sshd_config",
    ];
    if !ALLOWED_PREFIXES
        .iter()
        .any(|prefix| p == *prefix || (prefix.ends_with('/') && p.starts_with(prefix)))
    {
        return Err(ValidationError::Invalid(
            "config_read denied: path is outside the operational allowlist".into(),
        ));
    }
    Ok(())
}

fn validate_unit_name(u: &str) -> Result<(), ValidationError> {
    if u.starts_with('-')
        || u.starts_with('.')
        || u.starts_with('@')
        || u.contains("..")
        || u.matches('@').count() > 1
        || u.contains("@.")
    {
        return Err(ValidationError::Invalid(
            "invalid systemd unit name (leading '-', '..', or malformed '@' forbidden)".into(),
        ));
    }
    Ok(())
}

fn validate_journal_unit_allowlist(u: &str) -> Result<(), ValidationError> {
    const ALLOWED_BASES: &[&str] = &[
        "nginx",
        "caddy",
        "haproxy",
        "apache2",
        "httpd",
        "postgresql",
        "mariadb",
        "mysql",
        "redis",
        "fail2ban",
        "firewalld",
        "ufw",
        "sshd",
        "astermon",
        "astermon-opencode-sidecar",
        "docker",
        "containerd",
        "systemd-journald",
        "cron",
        "crond",
        "node_exporter",
    ];
    let stem = u
        .strip_suffix(".service")
        .or_else(|| u.strip_suffix(".socket"))
        .or_else(|| u.strip_suffix(".timer"))
        .unwrap_or(u);
    let base = stem.split('@').next().unwrap_or(stem);
    if !ALLOWED_BASES.contains(&base) {
        return Err(ValidationError::Invalid(format!(
            "journal_read denied: unit '{u}' is outside the operational journal allowlist"
        )));
    }
    Ok(())
}

fn validate_non_special_ipv4(raw: &str, tool: &str) -> Result<(), ValidationError> {
    let ip_part = raw.split('/').next().unwrap_or(raw);
    let ip: std::net::Ipv4Addr = ip_part
        .parse()
        .map_err(|_| ValidationError::Invalid(format!("invalid IPv4 address for {tool}")))?;
    if ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_link_local()
    {
        return Err(ValidationError::Invalid(format!(
            "refusing special/loopback/unspecified IPv4 target for {tool}: {ip}"
        )));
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
    use serde_json::json;

    #[test]
    fn services_list_and_pm2_status_classification_and_validation() {
        let svc = tool_spec("services_list").expect("services_list spec");
        assert_eq!(svc.class, ToolClass::Read);
        assert_eq!(svc.risk, RiskLevel::Low);

        let pm2 = tool_spec("pm2_status").expect("pm2_status spec");
        assert_eq!(pm2.class, ToolClass::Read);
        assert_eq!(pm2.risk, RiskLevel::Low);

        assert!(validate_tool_args("services_list", &json!({})).is_ok());
        assert!(validate_tool_args("services_list", &json!({"state": "failed"})).is_ok());
        assert!(validate_tool_args("services_list", &json!({"state": "bogus"})).is_err());
        assert!(validate_tool_args("pm2_status", &json!({})).is_ok());
        assert!(validate_tool_args("pm2_status", &json!({"extra": 1})).is_err());
    }

    #[test]
    fn hub_config_path_and_env_denylist() {
        assert!(validate_config_path("/etc/astermon-hub/astermon-hub.toml").is_ok());
        assert!(validate_config_path("/etc/astermon/astermon.toml").is_err());
        assert!(validate_config_path("/etc/astermon/astermon.env").is_err());
        assert!(validate_config_path("/etc/astermon-hub/astermon-hub.env").is_err());
    }
}
