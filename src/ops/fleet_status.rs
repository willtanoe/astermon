//! Cached node status aggregation and fleet summary for the Fleet window.

use std::{
    collections::{HashMap, VecDeque},
    sync::OnceLock,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        dispatch::execute_signed_envelope,
        nodes,
        rbac::{require_node_permission, OpsPerm},
    },
    state::AppState,
};

const CACHE_TTL_MS: i64 = 20_000;
const STALE_AFTER_MS: i64 = 90_000;
const STATUS_TIMEOUT: Duration = Duration::from_secs(12);
pub const NODE_HISTORY_CAPACITY: usize = 60;
const REFRESH_PER_NODE_COOLDOWN_MS: i64 = 5_000;
const REFRESH_GLOBAL_WINDOW_MS: i64 = 10_000;
const REFRESH_GLOBAL_MAX: usize = 10;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeStatusReport {
    pub node_id: String,
    pub label: String,
    pub online: bool,
    pub agent_version: String,
    pub last_seen_at: Option<i64>,
    pub cached_at: i64,
    pub overview: Option<Value>,
    pub disk: Option<Value>,
    pub services: Option<Value>,
    pub processes: Option<Value>,
    pub ports: Option<Value>,
    pub failed_units: Option<Value>,
    pub pm2: Option<Value>,
    pub unavailable_tools: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetSummaryRow {
    pub node_id: String,
    pub label: String,
    pub online: bool,
    pub last_seen_at: Option<i64>,
    pub cached_at: Option<i64>,
    pub load1: Option<f64>,
    pub mem_used_percent: Option<f64>,
    pub max_disk_percent: Option<u64>,
    pub services_active: Option<u64>,
    pub services_failed: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MountSummary {
    pub mount: String,
    pub used_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub used_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NodeMetricSample {
    pub ts: i64,
    pub cpu_percent: Option<f64>,
    pub load1: Option<f64>,
    pub mem_used_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FleetNodeSummary {
    pub node_id: String,
    pub label: String,
    pub status: String,
    pub online: bool,
    pub is_local: bool,
    pub since_at: Option<i64>,
    pub agent_version: Option<String>,
    pub update_available: bool,
    pub latest_version: Option<String>,
    pub allow_self_update: Option<bool>,
    pub self_update_helper_ready: Option<bool>,
    pub os_short: Option<String>,
    pub kernel_short: Option<String>,
    pub arch: Option<String>,
    pub cores: Option<u32>,
    pub uptime_secs: Option<u64>,
    pub cpu_percent: Option<f64>,
    pub load1: Option<f64>,
    pub load5: Option<f64>,
    pub load15: Option<f64>,
    pub mem_used_bytes: Option<u64>,
    pub mem_total_bytes: Option<u64>,
    pub mem_used_percent: Option<f64>,
    pub swap_used_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub mounts: Option<Vec<MountSummary>>,
    pub max_disk_percent: Option<u64>,
    pub failed_service_count: Option<u64>,
    pub failed_service_names: Option<Vec<String>>,
    pub last_seen_at: Option<i64>,
    pub enrolled_at: i64,
    pub hub_fingerprint: Option<String>,
    pub cached_at: Option<i64>,
    pub mutate_enabled: Option<bool>,
    pub allowed_tools_count: Option<usize>,
    pub history: Vec<NodeMetricSample>,
}

static STATUS_CACHE: OnceLock<Mutex<HashMap<String, NodeStatusReport>>> = OnceLock::new();
static HISTORY_CACHE: OnceLock<Mutex<HashMap<String, VecDeque<NodeMetricSample>>>> =
    OnceLock::new();
static REFRESH_LIMITER: OnceLock<Mutex<RefreshRateLimiter>> = OnceLock::new();

#[derive(Default)]
pub struct RefreshRateLimiter {
    per_node_last_ms: HashMap<String, i64>,
    global_timestamps_ms: VecDeque<i64>,
}

impl RefreshRateLimiter {
    pub fn check_and_record(&mut self, node_id: &str, now: i64) -> Result<(), u64> {
        while let Some(&front) = self.global_timestamps_ms.front() {
            if now.saturating_sub(front) >= REFRESH_GLOBAL_WINDOW_MS {
                self.global_timestamps_ms.pop_front();
            } else {
                break;
            }
        }
        if self.global_timestamps_ms.len() >= REFRESH_GLOBAL_MAX {
            let wait_ms = REFRESH_GLOBAL_WINDOW_MS
                .saturating_sub(now.saturating_sub(*self.global_timestamps_ms.front().unwrap()));
            return Err(((wait_ms + 999) / 1000).max(1) as u64);
        }
        if let Some(&last) = self.per_node_last_ms.get(node_id) {
            let elapsed = now.saturating_sub(last);
            if elapsed < REFRESH_PER_NODE_COOLDOWN_MS {
                let wait_ms = REFRESH_PER_NODE_COOLDOWN_MS.saturating_sub(elapsed);
                return Err(((wait_ms + 999) / 1000).max(1) as u64);
            }
        }
        self.per_node_last_ms.insert(node_id.to_string(), now);
        self.global_timestamps_ms.push_back(now);
        Ok(())
    }
}

fn cache() -> &'static Mutex<HashMap<String, NodeStatusReport>> {
    STATUS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn history_cache() -> &'static Mutex<HashMap<String, VecDeque<NodeMetricSample>>> {
    HISTORY_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn refresh_limiter() -> &'static Mutex<RefreshRateLimiter> {
    REFRESH_LIMITER.get_or_init(|| Mutex::new(RefreshRateLimiter::default()))
}

pub fn push_history_sample(
    ring: &mut VecDeque<NodeMetricSample>,
    sample: NodeMetricSample,
    cap: usize,
) {
    if cap == 0 {
        return;
    }
    while ring.len() >= cap {
        ring.pop_front();
    }
    ring.push_back(sample);
}

async fn run_read(
    state: &AppState,
    node_id: &str,
    tool: &str,
    args: Value,
) -> Result<Value, String> {
    let res = execute_signed_envelope(
        &state.db,
        &state.hub_keys,
        &state.node_registry,
        node_id,
        tool,
        args,
        None,
        STATUS_TIMEOUT,
    )
    .await
    .map_err(|e| e.to_string())?;
    if !res.ok {
        return Err(res
            .error
            .or(res.stderr)
            .unwrap_or_else(|| "tool failed".into()));
    }
    Ok(res
        .data
        .unwrap_or_else(|| json!({ "stdout": res.stdout.unwrap_or_default() })))
}

pub async fn fetch_node_status(
    state: &AppState,
    user: &AuthUser,
    node_id: &str,
    refresh: bool,
) -> AppResult<NodeStatusReport> {
    require_node_permission(&state.db, user, node_id, OpsPerm::Run).await?;
    let online_ids = state.node_registry.online_node_ids().await;
    let all = nodes::list_nodes_for_user(&state.db, user, &online_ids).await?;
    let node = all
        .into_iter()
        .find(|n| n.id == node_id)
        .ok_or(AppError::NotFound("node not found"))?;
    let online = node.online && node.revoked_at.is_none();
    let now = now_ms();

    if refresh && online {
        let mut limiter = refresh_limiter().lock().await;
        if let Err(retry_after_secs) = limiter.check_and_record(node_id, now) {
            return Err(AppError::TooManyRequests {
                message: "node metrics refresh rate limit exceeded",
                retry_after_secs,
            });
        }
    }

    if !refresh && online {
        let guard = cache().lock().await;
        if let Some(cached) = guard.get(node_id) {
            if now.saturating_sub(cached.cached_at) < CACHE_TTL_MS {
                return Ok(cached.clone());
            }
        }
    }

    if !online {
        let guard = cache().lock().await;
        if let Some(prev) = guard.get(node_id) {
            let mut stale = prev.clone();
            stale.label = node.label;
            stale.online = false;
            stale.agent_version = node.agent_version;
            stale.last_seen_at = node.last_seen_at;
            return Ok(stale);
        }
        return Ok(NodeStatusReport {
            node_id: node.id,
            label: node.label,
            online: false,
            agent_version: node.agent_version,
            last_seen_at: node.last_seen_at,
            cached_at: now,
            overview: None,
            disk: None,
            services: None,
            processes: None,
            ports: None,
            failed_units: None,
            pm2: None,
            unavailable_tools: HashMap::new(),
        });
    }

    let (r_over, r_disk, r_svc, r_proc, r_ports, r_fail, r_pm2) = tokio::join!(
        run_read(state, node_id, "node_overview", json!({})),
        run_read(state, node_id, "disk_usage", json!({})),
        run_read(state, node_id, "services_list", json!({ "state": "all" })),
        run_read(state, node_id, "top_processes", json!({ "limit": 10 })),
        run_read(state, node_id, "listening_ports", json!({})),
        run_read(state, node_id, "failed_units", json!({})),
        run_read(state, node_id, "pm2_status", json!({})),
    );

    let mut unavailable = HashMap::new();
    let mut unwrap_or_note = |tool: &str, res: Result<Value, String>| -> Option<Value> {
        match res {
            Ok(v) => Some(v),
            Err(err) => {
                unavailable.insert(tool.to_string(), err);
                None
            }
        }
    };

    let cached_now = now_ms();
    let report = NodeStatusReport {
        node_id: node.id.clone(),
        label: node.label,
        online: true,
        agent_version: node.agent_version,
        last_seen_at: node.last_seen_at,
        cached_at: cached_now,
        overview: unwrap_or_note("node_overview", r_over),
        disk: unwrap_or_note("disk_usage", r_disk),
        services: unwrap_or_note("services_list", r_svc),
        processes: unwrap_or_note("top_processes", r_proc),
        ports: unwrap_or_note("listening_ports", r_ports),
        failed_units: unwrap_or_note("failed_units", r_fail),
        pm2: unwrap_or_note("pm2_status", r_pm2),
        unavailable_tools: unavailable,
    };

    cache().lock().await.insert(node.id.clone(), report.clone());
    let sample = sample_from_report(&report);
    {
        let mut hist = history_cache().lock().await;
        let ring = hist.entry(node.id.clone()).or_default();
        push_history_sample(ring, sample, NODE_HISTORY_CAPACITY);
    }
    state.events.publish(
        "ops.fleet",
        json!({ "nodeId": node.id, "cachedAt": cached_now }),
    );
    Ok(report)
}

pub async fn fetch_fleet_summary(
    state: &AppState,
    user: &AuthUser,
    refresh: bool,
) -> AppResult<Vec<FleetSummaryRow>> {
    let online_ids = state.node_registry.online_node_ids().await;
    let visible: Vec<_> = nodes::list_nodes_for_user(&state.db, user, &online_ids)
        .await?
        .into_iter()
        .filter(|n| n.revoked_at.is_none())
        .collect();

    let mut rows = Vec::with_capacity(visible.len());
    for n in visible {
        if !n.online {
            rows.push(FleetSummaryRow {
                node_id: n.id,
                label: n.label,
                online: false,
                last_seen_at: n.last_seen_at,
                cached_at: None,
                load1: None,
                mem_used_percent: None,
                max_disk_percent: None,
                services_active: None,
                services_failed: None,
            });
            continue;
        }
        let report = fetch_node_status(state, user, &n.id, refresh).await.ok();
        rows.push(summary_from_report(&n, report.as_ref()));
    }
    Ok(rows)
}

pub fn summary_from_report(
    node: &nodes::NodeSummary,
    report: Option<&NodeStatusReport>,
) -> FleetSummaryRow {
    let load1 = report
        .and_then(|r| r.overview.as_ref())
        .and_then(|v| v.get("load1"))
        .and_then(Value::as_f64);
    let mem_used_percent = report
        .and_then(|r| r.overview.as_ref())
        .and_then(|v| v.get("memUsedPercent"))
        .and_then(Value::as_f64);
    let max_disk_percent = report
        .and_then(|r| r.disk.as_ref())
        .and_then(|v| v.get("maxUsedPercent"))
        .and_then(Value::as_u64);
    let services_active = report
        .and_then(|r| r.services.as_ref())
        .and_then(|v| v.get("active"))
        .and_then(Value::as_u64);
    let services_failed = report
        .and_then(|r| r.services.as_ref())
        .and_then(|v| v.get("failed"))
        .and_then(Value::as_u64);
    FleetSummaryRow {
        node_id: node.id.clone(),
        label: node.label.clone(),
        online: node.online,
        last_seen_at: node.last_seen_at,
        cached_at: report.map(|r| r.cached_at),
        load1,
        mem_used_percent,
        max_disk_percent,
        services_active,
        services_failed,
    }
}

pub fn sample_from_report(report: &NodeStatusReport) -> NodeMetricSample {
    let ov = report.overview.as_ref();
    let cpu_percent = ov.and_then(|v| v.get("cpuPercent")).and_then(Value::as_f64);
    let load1 = ov.and_then(|v| v.get("load1")).and_then(Value::as_f64);
    let mem_used_percent = ov
        .and_then(|v| v.get("memUsedPercent"))
        .and_then(Value::as_f64);
    NodeMetricSample {
        ts: report.cached_at,
        cpu_percent,
        load1,
        mem_used_percent,
    }
}

pub async fn get_node_helper_ready(node_id: &str) -> Option<bool> {
    let guard = cache().lock().await;
    guard
        .get(node_id)
        .and_then(|r| r.overview.as_ref())
        .and_then(|ov| ov.get("selfUpdateHelperReady"))
        .and_then(Value::as_bool)
}

/// Ingest lightweight host metrics carried in a node's periodic heartbeat without
/// sending signed envelopes or writing audit rows.
pub async fn ingest_heartbeat_metrics(
    node_id: &str,
    m: &astermon_proto::protocol::HeartbeatMetrics,
) {
    let now = now_ms();
    let mut ov = serde_json::Map::new();
    if let Some(ref os) = m.os_short {
        ov.insert("os".into(), json!(os));
    }
    if let Some(ref k) = m.kernel_short {
        ov.insert("kernel".into(), json!(k));
    }
    if let Some(ref a) = m.arch {
        ov.insert("arch".into(), json!(a));
    }
    if let Some(c) = m.cores {
        ov.insert("cores".into(), json!(c));
    }
    if let Some(u) = m.uptime_secs {
        ov.insert("uptimeSecs".into(), json!(u));
    }
    if let Some(l1) = m.load1 {
        ov.insert("load1".into(), json!(l1));
    }
    if let Some(l5) = m.load5 {
        ov.insert("load5".into(), json!(l5));
    }
    if let Some(l15) = m.load15 {
        ov.insert("load15".into(), json!(l15));
    }
    if let Some(t) = m.mem_total_kb {
        ov.insert("memTotalKb".into(), json!(t));
    }
    if let Some(pct) = m.mem_used_percent {
        ov.insert("memUsedPercent".into(), json!(pct));
    }
    if let Some(st) = m.swap_total_kb {
        ov.insert("swapTotalKb".into(), json!(st));
    }
    if let Some(su) = m.swap_used_kb {
        ov.insert("swapUsedKb".into(), json!(su));
    }
    if let Some(ready) = m.self_update_helper_ready {
        ov.insert("selfUpdateHelperReady".into(), json!(ready));
    }
    let ov_val = Value::Object(ov);

    let sample = NodeMetricSample {
        ts: now,
        cpu_percent: m
            .load1
            .zip(m.cores)
            .map(|(l1, c)| ((l1 / (c.max(1) as f64)) * 100.0).min(100.0)),
        load1: m.load1,
        mem_used_percent: m.mem_used_percent,
    };

    {
        let mut guard = cache().lock().await;
        if let Some(existing) = guard.get_mut(node_id) {
            existing.overview = Some(ov_val);
            existing.cached_at = now;
            existing.online = true;
            existing.last_seen_at = Some(now);
        } else {
            guard.insert(
                node_id.to_string(),
                NodeStatusReport {
                    node_id: node_id.to_string(),
                    label: node_id.to_string(),
                    online: true,
                    agent_version: String::new(),
                    last_seen_at: Some(now),
                    cached_at: now,
                    overview: Some(ov_val),
                    disk: None,
                    services: None,
                    processes: None,
                    ports: None,
                    failed_units: None,
                    pm2: None,
                    unavailable_tools: HashMap::new(),
                },
            );
        }
    }
    {
        let mut hguard = history_cache().lock().await;
        let ring = hguard.entry(node_id.to_string()).or_default();
        push_history_sample(ring, sample, NODE_HISTORY_CAPACITY);
    }
}

pub async fn fetch_fleet_summaries(
    state: &AppState,
    user: &AuthUser,
    refresh: bool,
) -> AppResult<Vec<FleetNodeSummary>> {
    let online_ids = state.node_registry.online_node_ids().await;
    let visible: Vec<_> = nodes::list_nodes_for_user(&state.db, user, &online_ids)
        .await?
        .into_iter()
        .filter(|n| n.revoked_at.is_none())
        .collect();

    let latest_version = state
        .node_updates
        .get_cached_meta()
        .await
        .map(|m| m.latest_version);
    let hub_fp =
        astermon_proto::protocol::hub_pubkey_fingerprint(&state.hub_keys.pubkey_b64()).ok();
    let now = now_ms();

    let mut out = Vec::with_capacity(visible.len());
    for n in visible {
        let report = if refresh && n.online {
            match fetch_node_status(state, user, &n.id, true).await {
                Ok(r) => Some(r),
                Err(e @ AppError::TooManyRequests { .. }) => return Err(e),
                Err(_) => None,
            }
        } else {
            // Routine cached reads never contact nodes, never write audit rows, and never return 429.
            let guard = cache().lock().await;
            guard.get(&n.id).cloned()
        };
        let hist: Vec<NodeMetricSample> = {
            let hguard = history_cache().lock().await;
            hguard
                .get(&n.id)
                .map(|ring| ring.iter().cloned().collect())
                .unwrap_or_default()
        };
        out.push(node_summary_from_parts(
            &n,
            report.as_ref(),
            latest_version.as_deref(),
            hub_fp.as_deref(),
            hist,
            now,
        ));
    }
    Ok(out)
}

pub fn node_summary_from_parts(
    node: &nodes::NodeSummary,
    report: Option<&NodeStatusReport>,
    latest_version: Option<&str>,
    hub_fingerprint: Option<&str>,
    history: Vec<NodeMetricSample>,
    now: i64,
) -> FleetNodeSummary {
    let ov = report.and_then(|r| r.overview.as_ref());
    let disk = report.and_then(|r| r.disk.as_ref());
    let svc = report.and_then(|r| r.services.as_ref());
    let failed_units = report.and_then(|r| r.failed_units.as_ref());

    let agent_version = if node.agent_version.trim().is_empty() {
        None
    } else {
        Some(node.agent_version.clone())
    };
    let update_available = match (agent_version.as_deref(), latest_version) {
        (Some(cur), Some(latest)) => {
            astermon_proto::protocol::is_semver_newer(latest, cur).unwrap_or(false)
        }
        _ => false,
    };

    let status = if node.online {
        if let Some(last) = node.last_seen_at {
            if now.saturating_sub(last) > STALE_AFTER_MS {
                "stale".to_string()
            } else {
                "online".to_string()
            }
        } else {
            "online".to_string()
        }
    } else {
        "offline".to_string()
    };

    let mem_total_kb = ov.and_then(|v| v.get("memTotalKb")).and_then(Value::as_u64);
    let mem_avail_kb = ov
        .and_then(|v| v.get("memAvailableKb"))
        .and_then(Value::as_u64);
    let mem_total_bytes = mem_total_kb.map(|kb| kb.saturating_mul(1024));
    let mem_used_bytes = match (mem_total_kb, mem_avail_kb) {
        (Some(t), Some(a)) => Some(t.saturating_sub(a).saturating_mul(1024)),
        _ => None,
    };

    let swap_total_bytes = ov
        .and_then(|v| v.get("swapTotalKb"))
        .and_then(Value::as_u64)
        .map(|kb| kb.saturating_mul(1024));
    let swap_used_bytes = ov
        .and_then(|v| v.get("swapUsedKb"))
        .and_then(Value::as_u64)
        .map(|kb| kb.saturating_mul(1024));

    let mounts = disk
        .and_then(|v| v.get("filesystems"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let mount = item.get("mount").and_then(Value::as_str)?.to_string();
                    Some(MountSummary {
                        mount,
                        used_bytes: item.get("usedBytes").and_then(Value::as_u64),
                        total_bytes: item.get("totalBytes").and_then(Value::as_u64),
                        used_percent: item.get("usedPercent").and_then(Value::as_f64),
                    })
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let mut failed_names: Vec<String> = failed_units
        .and_then(|v| v.get("units"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|u| {
                    u.get("unit")
                        .or_else(|| u.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    if failed_names.is_empty() {
        if let Some(items) = svc.and_then(|v| v.get("items")).and_then(Value::as_array) {
            failed_names = items
                .iter()
                .filter(|s| {
                    s.get("active").and_then(Value::as_str) == Some("failed")
                        || s.get("sub").and_then(Value::as_str) == Some("failed")
                })
                .filter_map(|s| s.get("name").and_then(Value::as_str).map(str::to_string))
                .collect();
        }
    }

    let failed_service_count = svc
        .and_then(|v| v.get("failed"))
        .and_then(Value::as_u64)
        .or_else(|| {
            if failed_units.is_some() {
                Some(failed_names.len() as u64)
            } else {
                None
            }
        });
    let failed_service_names = if failed_service_count.is_some() {
        Some(failed_names)
    } else {
        None
    };

    let allow_self_update = if node.supported_tools.is_empty() {
        None
    } else {
        Some(node.supported_tools.iter().any(|t| t == "node.self_update"))
    };
    let allowed_tools_count = if node.supported_tools.is_empty() {
        None
    } else {
        Some(node.supported_tools.len())
    };
    let mutate_enabled = if node.is_local {
        Some(node.local_mutate_enabled)
    } else if node.supported_tools.is_empty() {
        None
    } else {
        Some(node.supported_tools.iter().any(|t| {
            matches!(
                t.as_str(),
                "service.restart"
                    | "service.reload"
                    | "fail2ban.ban"
                    | "fail2ban.unban"
                    | "firewall.block_ip"
            )
        }))
    };

    let self_update_helper_ready = ov
        .and_then(|v| v.get("selfUpdateHelperReady"))
        .and_then(Value::as_bool);
    FleetNodeSummary {
        node_id: node.id.clone(),
        label: node.label.clone(),
        status,
        online: node.online,
        is_local: node.is_local,
        since_at: node.last_seen_at.or(Some(node.created_at)),
        agent_version,
        update_available,
        latest_version: latest_version.map(str::to_string),
        allow_self_update,
        self_update_helper_ready,
        os_short: ov
            .and_then(|v| v.get("os"))
            .and_then(Value::as_str)
            .map(str::to_string),
        kernel_short: ov
            .and_then(|v| v.get("kernel"))
            .and_then(Value::as_str)
            .map(str::to_string),
        arch: ov
            .and_then(|v| v.get("arch"))
            .and_then(Value::as_str)
            .map(str::to_string),
        cores: ov
            .and_then(|v| v.get("cores"))
            .and_then(Value::as_u64)
            .and_then(|c| u32::try_from(c).ok()),
        uptime_secs: ov.and_then(|v| v.get("uptimeSecs")).and_then(Value::as_u64),
        cpu_percent: ov.and_then(|v| v.get("cpuPercent")).and_then(Value::as_f64),
        load1: ov.and_then(|v| v.get("load1")).and_then(Value::as_f64),
        load5: ov.and_then(|v| v.get("load5")).and_then(Value::as_f64),
        load15: ov.and_then(|v| v.get("load15")).and_then(Value::as_f64),
        mem_used_bytes,
        mem_total_bytes,
        mem_used_percent: ov
            .and_then(|v| v.get("memUsedPercent"))
            .and_then(Value::as_f64),
        swap_used_bytes,
        swap_total_bytes,
        mounts,
        max_disk_percent: disk
            .and_then(|v| v.get("maxUsedPercent"))
            .and_then(Value::as_u64),
        failed_service_count,
        failed_service_names,
        last_seen_at: node.last_seen_at,
        enrolled_at: node.created_at,
        hub_fingerprint: hub_fingerprint.map(str::to_string),
        cached_at: report.map(|r| r.cached_at),
        mutate_enabled,
        allowed_tools_count,
        history,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_gracefully_handles_missing_tools() {
        let node = nodes::NodeSummary {
            id: "n1".into(),
            label: "web-1".into(),
            status: "online".into(),
            online: true,
            agent_version: "0.1.0".into(),
            supported_tools: vec![],
            last_seen_at: Some(123),
            created_at: 100,
            revoked_at: None,
            is_local: false,
            local_mutate_enabled: false,
        };
        let row = summary_from_report(&node, None);
        assert!(row.online);
        assert_eq!(row.load1, None);
        assert_eq!(row.mem_used_percent, None);
        assert_eq!(row.max_disk_percent, None);
        assert_eq!(row.services_active, None);
    }

    #[test]
    fn node_summary_marks_absent_fields_none_and_offline_stale() {
        let node = nodes::NodeSummary {
            id: "n2".into(),
            label: "old-agent".into(),
            status: "enrolled".into(),
            online: false,
            agent_version: "0.9.0".into(),
            supported_tools: vec![],
            last_seen_at: Some(1_000),
            created_at: 500,
            revoked_at: None,
            is_local: false,
            local_mutate_enabled: false,
        };
        let summary =
            node_summary_from_parts(&node, None, Some("0.10.1"), Some("abc"), vec![], 500_000);
        assert_eq!(summary.status, "offline");
        assert!(summary.update_available);
        assert_eq!(summary.cpu_percent, None);
        assert_eq!(summary.mem_used_bytes, None);
        assert_eq!(summary.mounts, None);
        assert_eq!(summary.failed_service_count, None);
        assert_eq!(summary.allow_self_update, None);
    }

    #[test]
    fn refresh_rate_limiter_enforces_per_node_and_global_limits() {
        let mut lim = RefreshRateLimiter::default();
        assert!(lim.check_and_record("n1", 10_000).is_ok());
        assert!(lim.check_and_record("n1", 12_000).is_err());
        assert!(lim.check_and_record("n1", 15_001).is_ok());

        for i in 0..8 {
            assert!(lim.check_and_record(&format!("other_{i}"), 16_000).is_ok());
        }
        assert!(lim.check_and_record("other_99", 16_500).is_err());
    }

    #[test]
    fn history_ring_buffer_is_bounded() {
        let mut ring = VecDeque::new();
        for i in 0..100 {
            push_history_sample(
                &mut ring,
                NodeMetricSample {
                    ts: i,
                    cpu_percent: Some(10.0),
                    load1: Some(0.5),
                    mem_used_percent: Some(40.0),
                },
                NODE_HISTORY_CAPACITY,
            );
        }
        assert_eq!(ring.len(), NODE_HISTORY_CAPACITY);
        assert_eq!(ring.front().unwrap().ts, 40);
        assert_eq!(ring.back().unwrap().ts, 99);
    }

    #[test]
    fn old_0101_overview_payload_marks_arch_and_swap_none() {
        let node = nodes::NodeSummary {
            id: "n_0101".into(),
            label: "node-0101".into(),
            status: "enrolled".into(),
            online: true,
            agent_version: "0.10.1".into(),
            supported_tools: vec!["node_overview".into()],
            last_seen_at: Some(500_000),
            created_at: 100_000,
            revoked_at: None,
            is_local: false,
            local_mutate_enabled: false,
        };
        // Payload shaped like agent 0.10.1: has os, kernel, cores, load1, mem, but NO arch and NO swap
        let report = NodeStatusReport {
            node_id: "n_0101".into(),
            label: "node-0101".into(),
            online: true,
            agent_version: "0.10.1".into(),
            last_seen_at: Some(500_000),
            cached_at: 500_000,
            overview: Some(json!({
                "os": "Ubuntu 24.04",
                "kernel": "6.8.0",
                "cores": 4,
                "uptimeSecs": 3600,
                "load1": 0.5,
                "load5": 0.4,
                "load15": 0.3,
                "memTotalKb": 8_000_000,
                "memUsedPercent": 25.0
            })),
            disk: None,
            services: None,
            processes: None,
            ports: None,
            failed_units: None,
            pm2: None,
            unavailable_tools: HashMap::new(),
        };
        let summary = node_summary_from_parts(
            &node,
            Some(&report),
            Some("0.10.1"),
            Some("fp"),
            vec![],
            500_000,
        );
        assert_eq!(summary.os_short.as_deref(), Some("Ubuntu 24.04"));
        assert_eq!(summary.cores, Some(4));
        assert_eq!(summary.arch, None);
        assert_eq!(summary.swap_total_bytes, None);
        assert_eq!(summary.swap_used_bytes, None);
    }
}
