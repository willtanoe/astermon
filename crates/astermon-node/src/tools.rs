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
        "services_list" => {
            let state = env
                .args
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let mut argv = vec![
                "list-units",
                "--type=service",
                "--no-pager",
                "--plain",
                "--no-legend",
            ];
            if state == "all" {
                argv.push("--all");
            } else {
                argv.push("--state");
                argv.push(state);
            }
            let mut res = run_argv(id, "systemctl", &argv, false).await;
            if res.ok {
                res.data = Some(parse_services_list_with_policy(
                    res.stdout.as_deref().unwrap_or(""),
                    state == "all",
                    policy,
                ));
            }
            res
        }
        "pm2_status" => exec_pm2_status(id).await,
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
                &["-eo", "pid,ppid,user,comm,%cpu,%mem,rss", "--sort=-%cpu"],
                false,
            )
            .await;
            if let Some(out) = res.stdout.take() {
                res.data = Some(parse_top_processes(&out, limit));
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
            let mut res = run_argv(id.clone(), "ss", &["-tulnp"], false).await;
            if !res.ok {
                res = run_argv(id, "ss", &["-tuln"], false).await;
            }
            if res.ok {
                res.data = Some(parse_listening_ports(res.stdout.as_deref().unwrap_or("")));
            }
            res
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
            let res = run_argv(id.clone(), bin, &argv, false).await;
            if !res.ok {
                let err_txt = format!(
                    "{} {}",
                    res.error.as_deref().unwrap_or(""),
                    res.stderr.as_deref().unwrap_or("")
                )
                .to_ascii_lowercase();
                if err_txt.contains("no such file")
                    || err_txt.contains("not found")
                    || err_txt.contains("failed to spawn")
                {
                    return ActionResultPayload {
                        action_id: id,
                        ok: true,
                        exit_code: Some(0),
                        stdout: None,
                        stderr: None,
                        data: Some(json!({
                            "available": false,
                            "status": "not_installed",
                            "reason": "fail2ban-client is not installed on this host",
                        })),
                        error: None,
                        duration_ms: res.duration_ms,
                    };
                }
                if err_txt.contains("permission denied")
                    || err_txt.contains("a password is required")
                    || err_txt.contains("not permitted")
                    || err_txt.contains("could not connect to server")
                {
                    return ActionResultPayload {
                        action_id: id,
                        ok: true,
                        exit_code: Some(0),
                        stdout: None,
                        stderr: None,
                        data: Some(json!({
                            "available": false,
                            "status": "not_permitted",
                            "reason": "insufficient permissions or fail2ban socket not accessible",
                        })),
                        error: None,
                        duration_ms: res.duration_ms,
                    };
                }
            }
            res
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
        "node.self_update" => err_result(
            id,
            "node.self_update must be executed via authenticated WS session".to_string(),
        ),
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
    let hostname = tokio::fs::read_to_string("/proc/sys/kernel/hostname")
        .await
        .unwrap_or_default()
        .trim()
        .to_string();
    let os_release = tokio::fs::read_to_string("/etc/os-release")
        .await
        .unwrap_or_default();
    let meminfo_full = meminfo.clone();
    let mem_summary: Vec<&str> = meminfo.lines().take(5).collect();
    let uname = run_argv(action_id.clone(), "uname", &["-a"], false).await;
    let kernel = run_argv(action_id.clone(), "uname", &["-r"], false).await;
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
        if !hostname.is_empty() {
            obj.insert("hostname".into(), json!(hostname));
        }
        if let Some(os) = parse_os_release_pretty(&os_release) {
            obj.insert("os".into(), json!(os));
        }
        if let Some(k) = kernel
            .stdout
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            obj.insert("kernel".into(), json!(k));
        }
        if let Some(up_secs) = uptime
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok())
        {
            obj.insert("uptimeSecs".into(), json!(up_secs as u64));
        }
        let loads: Vec<f64> = loadavg
            .split_whitespace()
            .take(3)
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        if let Some(&l1) = loads.first() {
            obj.insert("load1".into(), json!(l1));
        }
        if let Some(&l5) = loads.get(1) {
            obj.insert("load5".into(), json!(l5));
        }
        if let Some(&l15) = loads.get(2) {
            obj.insert("load15".into(), json!(l15));
        }
        if let Ok(n) = std::thread::available_parallelism() {
            obj.insert("cores".into(), json!(n.get()));
        }
        let (total, avail) = parse_meminfo_kb(&meminfo_full);
        if let Some(t) = total {
            obj.insert("memTotalKb".into(), json!(t));
            if let Some(a) = avail {
                let pct = if t > 0 {
                    ((t.saturating_sub(a) as f64) / (t as f64)) * 100.0
                } else {
                    0.0
                };
                obj.insert("memUsedPercent".into(), json!((pct * 10.0).round() / 10.0));
            }
        }
        if let Some(a) = avail {
            obj.insert("memAvailableKb".into(), json!(a));
        }
        obj.insert("arch".into(), json!(std::env::consts::ARCH));
        let (swap_total, swap_free) = parse_swap_meminfo_kb(&meminfo_full);
        if let Some(st) = swap_total {
            obj.insert("swapTotalKb".into(), json!(st));
            if let Some(sf) = swap_free {
                obj.insert("swapUsedKb".into(), json!(st.saturating_sub(sf)));
            }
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

/// Collect lightweight read-only host metrics for heartbeat frames without executing tools.
pub fn collect_heartbeat_metrics() -> astermon_proto::protocol::HeartbeatMetrics {
    let uptime_raw = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
    let loadavg = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let meminfo_full = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let os_rel = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let kernel_short = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .ok()
        .map(|s| s.trim().chars().take(128).collect::<String>())
        .filter(|s| !s.is_empty());

    let os_short = os_rel
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| {
            v.trim_matches('"')
                .trim_matches('\'')
                .chars()
                .take(128)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());

    let uptime_secs = uptime_raw
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| v as u64);

    let loads: Vec<f64> = loadavg
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    let cores = std::thread::available_parallelism()
        .ok()
        .map(|n| n.get() as u64);
    let (mem_total_kb, mem_avail_kb) = parse_meminfo_kb(&meminfo_full);
    let mem_used_percent = match (mem_total_kb, mem_avail_kb) {
        (Some(t), Some(a)) if t > 0 => {
            let pct = ((t.saturating_sub(a) as f64) / (t as f64)) * 100.0;
            Some((pct * 10.0).round() / 10.0)
        }
        (Some(_), Some(_)) => Some(0.0),
        _ => None,
    };
    let (swap_total_kb, swap_free_kb) = parse_swap_meminfo_kb(&meminfo_full);
    let swap_used_kb = match (swap_total_kb, swap_free_kb) {
        (Some(st), Some(sf)) => Some(st.saturating_sub(sf)),
        _ => None,
    };

    astermon_proto::protocol::HeartbeatMetrics {
        os_short,
        kernel_short,
        arch: Some(std::env::consts::ARCH.to_string()),
        cores,
        uptime_secs,
        load1: loads.first().copied(),
        load5: loads.get(1).copied(),
        load15: loads.get(2).copied(),
        mem_total_kb,
        mem_used_percent,
        swap_total_kb,
        swap_used_kb,
        self_update_helper_ready: Some(crate::self_update::is_self_update_helper_ready()),
    }
}

/// First field of `/proc/loadavg`.
pub fn parse_load1(loadavg: &str) -> Option<f64> {
    loadavg.split_whitespace().next()?.parse().ok()
}

pub fn parse_os_release_pretty(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        let rest = line.strip_prefix("PRETTY_NAME=")?;
        Some(rest.trim().trim_matches('"').to_string())
    })
}

fn parse_swap_meminfo_kb(content: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut free = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("SwapTotal:") {
            total = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("SwapFree:") {
            free = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        }
    }
    (total, free)
}

pub fn classify_service_category(name: &str, fragment_path: Option<&str>) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if [
        "postgres",
        "mysql",
        "mariadb",
        "redis",
        "valkey",
        "mongo",
        "memcached",
        "clickhouse",
        "sqlite",
        "influx",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "Database & Cache";
    }
    if [
        "docker",
        "containerd",
        "podman",
        "libvirt",
        "qemu",
        "virt",
        "lxc",
        "crio",
        "kubelet",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "Container & VM";
    }
    if [
        "prometheus",
        "grafana",
        "alertmanager",
        "node_exporter",
        "journald",
        "rsyslog",
        "syslog",
        "fluent",
        "vector",
        "loki",
        "promtail",
        "telegraf",
        "zabbix",
        "netdata",
        "auditd",
        "sysstat",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "Monitoring & Log";
    }
    if [
        "firewall",
        "fail2ban",
        "nftables",
        "iptables",
        "ufw",
        "sshd",
        "ssh.",
        "wireguard",
        "openvpn",
        "tailscale",
        "networkmanager",
        "systemd-resolved",
        "systemd-networkd",
        "unbound",
        "named",
        "dnsmasq",
        "chrony",
        "ntpd",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "Network & Security";
    }
    if [
        "astermon", "opencode", "nginx", "caddy", "haproxy", "traefik", "httpd", "apache", "pm2",
        "gunicorn", "uvicorn", "puma", "tomcat", "node", "php", "ruby", "java", "dotnet",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return "App & Web";
    }
    if let Some(fp) = fragment_path {
        if fp.starts_with("/etc/systemd/system/") {
            return "App & Web";
        }
    }
    "System & Core"
}

/// Parse `systemctl list-units --type=service --plain --no-legend` output.
pub fn parse_services_list(out: &str) -> Value {
    parse_services_list_with_policy(out, false, &Policy::deny_all())
}

/// Parse `systemctl list-units` and when `filter_status_panel` is true, keep only
/// running services, failed services, and configured `policy.status_services`.
pub fn parse_services_list_with_policy(
    out: &str,
    filter_status_panel: bool,
    policy: &Policy,
) -> Value {
    let mut services = Vec::new();
    let mut active_count = 0usize;
    let mut failed_count = 0usize;
    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("LOAD ") {
            continue;
        }
        let mut parts = trimmed.splitn(5, char::is_whitespace);
        let name = parts.next().unwrap_or("").trim();
        if name.is_empty() || !name.ends_with(".service") {
            continue;
        }
        let rest = trimmed[name.len()..].trim_start();
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let load = cols[0];
        let active = cols[1];
        let sub = cols[2];
        let desc = if cols.len() > 3 {
            cols[3..].join(" ")
        } else {
            String::new()
        };
        if filter_status_panel
            && sub != "running"
            && active != "failed"
            && !policy.is_status_service(name)
        {
            continue;
        }
        if active == "active" {
            active_count += 1;
        } else if active == "failed" {
            failed_count += 1;
        }
        let local_unit_path = format!("/etc/systemd/system/{name}");
        let fragment_path = if std::path::Path::new(&local_unit_path).exists() {
            Some(local_unit_path)
        } else {
            None
        };
        let category = classify_service_category(name, fragment_path.as_deref());
        services.push(json!({
            "name": name,
            "load": load,
            "active": active,
            "sub": sub,
            "category": category,
            "fragmentPath": fragment_path,
            "description": desc,
        }));
    }
    json!({
        "total": services.len(),
        "active": active_count,
        "failed": failed_count,
        "services": services,
    })
}

/// Parse `ps -eo pid,ppid,user,comm,%cpu,%mem,rss --sort=-%cpu` output.
pub fn parse_top_processes(out: &str, limit: usize) -> Value {
    let mut procs = Vec::new();
    for line in out.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 7 {
            continue;
        }
        let Ok(pid) = cols[0].parse::<u64>() else {
            continue;
        };
        procs.push(json!({
            "pid": pid,
            "ppid": cols[1].parse::<u64>().unwrap_or(0),
            "user": cols[2],
            "comm": cols[3],
            "cpuPercent": cols[4].parse::<f64>().unwrap_or(0.0),
            "memPercent": cols[5].parse::<f64>().unwrap_or(0.0),
            "rssKb": cols[6].parse::<u64>().unwrap_or(0),
        }));
        if procs.len() >= limit {
            break;
        }
    }
    json!({ "processes": procs })
}

/// Parse `ss -tulnp` / `ss -tuln` output.
pub fn parse_listening_ports(out: &str) -> Value {
    let mut ports = Vec::new();
    for line in out.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let proto = cols[0];
        let state = cols[1];
        let local = cols[4];
        let proc_info = if cols.len() >= 7 {
            cols[6..].join(" ")
        } else {
            String::new()
        };
        ports.push(json!({
            "proto": proto,
            "state": state,
            "localAddr": local,
            "process": proc_info,
        }));
    }
    json!({ "ports": ports })
}

/// Parse `pm2 jlist` JSON output.
pub fn parse_pm2_jlist(raw: &str) -> Value {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return json!({ "available": false, "reason": "invalid pm2 jlist output", "processes": [] });
    };
    let procs: Vec<Value> = items
        .into_iter()
        .map(|item| {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let pid = item.get("pid").and_then(Value::as_u64).unwrap_or(0);
            let status = item
                .pointer("/pm2_env/status")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let restarts = item
                .pointer("/pm2_env/restart_time")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cpu = item
                .pointer("/monit/cpu")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let memory = item
                .pointer("/monit/memory")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            json!({
                "name": name,
                "pid": pid,
                "status": status,
                "restarts": restarts,
                "cpu": cpu,
                "memoryBytes": memory,
            })
        })
        .collect();
    json!({
        "available": true,
        "processes": procs,
    })
}

async fn exec_pm2_status(action_id: String) -> ActionResultPayload {
    let res = run_argv(action_id.clone(), "pm2", &["jlist"], false).await;
    if !res.ok {
        // Graceful absence when pm2 is not installed or unavailable for the service user.
        return ActionResultPayload {
            action_id,
            ok: true,
            exit_code: Some(0),
            stdout: Some("pm2 not installed".into()),
            stderr: None,
            data: Some(json!({
                "available": false,
                "reason": "pm2 not installed",
                "processes": [],
            })),
            error: None,
            duration_ms: res.duration_ms,
        };
    }
    let data = parse_pm2_jlist(res.stdout.as_deref().unwrap_or("[]"));
    ActionResultPayload {
        action_id,
        ok: true,
        exit_code: Some(0),
        stdout: Some(format!(
            "{} pm2 process(es)",
            data["processes"].as_array().map(|a| a.len()).unwrap_or(0)
        )),
        stderr: None,
        data: Some(data),
        error: None,
        duration_ms: res.duration_ms,
    }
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
    let mut saw_perm_denied = false;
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
        let err_txt = format!(
            "{} {}",
            res.error.as_deref().unwrap_or(""),
            res.stderr.as_deref().unwrap_or("")
        )
        .to_ascii_lowercase();
        if err_txt.contains("permission denied")
            || err_txt.contains("a password is required")
            || err_txt.contains("not permitted")
            || err_txt.contains("authorization failed")
        {
            saw_perm_denied = true;
        }
    }
    let (status, reason) = if saw_perm_denied {
        (
            "not_permitted",
            "firewall inspection requires elevated permissions",
        )
    } else {
        (
            "not_installed",
            "no firewall CLI (firewall-cmd, ufw, nft) is installed or active",
        )
    };
    ActionResultPayload {
        action_id,
        ok: true,
        exit_code: Some(0),
        stdout: None,
        stderr: None,
        data: Some(json!({
            "available": false,
            "status": status,
            "reason": reason,
        })),
        error: None,
        duration_ms: None,
    }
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

    #[test]
    fn services_processes_ports_and_pm2_parsers() {
        let svc = "nginx.service loaded active running A high performance web server\n\
                   broken.service loaded failed failed Broken daemon\n\
                   oneshot.service loaded active exited Finished oneshot\n\
                   stopped.service loaded inactive dead Stopped unit\n";
        let sv = parse_services_list(svc);
        assert_eq!(sv["total"], 4);
        assert_eq!(sv["active"], 2);
        assert_eq!(sv["failed"], 1);
        assert_eq!(sv["services"][0]["category"], "App & Web");
        assert_eq!(sv["services"][1]["category"], "System & Core");
        assert_eq!(
            classify_service_category(
                "my-custom-worker.service",
                Some("/etc/systemd/system/my-custom-worker.service")
            ),
            "App & Web"
        );
        assert_eq!(
            classify_service_category("postgresql@16.service", None),
            "Database & Cache"
        );
        assert_eq!(
            classify_service_category("docker.service", None),
            "Container & VM"
        );
        assert_eq!(
            classify_service_category("firewalld.service", None),
            "Network & Security"
        );
        assert_eq!(
            classify_service_category("rsyslog.service", None),
            "Monitoring & Log"
        );

        let pol = Policy::from_toml_str(
            r#"
allowed_tools = ["services_list"]
status_services = ["stopped.service"]
"#,
        )
        .unwrap();
        let filtered = parse_services_list_with_policy(svc, true, &pol);
        assert_eq!(filtered["total"], 3);
        let names: Vec<&str> = filtered["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["nginx.service", "broken.service", "stopped.service"]
        );

        let ps = "  PID  PPID USER     COMMAND         %CPU %MEM   RSS\n\
                   1234     1 root     astermon        12.5  1.2 42000\n";
        let pv = parse_top_processes(ps, 5);
        assert_eq!(pv["processes"][0]["pid"], 1234);
        assert_eq!(pv["processes"][0]["comm"], "astermon");

        let ss = "Netid State Recv-Q Send-Q Local Address:Port Peer Address:Port Process\n\
                  tcp   LISTEN 0     128    0.0.0.0:8270       0.0.0.0:*         users:((\"astermon\",pid=1,fd=7))\n";
        let lv = parse_listening_ports(ss);
        assert_eq!(lv["ports"][0]["localAddr"], "0.0.0.0:8270");

        let pm2 = parse_pm2_jlist(
            r#"[{"name":"api","pid":99,"pm2_env":{"status":"online","restart_time":2},"monit":{"cpu":1.5,"memory":1048576}}]"#,
        );
        assert_eq!(pm2["available"], true);
        assert_eq!(pm2["processes"][0]["name"], "api");
        assert_eq!(parse_pm2_jlist("not-json")["available"], false);
    }
}
