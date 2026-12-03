//! Cached node status aggregation and fleet summary for the Fleet window.

use std::{collections::HashMap, sync::OnceLock, time::Duration};

use serde::Serialize;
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
const STATUS_TIMEOUT: Duration = Duration::from_secs(12);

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

static STATUS_CACHE: OnceLock<Mutex<HashMap<String, NodeStatusReport>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, NodeStatusReport>> {
    STATUS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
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

    if !refresh && online {
        let guard = cache().lock().await;
        if let Some(cached) = guard.get(node_id) {
            if now.saturating_sub(cached.cached_at) < CACHE_TTL_MS {
                return Ok(cached.clone());
            }
        }
    }

    if !online {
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

    let report = NodeStatusReport {
        node_id: node.id.clone(),
        label: node.label,
        online: true,
        agent_version: node.agent_version,
        last_seen_at: node.last_seen_at,
        cached_at: now_ms(),
        overview: unwrap_or_note("node_overview", r_over),
        disk: unwrap_or_note("disk_usage", r_disk),
        services: unwrap_or_note("services_list", r_svc),
        processes: unwrap_or_note("top_processes", r_proc),
        ports: unwrap_or_note("listening_ports", r_ports),
        failed_units: unwrap_or_note("failed_units", r_fail),
        pm2: unwrap_or_note("pm2_status", r_pm2),
        unavailable_tools: unavailable,
    };

    cache().lock().await.insert(node.id, report.clone());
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
}
