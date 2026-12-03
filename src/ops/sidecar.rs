//! OpenCode `2.4.3` sidecar supervisor and isolated config generator.
//!
//! Never executes shell strings — always uses `tokio::process::Command` with explicit argv.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tokio::process::{Child, Command};

use crate::error::{AppError, AppResult};

pub const PINNED_OPENCODE_VERSION: &str = "2.4.3";
pub const DEFAULT_MODEL: &str = "opencode/glm-5.3-flash-free";

/// Built-in OpenCode tools explicitly disabled so only `astermon-tools` MCP is visible.
pub const DISABLED_BUILTIN_TOOLS: &[&str] = &[
    "bash",
    "shell",
    "edit",
    "write",
    "read",
    "glob",
    "grep",
    "list",
    "webfetch",
    "websearch",
    "task",
    "todowrite",
    "todoread",
    "skill",
    "question",
    "patch",
    "execute",
    "generate_image",
    "experimental_image_generate",
    "image_generate",
    "browser",
    "fetch",
    "automation",
    "automations",
];

pub fn build_opencode_config(
    llm_proxy_url: &str,
    mcp_url: &str,
    run_token: &str,
    model_id: &str,
) -> Value {
    let mut disabled_map = serde_json::Map::new();
    for tool in DISABLED_BUILTIN_TOOLS {
        disabled_map.insert((*tool).to_string(), Value::Bool(false));
    }

    let mcp_cfg = json!({
        "astermon-tools": {
            "type": "remote",
            "url": mcp_url,
            "headers": {
                "Authorization": format!("Bearer {run_token}")
            },
            "enabled": true
        }
    });

    let perm_cfg = json!({
        "*": "deny",
        "shell": "deny",
        "bash": "deny",
        "execute": "deny",
        "integration.use": "deny",
        "skill.use": "deny",
        "plugin.use": "deny",
        "mcp.use": {
            "*": "deny",
            "astermon-tools": "allow"
        },
        "astermon-tools*": "allow"
    });

    if model_id.starts_with("opencode/") {
        json!({
            "$schema": "https://opencode.ai/config.json",
            "autoupdate": false,
            "share": "disabled",
            "automations": false,
            "model": model_id,
            "tools": disabled_map,
            "permission": perm_cfg,
            "mcp": mcp_cfg,
        })
    } else {
        json!({
            "$schema": "https://opencode.ai/config.json",
            "autoupdate": false,
            "share": "disabled",
            "automations": false,
            "model": format!("astermon-local/{model_id}"),
            "tools": disabled_map,
            "permission": perm_cfg,
            "provider": {
                "astermon-local": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "Astermon Local Proxy",
                    "options": {
                        "baseURL": llm_proxy_url,
                        "apiKey": run_token,
                    },
                    "models": {
                        model_id: {
                            "name": model_id
                        }
                    }
                }
            },
            "mcp": mcp_cfg,
        })
    }
}

pub fn sidecar_env(config_path: &Path) -> [(&'static str, String); 4] {
    [
        ("OPENCODE_CONFIG", config_path.display().to_string()),
        ("OPENCODE_DISABLE_AUTOUPDATE", "true".to_string()),
        ("OPENCODE_DISABLE_LSP_DOWNLOAD", "true".to_string()),
        ("OPENCODE_DISABLE_DEFAULT_PLUGINS", "true".to_string()),
    ]
}

pub fn check_version_output(raw: &str) -> AppResult<()> {
    let trimmed = raw.trim();
    if trimmed
        .split_whitespace()
        .any(|tok| tok.trim_start_matches('v') == PINNED_OPENCODE_VERSION)
    {
        Ok(())
    } else {
        Err(AppError::internal(format!(
            "opencode version mismatch: expected {PINNED_OPENCODE_VERSION}, got '{trimmed}'"
        )))
    }
}

pub fn resolve_opencode_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("ASTERMON_OPENCODE_BIN") {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    let spike_bin = PathBuf::from("spikes/s1/node_modules/.bin/opencode");
    if spike_bin.exists() {
        return Some(std::fs::canonicalize(&spike_bin).unwrap_or(spike_bin));
    }
    let usr_bin = PathBuf::from("/usr/local/bin/opencode");
    if usr_bin.exists() {
        return Some(usr_bin);
    }
    None
}

pub async fn verify_opencode_version(bin: &Path) -> AppResult<()> {
    let xdg = std::env::temp_dir().join("astermon-opencode-ver");
    let _ = std::fs::create_dir_all(&xdg);
    let out = Command::new(bin)
        .arg("--version")
        .env("HOME", &xdg)
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .env("XDG_STATE_HOME", xdg.join("state"))
        .output()
        .await
        .map_err(|e| AppError::internal(format!("failed to run opencode --version: {e}")))?;
    if !out.status.success() {
        return Err(AppError::internal("opencode --version returned non-zero"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    check_version_output(&stdout)
}

pub fn spawn_opencode_run(
    bin: &Path,
    config_path: &Path,
    workdir: &Path,
    prompt: &str,
) -> AppResult<Child> {
    let mut cmd = Command::new(bin);
    cmd.arg("run")
        .arg("--standalone")
        .arg("--archived")
        .arg("--format")
        .arg("json")
        .arg(prompt)
        .current_dir(workdir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    for (k, v) in sidecar_env(config_path) {
        cmd.env(k, v);
    }
    let xdg = workdir.join(".xdg");
    let _ = std::fs::create_dir_all(&xdg);
    cmd.env("HOME", &xdg)
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .env("XDG_STATE_HOME", xdg.join("state"));

    cmd.spawn()
        .map_err(|e| AppError::internal(format!("failed to spawn opencode sidecar: {e}")))
}

/// Kill the sidecar child and its entire process group so no orphan subprocesses remain.
pub async fn kill_child_process_group(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_config_pins_guardrails_and_hides_builtins() {
        let cfg = build_opencode_config(
            "http://127.0.0.1:4100/v1",
            "http://127.0.0.1:4101/mcp",
            "rtok_test",
            "deepseek-chat",
        );
        assert_eq!(cfg["autoupdate"], false);
        assert_eq!(cfg["share"], "disabled");

        let tools = cfg["tools"].as_object().unwrap();
        for builtin in DISABLED_BUILTIN_TOOLS {
            assert_eq!(tools.get(*builtin), Some(&Value::Bool(false)));
        }
        assert!(!tools.contains_key("shell_command"));
        assert_eq!(
            cfg["provider"]["astermon-local"]["options"]["baseURL"],
            "http://127.0.0.1:4100/v1"
        );
        assert_eq!(
            cfg["mcp"]["astermon-tools"]["url"],
            "http://127.0.0.1:4101/mcp"
        );
    }

    #[test]
    fn opencode_bundled_model_config_keeps_denylist_and_omits_local_proxy() {
        let cfg = build_opencode_config(
            "http://127.0.0.1:4100/v1",
            "http://127.0.0.1:4101/mcp",
            "rtok_test",
            DEFAULT_MODEL,
        );
        assert_eq!(cfg["model"], "opencode/glm-5.3-flash-free");
        assert!(cfg.get("provider").is_none());
        let tools = cfg["tools"].as_object().unwrap();
        for builtin in DISABLED_BUILTIN_TOOLS {
            assert_eq!(tools.get(*builtin), Some(&Value::Bool(false)));
        }
        assert_eq!(
            cfg["mcp"]["astermon-tools"]["url"],
            "http://127.0.0.1:4101/mcp"
        );
    }

    #[test]
    fn version_pin_accepts_2_4_3_and_rejects_others() {
        assert!(check_version_output("2.4.3\n").is_ok());
        assert!(check_version_output("opencode v2.4.3").is_ok());
        assert!(check_version_output("1.19.6").is_err());
        assert!(check_version_output("2.5.0").is_err());
    }

    #[tokio::test]
    async fn ci_opencode_binary_matches_pinned_version_when_present() {
        let required = std::env::var("ASTERMON_REQUIRE_OPENCODE").as_deref() == Ok("1");
        match resolve_opencode_bin() {
            Some(bin) => verify_opencode_version(&bin).await.unwrap(),
            None if required => {
                panic!("ASTERMON_REQUIRE_OPENCODE=1 but opencode 2.4.3 binary was not found")
            }
            None => {}
        }
    }

    #[test]
    fn exact_tool_set_is_locked_to_v1_allowlist() {
        let defs = crate::ops::mcp::mcp_tool_definitions();
        let names: std::collections::BTreeSet<&str> =
            defs.iter().map(|d| d["name"].as_str().unwrap()).collect();
        let expected: std::collections::BTreeSet<&str> = [
            "config_read",
            "disk_usage",
            "fail2ban_ban",
            "fail2ban_status",
            "fail2ban_unban",
            "failed_units",
            "firewall_block_ip",
            "firewall_summary",
            "journal_read",
            "listening_ports",
            "node_overview",
            "pm2_status",
            "service_reload",
            "service_restart",
            "service_status",
            "services_list",
            "top_processes",
        ]
        .into_iter()
        .collect();
        assert_eq!(names, expected);
    }
}
