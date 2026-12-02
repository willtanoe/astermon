//! Typed-tool verification and `execve` argv-only execution on the node.

use std::{
    net::IpAddr,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use astermon_proto::{
    envelope::{
        tool_spec, validate_config_path, validate_tool_args, verify_envelope_rust, ActionEnvelope,
        ToolClass, ToolSpec, TOOL_VERSION,
    },
    protocol::ActionResultPayload,
    redact::{redact_str, redact_value},
};
use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};
use tokio::{process::Command, time::timeout};

use crate::{nonce_cache::NonceCache, policy::Policy};

const TOOL_TIMEOUT_SECS: u64 = 25;

pub fn collect_runtime_protected_ips(hub_url: Option<&str>) -> Vec<IpAddr> {
    let mut ips = Vec::new();
    if let Some(url) = hub_url {
        if let Some(host) = extract_url_host(url) {
            if let Ok(ip) = host.parse::<IpAddr>() {
                ips.push(ip);
            } else if let Ok(addrs) =
                std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), 443))
            {
                for addr in addrs {
                    ips.push(addr.ip());
                }
            }
        }
    }
    for env_name in ["SSH_CONNECTION", "SSH_CLIENT"] {
        if let Ok(val) = std::env::var(env_name) {
            if let Some(first) = val.split_whitespace().next() {
                if let Ok(ip) = first.parse::<IpAddr>() {
                    ips.push(ip);
                }
            }
        }
    }
    ips.sort_by_key(|ip| ip.to_string());
    ips.dedup();
    ips
}

fn extract_url_host(url: &str) -> Option<String> {
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .split('/')
        .next()?;
    if let Some(bracketed) = rest.strip_prefix('[') {
        return bracketed.split(']').next().map(|s| s.to_string());
    }
    Some(rest.split(':').next().unwrap_or(rest).trim().to_string())
}

pub fn verify_envelope_for_node(
    env: &ActionEnvelope,
    hub_vk: &VerifyingKey,
    expected_node_id: &str,
    policy: &Policy,
    nonces: &mut NonceCache,
    now_ms: i64,
) -> Result<ToolSpec, String> {
    if env.node_id != expected_node_id {
        return Err("envelope node_id mismatch".to_string());
    }
    if env.tool_version != TOOL_VERSION {
        return Err(format!("unsupported tool_version {}", env.tool_version));
    }
    if now_ms >= env.expires_at {
        return Err("envelope expired".to_string());
    }
    if !verify_envelope_rust(hub_vk, env) {
        return Err("invalid envelope signature or action_hash".to_string());
    }
    if !nonces.check_and_insert(&env.nonce, env.expires_at, now_ms) {
        return Err("replayed or empty nonce".to_string());
    }

    // Never trust any class from the wire; look up our local tool class table.
    let spec = tool_spec(&env.tool).ok_or_else(|| format!("unknown tool '{}'", env.tool))?;
    if spec.class == ToolClass::Mutate
        && env
            .approval_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Err("mutate tool requires approval_id".to_string());
    }
    if !policy.allows_tool(&env.tool) {
        return Err(format!("tool '{}' denied by local policy.toml", env.tool));
    }
    validate_tool_args(&env.tool, &env.args).map_err(|e| format!("invalid args: {e}"))?;
    Ok(spec)
}

pub async fn verify_and_execute(
    env: &ActionEnvelope,
    hub_vk: &VerifyingKey,
    expected_node_id: &str,
    policy: &Policy,
    nonces: &mut NonceCache,
    now_ms: i64,
    protected_ips: &[IpAddr],
) -> ActionResultPayload {
    let started = Instant::now();
    if let Err(reason) =
        verify_envelope_for_node(env, hub_vk, expected_node_id, policy, nonces, now_ms)
    {
        return finalize_result(
            ActionResultPayload {
                action_id: env.action_id.clone(),
                ok: false,
                exit_code: None,
                stdout: None,
                stderr: None,
                data: None,
                error: Some(reason),
                duration_ms: Some(started.elapsed().as_millis() as u64),
            },
            policy.max_output_bytes(),
        );
    }

    let mut res = execute_verified_tool(env, policy, protected_ips).await;
    res.duration_ms = Some(started.elapsed().as_millis() as u64);
    finalize_result(res, policy.max_output_bytes())
}

async fn execute_verified_tool(
    env: &ActionEnvelope,
    policy: &Policy,
    protected_ips: &[IpAddr],
) -> ActionResultPayload {
    let id = env.action_id.clone();
    match env.tool.as_str() {
        "node_overview" => exec_node_overview(id).await,
        "service_status" => {
            let unit = env.args.get("unit").and_then(Value::as_str).unwrap_or("");
            run_argv(
                id,
                "systemctl",
                &["status", "--no-pager", "--full", unit],
                true,
            )
            .await
        }
        "failed_units" => {
            run_argv(
                id,
                "systemctl",
                &["--failed", "--no-pager", "--plain"],
                false,
            )
            .await
        }
        "journal_read" => {
            let unit = env.args.get("unit").and_then(Value::as_str).unwrap_or("");
            let lines = env
                .args
                .get("lines")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .to_string();
            let mut argv = vec!["-u", unit, "-n", &lines, "--no-pager", "-o", "short-iso"];
            let since = env.args.get("since").and_then(Value::as_str);
            if let Some(s) = since {
                argv.push("--since");
                argv.push(s);
            }
            run_argv(id, "journalctl", &argv, false).await
        }
        "disk_usage" => {
            let mut res = run_argv(id, "df", &["-P", "-h"], false).await;
            if res.ok {
                if let Some(data) = parse_df_usage(res.stdout.as_deref().unwrap_or("")) {
                    res.data = Some(data);
                }
            }
            res
        }
        "top_processes" => {
            let limit = env.args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            let mut res = run_argv(
                id,
                "ps",
                &["-eo", "pid,ppid,comm,%cpu,%mem,rss", "--sort=-%cpu"],
                false,
            )
            .await;
            if let Some(out) = res.stdout.take() {
                let truncated: String = out
                    .lines()
                    .take(limit.saturating_add(1))
                    .collect::<Vec<_>>()
                    .join("\n");
                res.stdout = Some(truncated);
            }
            res
        }
        "listening_ports" => {
            let res = run_argv(id.clone(), "ss", &["-tulnp"], false).await;
            if res.ok {
                res
            } else {
                run_argv(id, "ss", &["-tuln"], false).await
            }
        }
        "fail2ban_status" => {
            let jail = env.args.get("jail").and_then(Value::as_str);
            let mut argv = Vec::new();
            if policy.sudo_firewall {
                argv.push("-n");
                argv.push("fail2ban-client");
            }
            argv.push("status");
            if let Some(j) = jail {
                argv.push(j);
            }
            let bin = if policy.sudo_firewall {
                "sudo"
            } else {
                "fail2ban-client"
            };
            run_argv(id, bin, &argv, false).await
        }
        "firewall_summary" => exec_firewall_summary(id, policy.sudo_firewall).await,
        "config_read" => {
            let raw_path = env.args.get("path").and_then(Value::as_str).unwrap_or("");
            exec_config_read(id, raw_path, policy).await
        }
        "service_restart" => {
            let unit = env.args.get("unit").and_then(Value::as_str).unwrap_or("");
            if !policy.allows_mutate_unit(unit) {
                return err_result(
                    id,
                    format!("unit '{unit}' is not in policy.toml allowed_units"),
                );
            }
            if policy.sudo_systemctl {
                run_argv(id, "sudo", &["-n", "systemctl", "restart", unit], false).await
            } else {
                run_argv(id, "systemctl", &["restart", unit], false).await
            }
        }
        "service_reload" => {
            let unit = env.args.get("unit").and_then(Value::as_str).unwrap_or("");
            if !policy.allows_mutate_unit(unit) {
                return err_result(
                    id,
                    format!("unit '{unit}' is not in policy.toml allowed_units"),
                );
            }
            if policy.sudo_systemctl {
                run_argv(id, "sudo", &["-n", "systemctl", "reload", unit], false).await
            } else {
                run_argv(id, "systemctl", &["reload", unit], false).await
            }
        }
        "fail2ban_ban" => {
            let jail = env.args.get("jail").and_then(Value::as_str).unwrap_or("");
            let ip = env.args.get("ip").and_then(Value::as_str).unwrap_or("");
            if policy.is_protected_target(ip, protected_ips) {
                return err_result(id, format!("refused: '{ip}' is a protected hub/SSH IP"));
            }
            if policy.sudo_firewall {
                run_argv(
                    id,
                    "sudo",
                    &["-n", "fail2ban-client", "set", jail, "banip", ip],
                    false,
                )
                .await
            } else {
                run_argv(id, "fail2ban-client", &["set", jail, "banip", ip], false).await
            }
        }
        "fail2ban_unban" => {
            let jail = env.args.get("jail").and_then(Value::as_str).unwrap_or("");
            let ip = env.args.get("ip").and_then(Value::as_str).unwrap_or("");
            if policy.sudo_firewall {
                run_argv(
                    id,
                    "sudo",
                    &["-n", "fail2ban-client", "set", jail, "unbanip", ip],
                    false,
                )
                .await
            } else {
                run_argv(id, "fail2ban-client", &["set", jail, "unbanip", ip], false).await
            }
        }
        "firewall_block_ip" => {
            let target = env.args.get("target").and_then(Value::as_str).unwrap_or("");
            if policy.is_protected_target(target, protected_ips) {
                return err_result(
                    id,
                    format!("refused: '{target}' matches a protected hub/SSH IP"),
                );
            }
            exec_firewall_block_ip(id, target, policy.sudo_firewall).await
        }
        other => err_result(id, format!("unsupported tool '{other}'")),
    }
}

async fn exec_node_overview(action_id: String) -> ActionResultPayload {
    let uptime = tokio::fs::read_to_string("/proc/uptime")
        .await
        .unwrap_or_default();
    let loadavg = tokio::fs::read_to_string("/proc/loadavg")
        .await
        .unwrap_or_default();
    let meminfo = tokio::fs::read_to_string("/proc/meminfo")
        .await
        .unwrap_or_default();
    let meminfo_full = meminfo.clone();
    let mem_summary: Vec<&str> = meminfo.lines().take(5).collect();
    let uname = run_argv(action_id.clone(), "uname", &["-a"], false).await;
    let body = format!(
        "uname: {}\nuptime: {}\nloadavg: {}\n{}",
        uname.stdout.as_deref().unwrap_or("").trim(),
        uptime.trim(),
        loadavg.trim(),
        mem_summary.join("\n")
    );
    let mut data = json!({
        "uptime": uptime.trim(),
        "loadavg": loadavg.trim(),
    });
    if let Some(obj) = data.as_object_mut() {
        if let Some(load1) = parse_load1(&loadavg) {
            obj.insert("load1".into(), json!(load1));
        }
        if let Ok(n) = std::thread::available_parallelism() {
            obj.insert("cores".into(), json!(n.get()));
        }
        let (total, avail) = parse_meminfo_kb(&meminfo_full);
        if let Some(t) = total {
            obj.insert("memTotalKb".into(), json!(t));
        }
        if let Some(a) = avail {
            obj.insert("memAvailableKb".into(), json!(a));
        }
    }
    ActionResultPayload {
        action_id,
        ok: true,
        exit_code: Some(0),
        stdout: Some(body),
        stderr: None,
        data: Some(data),
        error: None,
        duration_ms: None,
    }
}

/// First field of `/proc/loadavg`.
pub fn parse_load1(loadavg: &str) -> Option<f64> {
    loadavg.split_whitespace().next()?.parse().ok()
}

/// `(MemTotal, MemAvailable)` in kB from `/proc/meminfo` text; absent fields stay `None`.
pub fn parse_meminfo_kb(meminfo: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut avail = None;
    for line in meminfo.lines() {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("MemTotal:") => total = parts.next().and_then(|v| v.parse().ok()),
            Some("MemAvailable:") => avail = parts.next().and_then(|v| v.parse().ok()),
            _ => {}
        }
    }
    (total, avail)
}

/// Count from the trailing `N loaded units listed.` line of `systemctl --failed`.
pub fn parse_failed_units_count(out: &str) -> Option<u64> {
    out.lines().rev().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_suffix("loaded units listed.")?;
        rest.trim().parse().ok()
    })
}

/// Parse `df -P -h` into `{filesystems:[{mount,usedPercent}], maxUsedPercent}`, skipping
/// pseudo filesystems. Returns `None` when no real filesystem row could be parsed.
pub fn parse_df_usage(out: &str) -> Option<Value> {
    let mut fs = Vec::new();
    let mut max = 0u64;
    for line in out.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let name = cols[0];
        if matches!(name, "tmpfs" | "devtmpfs" | "overlay" | "shm") || name.starts_with("/dev/loop")
        {
            continue;
        }
        let Some(pct) = cols[4]
            .strip_suffix('%')
            .and_then(|v| v.parse::<u64>().ok())
        else {
            continue;
        };
        max = max.max(pct);
        fs.push(json!({ "mount": cols[5], "usedPercent": pct }));
    }
    if fs.is_empty() {
        None
    } else {
        Some(json!({ "filesystems": fs, "maxUsedPercent": max }))
    }
}

async fn exec_config_read(
    action_id: String,
    raw_path: &str,
    policy: &Policy,
) -> ActionResultPayload {
    let Ok(canon) = tokio::fs::canonicalize(Path::new(raw_path)).await else {
        return err_result(action_id, format!("config path not found: {raw_path}"));
    };
    let Some(canon_str) = canon.to_str() else {
        return err_result(action_id, "non-UTF8 canonical config path".to_string());
    };
    if let Err(e) = validate_config_path(canon_str) {
        return err_result(
            action_id,
            format!("config_read denied after symlink resolution: {e}"),
        );
    }
    if !policy.allows_config_path(&canon) {
        return err_result(
            action_id,
            format!(
                "config_read denied: resolved path '{}' is outside policy.toml allowed_config_paths",
                canon.display()
            ),
        );
    }
    match tokio::fs::read(&canon).await {
        Ok(bytes) => {
            let cap = policy.max_output_bytes();
            let slice = if bytes.len() > cap {
                &bytes[..cap]
            } else {
                &bytes[..]
            };
            let text = String::from_utf8_lossy(slice).into_owned();
            ActionResultPayload {
                action_id,
                ok: true,
                exit_code: Some(0),
                stdout: Some(text),
                stderr: None,
                data: Some(json!({ "canonical_path": canon_str })),
                error: None,
                duration_ms: None,
            }
        }
        Err(e) => err_result(action_id, format!("failed to read config: {e}")),
    }
}

async fn exec_firewall_summary(action_id: String, use_sudo: bool) -> ActionResultPayload {
    let candidates: &[(&str, &[&str])] = &[
        ("firewall-cmd", &["--list-all"]),
        ("ufw", &["status", "verbose"]),
        ("nft", &["list", "ruleset"]),
    ];
    for (bin, args) in candidates {
        let res = if use_sudo {
            let mut argv = vec!["-n", *bin];
            argv.extend_from_slice(args);
            run_argv(action_id.clone(), "sudo", &argv, false).await
        } else {
            run_argv(action_id.clone(), bin, args, false).await
        };
        if res.ok {
            return res;
        }
    }
    err_result(
        action_id,
        "no active firewall backend succeeded (tried firewall-cmd, ufw, nft)".to_string(),
    )
}

async fn exec_firewall_block_ip(
    action_id: String,
    target: &str,
    use_sudo: bool,
) -> ActionResultPayload {
    let rich_rule = format!("rule family=\"ipv4\" source address=\"{target}\" reject");
    let res = if use_sudo {
        run_argv(
            action_id.clone(),
            "sudo",
            &["-n", "firewall-cmd", "--add-rich-rule", &rich_rule],
            false,
        )
        .await
    } else {
        run_argv(
            action_id.clone(),
            "firewall-cmd",
            &["--add-rich-rule", &rich_rule],
            false,
        )
        .await
    };
    if res.ok {
        return res;
    }
    if use_sudo {
        run_argv(
            action_id,
            "sudo",
            &["-n", "ufw", "deny", "from", target],
            false,
        )
        .await
    } else {
        run_argv(action_id, "ufw", &["deny", "from", target], false).await
    }
}

async fn run_argv(
    action_id: String,
    bin: &str,
    argv: &[&str],
    allow_exit_3: bool,
) -> ActionResultPayload {
    let mut cmd = Command::new(bin);
    cmd.args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C");

    match timeout(Duration::from_secs(TOOL_TIMEOUT_SECS), cmd.output()).await {
        Ok(Ok(out)) => {
            let code = out.status.code();
            let ok = out.status.success() || (allow_exit_3 && code == Some(3));
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            ActionResultPayload {
                action_id,
                ok,
                exit_code: code,
                stdout: if stdout.is_empty() {
                    None
                } else {
                    Some(stdout)
                },
                stderr: if stderr.is_empty() {
                    None
                } else {
                    Some(stderr)
                },
                data: None,
                error: if ok {
                    None
                } else {
                    Some(format!("{bin} exited with status {code:?}"))
                },
                duration_ms: None,
            }
        }
        Ok(Err(e)) => err_result(action_id, format!("failed to exec {bin}: {e}")),
        Err(_) => err_result(
            action_id,
            format!("{bin} timed out after {TOOL_TIMEOUT_SECS}s"),
        ),
    }
}

fn err_result(action_id: String, msg: String) -> ActionResultPayload {
    ActionResultPayload {
        action_id,
        ok: false,
        exit_code: None,
        stdout: None,
        stderr: None,
        data: None,
        error: Some(msg),
        duration_ms: None,
    }
}

fn finalize_result(mut res: ActionResultPayload, max_bytes: usize) -> ActionResultPayload {
    if let Some(s) = res.stdout.as_mut() {
        truncate_utf8(s, max_bytes);
        let redacted = redact_str(s);
        *s = format!("[UNTRUSTED_NODE_OUTPUT]\n{redacted}");
    }
    if let Some(s) = res.stderr.as_mut() {
        truncate_utf8(s, max_bytes);
        *s = redact_str(s);
    }
    if let Some(s) = res.error.as_mut() {
        truncate_utf8(s, max_bytes);
        *s = redact_str(s);
    }
    if let Some(d) = res.data.as_mut() {
        redact_value(d);
    }
    res
}

fn truncate_utf8(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s.truncate(idx);
    s.push_str("\n...[TRUNCATED]");
}

#[cfg(test)]
mod parser_tests {
    use super::*;

    #[test]
    fn df_parser_skips_pseudo_fs_and_reports_max() {
        let out = "Filesystem Size Used Avail Use% Mounted on\n\
                   devtmpfs 1.9G 0 1.9G 0% /dev\n\
                   tmpfs 1.9G 0 1.9G 0% /dev/shm\n\
                   /dev/vda1 40G 36G 4G 91% /\n\
                   /dev/vdb1 100G 10G 90G 10% /data\n";
        let v = parse_df_usage(out).unwrap();
        assert_eq!(v["maxUsedPercent"], 91);
        assert_eq!(v["filesystems"].as_array().unwrap().len(), 2);
        assert!(parse_df_usage("Filesystem Size Used Avail Use% Mounted on\n").is_none());
    }

    #[test]
    fn failed_units_and_meminfo_parsers() {
        assert_eq!(
            parse_failed_units_count("UNIT LOAD\n\n0 loaded units listed.\n"),
            Some(0)
        );
        assert_eq!(
            parse_failed_units_count("x.service loaded failed\n\n3 loaded units listed.\n"),
            Some(3)
        );
        assert_eq!(parse_failed_units_count("garbage"), None);
        let (t, a) = parse_meminfo_kb("MemTotal: 100 kB\nMemFree: 1 kB\nMemAvailable: 40 kB\n");
        assert_eq!((t, a), (Some(100), Some(40)));
        let (t, a) = parse_meminfo_kb("MemTotal: 100 kB\n");
        assert_eq!((t, a), (Some(100), None));
        assert_eq!(parse_load1("0.52 0.58 0.59 1/200 123"), Some(0.52));
    }
}
