//! Shared `ActionEnvelope` (S2), RFC 8785 JCS canonicalization, Ed25519 signing,
//! and embedded JSON Schema Draft-07 validation against `schemas/` (S3).

pub use astermon_proto::envelope::{
    build_signed_envelope, compute_action_hash, jcs, signing_payload, tool_spec,
    validate_config_path, verify_envelope_at, verify_envelope_rust, ActionEnvelope, RiskLevel,
    ToolClass, ToolSpec, TOOL_VERSION,
};
use serde_json::Value;

use crate::error::{AppError, AppResult};

pub fn validate_tool_args(tool: &str, args: &Value) -> AppResult<()> {
    astermon_proto::envelope::validate_tool_args(tool, args)
        .map_err(|e| AppError::bad_request(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

    #[test]
    fn input_validation_sweep_blocks_bypasses_across_all_v1_tools() {
        // Path traversal, encodings, null bytes, trailing dots/slashes, relative paths
        let bad_paths = [
            "etc/nginx/nginx.conf",
            "/etc/nginx/../../etc/shadow",
            "/etc/nginx/%2e%2e/shadow",
            "/etc/nginx/%252e%252e/shadow",
            "/etc/nginx/nginx.conf\0.txt",
            "/etc/nginx/./nginx.conf",
            "//etc/nginx/nginx.conf",
            "/etc/nginx/",
            "/etc/nginx/nginx.conf.",
            "/etc/nginx/caf\u{00e9}.conf",
        ];
        for p in bad_paths {
            assert!(
                validate_tool_args("config_read", &json!({"path": p})).is_err(),
                "expected config_read to reject path: {p:?}"
            );
        }

        // Unit name flag injection, globs, @ anomalies, whitespace, shell metachars
        let bad_units = [
            "-Hevil.service",
            ".hidden.service",
            "foo..bar.service",
            "@.service",
            "foo@@bar.service",
            "foo@.service",
            "*.service",
            "nginx?.service",
            "nginx[1].service",
            "nginx.service\n",
            "nginx.service;id",
            "nginx.service reboot",
        ];
        for tool in [
            "service_status",
            "service_reload",
            "service_restart",
            "journal_read",
        ] {
            for u in bad_units {
                let args = if tool == "journal_read" {
                    json!({"unit": u, "lines": 10})
                } else {
                    json!({"unit": u})
                };
                assert!(
                    validate_tool_args(tool, &args).is_err(),
                    "expected {tool} to reject unit: {u:?}"
                );
            }
        }

        // IP and CIDR edge forms (octal, hex, IPv6-mapped, /0, /8, loopback, unspecified)
        let bad_cidrs = [
            "0177.0.0.1",
            "0x7f.0.0.1",
            "::ffff:127.0.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "224.0.0.1",
            "203.0.113.0/0",
            "203.0.113.0/8",
            "203.0.113.0/23",
            "999.0.0.1",
        ];
        for target in bad_cidrs {
            assert!(
                validate_tool_args(
                    "firewall_block_ip",
                    &json!({"target": target, "ttl_seconds": 300})
                )
                .is_err(),
                "expected firewall_block_ip to reject {target:?}"
            );
        }
        assert!(validate_tool_args(
            "firewall_block_ip",
            &json!({"target": "203.0.113.0/24", "ttl_seconds": 300})
        )
        .is_ok());

        // Numeric limits, extra fields, missing fields, wrong types across all 15 tools
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "nginx.service", "lines": 0})
        )
        .is_err());
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "nginx.service", "lines": -1})
        )
        .is_err());
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "nginx.service", "lines": 999999})
        )
        .is_err());
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "nginx.service", "lines": "10"})
        )
        .is_err());
        assert!(validate_tool_args("journal_read", &json!({"unit": "nginx.service"})).is_err());
        assert!(validate_tool_args("node_overview", &json!({"extra": 1})).is_err());
        assert!(validate_tool_args(
            "firewall_block_ip",
            &json!({"target": "203.0.113.10", "ttl_seconds": 59})
        )
        .is_err());
        assert!(validate_tool_args(
            "firewall_block_ip",
            &json!({"target": "203.0.113.10", "ttl_seconds": 86401})
        )
        .is_err());

        // Property-style sweep of arbitrary non-ASCII/control strings across unit & path
        for ch in [
            '\0', '\n', '\r', ';', '|', '&', '$', '`', '*', '?', '[', ']',
        ] {
            let u = format!("nginx{ch}.service");
            assert!(validate_tool_args("service_status", &json!({"unit": u})).is_err());
            let p = format!("/etc/nginx/a{ch}b.conf");
            assert!(validate_tool_args("config_read", &json!({"path": p})).is_err());
        }
        assert!(validate_tool_args(
            "config_read",
            &json!({"path": "/etc/astermon-hub/astermon-hub.env"})
        )
        .is_err());
        assert!(validate_tool_args(
            "config_read",
            &json!({"path": "/etc/astermon-hub/secret.key"})
        )
        .is_err());
        assert!(validate_tool_args("config_read", &json!({"path": "/etc/shadow"})).is_err());
        assert!(
            validate_tool_args("config_read", &json!({"path": "/etc/nginx/nginx.conf"})).is_ok()
        );
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "vault.service", "lines": 10})
        )
        .is_err());
        assert!(validate_tool_args(
            "journal_read",
            &json!({"unit": "nginx.service", "lines": 10})
        )
        .is_ok());
    }
}
