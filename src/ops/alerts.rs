//! Proactive node alerts ported from sysagent's alert evaluator: per-node thresholds for disk,
//! memory, failed units, load and offline state, with a recovery margin, bucketed escalation
//! and a notification cooldown.
//!
//! Inputs are the structured `data` returned by read tools (`node_overview`, `disk_usage`,
//! `failed_units`) and the node heartbeat (`nodes.last_seen_at`). Missing data is never an
//! alert: a tool that fails or is not allowed on a node is simply skipped.
//!
//! Delivery: in-app notification center (the bell), the `ops.alert` SSE event, and an optional
//! generic outgoing webhook configured with `alert_webhook_url`. Web Push is not wired yet.

use std::{collections::HashMap, sync::OnceLock, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

use crate::{
    db::{self, now_ms},
    error::{AppError, AppResult},
    events::EventBus,
    notifications::{self, NewNotification},
    ops::{
        dispatch::execute_signed_envelope,
        hub_keys::HubKeys,
        rbac::{evaluate_node_permission, OpsPerm},
        wss::{ActionResultPayload, NodeRegistry},
    },
};

pub const CONFIG_SETTING: &str = "opsAlertConfig";
pub const KINDS: &[&str] = &["disk", "memory", "failed_units", "load", "offline"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Thresholds {
    pub disk_percent: f64,
    pub memory_percent: f64,
    pub failed_units: f64,
    pub load_per_core: f64,
    pub offline_secs: f64,
    /// Percentage points (disk/memory) or percent of threshold (load) below the threshold
    /// before an open alert resolves.
    pub recovery_margin: f64,
    pub cooldown_secs: f64,
    /// Size of one escalation bucket in percentage points (disk/memory).
    pub bucket_step: f64,
    pub poll_secs: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            disk_percent: 85.0,
            memory_percent: 90.0,
            failed_units: 1.0,
            load_per_core: 2.0,
            offline_secs: 180.0,
            recovery_margin: 5.0,
            cooldown_secs: 3600.0,
            bucket_step: 5.0,
            poll_secs: 60.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct NodeOverride {
    pub disk_percent: Option<f64>,
    pub memory_percent: Option<f64>,
    pub failed_units: Option<f64>,
    pub load_per_core: Option<f64>,
    pub offline_secs: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AlertConfig {
    pub global: Thresholds,
    pub nodes: HashMap<String, NodeOverride>,
}

impl AlertConfig {
    pub fn for_node(&self, node_id: &str) -> Thresholds {
        let mut t = self.global.clone();
        if let Some(o) = self.nodes.get(node_id) {
            if let Some(v) = o.disk_percent {
                t.disk_percent = v;
            }
            if let Some(v) = o.memory_percent {
                t.memory_percent = v;
            }
            if let Some(v) = o.failed_units {
                t.failed_units = v;
            }
            if let Some(v) = o.load_per_core {
                t.load_per_core = v;
            }
            if let Some(v) = o.offline_secs {
                t.offline_secs = v;
            }
        }
        t
    }

    pub fn validate(&self) -> AppResult<()> {
        let g = &self.global;
        let in_range = |name: &str, v: f64, lo: f64, hi: f64| -> AppResult<()> {
            if v.is_finite() && v >= lo && v <= hi {
                Ok(())
            } else {
                Err(AppError::bad_request(format!(
                    "{name} must be between {lo} and {hi}"
                )))
            }
        };
        in_range("diskPercent", g.disk_percent, 1.0, 100.0)?;
        in_range("memoryPercent", g.memory_percent, 1.0, 100.0)?;
        in_range("failedUnits", g.failed_units, 1.0, 1000.0)?;
        in_range("loadPerCore", g.load_per_core, 0.1, 100.0)?;
        in_range("offlineSecs", g.offline_secs, 30.0, 86_400.0)?;
        in_range("recoveryMargin", g.recovery_margin, 0.0, 50.0)?;
        in_range("cooldownSecs", g.cooldown_secs, 60.0, 604_800.0)?;
        in_range("bucketStep", g.bucket_step, 1.0, 50.0)?;
        in_range("pollSecs", g.poll_secs, 15.0, 3600.0)?;
        for (node, o) in &self.nodes {
            if node.trim().is_empty() {
                return Err(AppError::bad_request("override node id must not be empty"));
            }
            if let Some(v) = o.disk_percent {
                in_range("node diskPercent", v, 1.0, 100.0)?;
            }
            if let Some(v) = o.memory_percent {
                in_range("node memoryPercent", v, 1.0, 100.0)?;
            }
            if let Some(v) = o.failed_units {
                in_range("node failedUnits", v, 1.0, 1000.0)?;
            }
            if let Some(v) = o.load_per_core {
                in_range("node loadPerCore", v, 0.1, 100.0)?;
            }
            if let Some(v) = o.offline_secs {
                in_range("node offlineSecs", v, 30.0, 86_400.0)?;
            }
        }
        Ok(())
    }
}

pub async fn load_config(db: &SqlitePool) -> AlertConfig {
    db::get_setting(db, CONFIG_SETTING)
        .await
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub async fn save_config(db: &SqlitePool, cfg: &AlertConfig) -> AppResult<()> {
    cfg.validate()?;
    let raw = serde_json::to_string(cfg)
        .map_err(|e| AppError::internal(format!("alert config serialize: {e}")))?;
    db::set_setting(db, CONFIG_SETTING, &raw).await
}

/// Result of comparing one reading with its thresholds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// 0 = not breaching, otherwise 1.. escalating bucket.
    pub bucket: u32,
    /// True once the value is clear of the recovery margin.
    pub recovered: bool,
    pub threshold: f64,
}

pub fn level(kind: &str, value: f64, t: &Thresholds) -> Option<Level> {
    let step = t.bucket_step.max(1.0);
    let (thr, margin, bucket_unit) = match kind {
        "disk" => (t.disk_percent, t.recovery_margin, step),
        "memory" => (t.memory_percent, t.recovery_margin, step),
        "failed_units" => (t.failed_units, 0.0, 2.0),
        "load" => (t.load_per_core, t.load_per_core * 0.10, 0.5),
        "offline" => (t.offline_secs, 0.0, 3600.0),
        _ => return None,
    };
    let breaching = value >= thr;
    let bucket = if breaching {
        1 + ((value - thr) / bucket_unit).floor() as u32
    } else {
        0
    };
    let recovered = value < thr - margin;
    Some(Level {
        bucket,
        recovered,
        threshold: thr,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenState {
    pub bucket: u32,
    pub last_notified_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Fire(u32),
    Escalate(u32),
    Renotify(u32),
    Resolve,
}

/// Pure state machine: open/escalate/renotify/resolve with hysteresis and cooldown.
pub fn decide(open: Option<OpenState>, lvl: Level, now_ms: i64, cooldown_ms: i64) -> Action {
    match open {
        None if lvl.bucket > 0 => Action::Fire(lvl.bucket),
        None => Action::None,
        Some(s) if lvl.recovered && lvl.bucket == 0 => {
            let _ = s;
            Action::Resolve
        }
        Some(s) if lvl.bucket > s.bucket => Action::Escalate(lvl.bucket),
        Some(s) if lvl.bucket > 0 && now_ms - s.last_notified_ms >= cooldown_ms => {
            Action::Renotify(s.bucket)
        }
        Some(_) => Action::None,
    }
}

fn describe(kind: &str, node: &str, value: f64, thr: f64) -> String {
    match kind {
        "disk" => format!("{node}: disk usage {value:.0}% (threshold {thr:.0}%)"),
        "memory" => format!("{node}: memory usage {value:.0}% (threshold {thr:.0}%)"),
        "failed_units" => format!("{node}: {value:.0} failed systemd unit(s) (threshold {thr:.0})"),
        "load" => format!("{node}: load {value:.2} per core (threshold {thr:.2})"),
        "offline" => format!(
            "{node}: offline for {} min (threshold {} min)",
            (value / 60.0).round(),
            (thr / 60.0).round()
        ),
        _ => format!("{node}: {kind} {value}"),
    }
}

fn title_for(kind: &str, resolved: bool) -> String {
    let what = match kind {
        "disk" => "Disk usage",
        "memory" => "Memory usage",
        "failed_units" => "Failed units",
        "load" => "High load",
        "offline" => "Node offline",
        other => other,
    };
    if resolved {
        format!("{what}: resolved")
    } else {
        format!("{what} alert")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRecord {
    pub id: String,
    pub node_id: String,
    pub node_label: Option<String>,
    pub kind: String,
    pub severity: String,
    pub bucket: i64,
    pub value: f64,
    pub threshold: f64,
    pub message: String,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub resolved_at: Option<i64>,
    pub acked_by: Option<i64>,
    pub acked_at: Option<i64>,
}

#[derive(Clone)]
pub struct AlertEngine {
    db: SqlitePool,
    events: EventBus,
    webhook_url: Option<String>,
}

static GLOBAL: OnceLock<AlertEngine> = OnceLock::new();

/// Register the process-wide engine used by [`observe`].
pub fn install(engine: AlertEngine) {
    let _ = GLOBAL.set(engine);
}

/// Feed a finished read-tool result into the evaluator (best effort, never blocks the caller).
pub fn observe(node_id: &str, tool: &str, result: &ActionResultPayload) {
    let Some(engine) = GLOBAL.get() else {
        return;
    };
    let readings = readings_from_result(tool, result);
    if readings.is_empty() {
        return;
    }
    let engine = engine.clone();
    let node_id = node_id.to_string();
    tokio::spawn(async move {
        for (kind, value) in readings {
            if let Err(e) = engine.ingest(&node_id, kind, value).await {
                tracing::warn!(error = %e, node = %node_id, kind, "alert ingest failed");
            }
        }
    });
}

/// Extract `(kind, value)` readings from a tool result; empty when data is absent or the tool failed.
pub fn readings_from_result(tool: &str, result: &ActionResultPayload) -> Vec<(&'static str, f64)> {
    let mut out = Vec::new();
    if !result.ok {
        return out;
    }
    let Some(data) = result.data.as_ref() else {
        return out;
    };
    match tool {
        "node_overview" => {
            let total = data.get("memTotalKb").and_then(Value::as_f64);
            let avail = data.get("memAvailableKb").and_then(Value::as_f64);
            if let (Some(t), Some(a)) = (total, avail) {
                if t > 0.0 {
                    out.push(("memory", ((t - a) / t * 100.0).clamp(0.0, 100.0)));
                }
            }
            let load1 = data.get("load1").and_then(Value::as_f64);
            let cores = data.get("cores").and_then(Value::as_f64);
            if let (Some(l), Some(c)) = (load1, cores) {
                if c > 0.0 {
                    out.push(("load", l / c));
                }
            }
        }
        "disk_usage" => {
            if let Some(v) = data.get("maxUsedPercent").and_then(Value::as_f64) {
                out.push(("disk", v));
            }
        }
        "failed_units" => {
            if let Some(v) = data.get("failedCount").and_then(Value::as_f64) {
                out.push(("failed_units", v));
            }
        }
        _ => {}
    }
    out
}

impl AlertEngine {
    pub fn new(db: SqlitePool, events: EventBus, webhook_url: Option<String>) -> Self {
        Self {
            db,
            events,
            webhook_url,
        }
    }

    pub async fn ingest(&self, node_id: &str, kind: &str, value: f64) -> AppResult<Action> {
        let cfg = load_config(&self.db).await;
        let th = cfg.for_node(node_id);
        let Some(lvl) = level(kind, value, &th) else {
            return Ok(Action::None);
        };
        let now = now_ms();
        let open = sqlx::query(
            "SELECT id, bucket, last_notified_at FROM ops_alerts
             WHERE node_id = ? AND kind = ? AND status = 'open'",
        )
        .bind(node_id)
        .bind(kind)
        .fetch_optional(&self.db)
        .await?;
        let open_state = open.as_ref().map(|r| OpenState {
            bucket: r.get::<i64, _>("bucket") as u32,
            last_notified_ms: r.get("last_notified_at"),
        });
        let open_id: Option<String> = open.as_ref().map(|r| r.get("id"));
        let action = decide(open_state, lvl, now, (th.cooldown_secs * 1000.0) as i64);

        let label: String = sqlx::query_scalar("SELECT label FROM nodes WHERE id = ?")
            .bind(node_id)
            .fetch_optional(&self.db)
            .await?
            .unwrap_or_else(|| node_id.to_string());
        let message = describe(kind, &label, value, lvl.threshold);
        let severity = if kind == "offline" || lvl.bucket >= 3 {
            "critical"
        } else {
            "warning"
        };

        match action {
            Action::None => {
                if let Some(id) = &open_id {
                    sqlx::query("UPDATE ops_alerts SET value = ?, updated_at = ? WHERE id = ?")
                        .bind(value)
                        .bind(now)
                        .bind(id)
                        .execute(&self.db)
                        .await?;
                }
            }
            Action::Fire(bucket) => {
                let id = format!("alr_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
                sqlx::query(
                    "INSERT INTO ops_alerts (id, node_id, kind, severity, bucket, value, threshold,
                        message, status, created_at, updated_at, last_notified_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'open', ?, ?, ?)",
                )
                .bind(&id)
                .bind(node_id)
                .bind(kind)
                .bind(severity)
                .bind(bucket as i64)
                .bind(value)
                .bind(lvl.threshold)
                .bind(&message)
                .bind(now)
                .bind(now)
                .bind(now)
                .execute(&self.db)
                .await?;
                self.deliver(
                    "open",
                    &id,
                    node_id,
                    &label,
                    kind,
                    severity,
                    bucket,
                    value,
                    lvl.threshold,
                    &message,
                )
                .await;
            }
            Action::Escalate(bucket) | Action::Renotify(bucket) => {
                let id = open_id.clone().unwrap_or_default();
                let escalated = matches!(action, Action::Escalate(_));
                sqlx::query(
                    "UPDATE ops_alerts SET bucket = ?, severity = ?, value = ?, message = ?,
                        updated_at = ?, last_notified_at = ? WHERE id = ?",
                )
                .bind(bucket as i64)
                .bind(severity)
                .bind(value)
                .bind(&message)
                .bind(now)
                .bind(now)
                .bind(&id)
                .execute(&self.db)
                .await?;
                let status = if escalated { "escalated" } else { "reminder" };
                self.deliver(
                    status,
                    &id,
                    node_id,
                    &label,
                    kind,
                    severity,
                    bucket,
                    value,
                    lvl.threshold,
                    &message,
                )
                .await;
            }
            Action::Resolve => {
                let id = open_id.clone().unwrap_or_default();
                sqlx::query(
                    "UPDATE ops_alerts SET status = 'resolved', resolved_at = ?, updated_at = ?,
                        value = ? WHERE id = ?",
                )
                .bind(now)
                .bind(now)
                .bind(value)
                .bind(&id)
                .execute(&self.db)
                .await?;
                self.deliver(
                    "resolved",
                    &id,
                    node_id,
                    &label,
                    kind,
                    "info",
                    0,
                    value,
                    lvl.threshold,
                    &message,
                )
                .await;
            }
        }
        Ok(action)
    }

    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        &self,
        status: &str,
        id: &str,
        node_id: &str,
        label: &str,
        kind: &str,
        severity: &str,
        bucket: u32,
        value: f64,
        threshold: f64,
        message: &str,
    ) {
        self.events.publish(
            "ops.alert",
            json!({ "alertId": id, "nodeId": node_id, "kind": kind, "status": status }),
        );

        let kind_ui = match (status, severity) {
            ("resolved", _) => "success",
            (_, "critical") => "error",
            _ => "warning",
        };
        let recipients = self.recipients(node_id).await;
        notifications::create_for_users(
            &self.db,
            &self.events,
            recipients,
            NewNotification::new(
                "alerts",
                "Ops Alerts",
                kind_ui,
                title_for(kind, status == "resolved"),
            )
            .body(message.to_string())
            .action("fleet", None),
        )
        .await;

        if let Some(url) = self.webhook_url.clone() {
            let payload = json!({
                "type": "ops.alert",
                "status": status,
                "alertId": id,
                "nodeId": node_id,
                "nodeLabel": label,
                "kind": kind,
                "severity": severity,
                "bucket": bucket,
                "value": value,
                "threshold": threshold,
                "message": message,
                "ts": now_ms(),
            });
            tokio::task::spawn_blocking(move || {
                let body = payload.to_string();
                let res = ureq::post(&url)
                    .header("Content-Type", "application/json")
                    .config()
                    .timeout_global(Some(Duration::from_secs(10)))
                    .build()
                    .send(&body);
                if let Err(e) = res {
                    tracing::warn!(error = %e, "alert webhook delivery failed");
                }
            });
        }
    }

    /// Open or resolve a hub-level alert (e.g. `audit_chain` or `audit_anchor`).
    pub async fn report_hub_alert(
        &self,
        kind: &str,
        active: bool,
        severity: &str,
        message: &str,
    ) -> AppResult<()> {
        let now = now_ms();
        let existing: Option<(String, String)> = sqlx::query_as(
            "SELECT id, message FROM ops_alerts WHERE node_id = 'hub' AND kind = ? AND status = 'open'",
        )
        .bind(kind)
        .fetch_optional(&self.db)
        .await?;

        if active {
            if let Some((id, prev_msg)) = existing {
                if prev_msg != message {
                    sqlx::query("UPDATE ops_alerts SET message = ?, severity = ?, updated_at = ? WHERE id = ?")
                        .bind(message)
                        .bind(severity)
                        .bind(now)
                        .bind(&id)
                        .execute(&self.db)
                        .await?;
                }
            } else {
                let id = format!("alrt_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
                sqlx::query(
                    "INSERT INTO ops_alerts
                     (id, node_id, kind, severity, bucket, value, threshold, message, status, created_at, updated_at, last_notified_at)
                     VALUES (?, 'hub', ?, ?, 1, 1, 0, ?, 'open', ?, ?, ?)",
                )
                .bind(&id)
                .bind(kind)
                .bind(severity)
                .bind(message)
                .bind(now)
                .bind(now)
                .bind(now)
                .execute(&self.db)
                .await?;
                self.deliver(
                    "open", &id, "hub", "Hub", kind, severity, 1, 1.0, 0.0, message,
                )
                .await;
            }
        } else if let Some((id, _)) = existing {
            sqlx::query(
                "UPDATE ops_alerts SET status = 'resolved', resolved_at = ?, updated_at = ? WHERE id = ?",
            )
            .bind(now)
            .bind(now)
            .bind(&id)
            .execute(&self.db)
            .await?;
            self.deliver(
                "resolved", &id, "hub", "Hub", kind, "info", 0, 0.0, 0.0, message,
            )
            .await;
        }
        Ok(())
    }

    async fn recipients(&self, node_id: &str) -> Vec<i64> {
        let rows = sqlx::query("SELECT id, role FROM users WHERE active = 1")
            .fetch_all(&self.db)
            .await
            .unwrap_or_default();
        let mut out = Vec::new();
        for r in rows {
            let uid: i64 = r.get("id");
            let is_admin = r.get::<String, _>("role") == "admin";
            if is_admin
                || evaluate_node_permission(&self.db, uid, false, node_id, OpsPerm::Run)
                    .await
                    .map(|d| d.allowed)
                    .unwrap_or(false)
            {
                out.push(uid);
            }
        }
        out
    }
}

pub async fn list_alerts(
    db: &SqlitePool,
    status: Option<&str>,
    limit: i64,
) -> AppResult<Vec<AlertRecord>> {
    let rows = sqlx::query(
        "SELECT a.*, n.label AS node_label FROM ops_alerts a
         LEFT JOIN nodes n ON n.id = a.node_id
         WHERE (? IS NULL OR a.status = ?)
         ORDER BY a.created_at DESC LIMIT ?",
    )
    .bind(status)
    .bind(status)
    .bind(limit.clamp(1, 500))
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(|r| AlertRecord {
            id: r.get("id"),
            node_id: r.get("node_id"),
            node_label: r.get("node_label"),
            kind: r.get("kind"),
            severity: r.get("severity"),
            bucket: r.get("bucket"),
            value: r.get("value"),
            threshold: r.get("threshold"),
            message: r.get("message"),
            status: r.get("status"),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
            resolved_at: r.get("resolved_at"),
            acked_by: r.get("acked_by"),
            acked_at: r.get("acked_at"),
        })
        .collect())
}

pub async fn acknowledge(db: &SqlitePool, alert_id: &str, user_id: i64) -> AppResult<()> {
    let res = sqlx::query(
        "UPDATE ops_alerts SET acked_by = ?, acked_at = ?, updated_at = ?
         WHERE id = ? AND acked_at IS NULL",
    )
    .bind(user_id)
    .bind(now_ms())
    .bind(now_ms())
    .bind(alert_id)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM ops_alerts WHERE id = ?")
            .bind(alert_id)
            .fetch_optional(db)
            .await?;
        if exists.is_none() {
            return Err(AppError::NotFound("alert not found"));
        }
    }
    Ok(())
}

/// Background evaluation loop: heartbeat-based offline detection plus periodic read-tool sampling.
pub fn spawn_poller(
    engine: AlertEngine,
    hub_keys: std::sync::Arc<HubKeys>,
    registry: NodeRegistry,
) {
    tokio::spawn(async move {
        loop {
            let cfg = load_config(&engine.db).await;
            let wait = cfg.global.poll_secs.clamp(15.0, 3600.0);
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            if let Err(e) = poll_once(&engine, &hub_keys, &registry).await {
                tracing::warn!(error = %e, "alert poll failed");
            }
        }
    });
}

pub async fn poll_once(
    engine: &AlertEngine,
    hub_keys: &HubKeys,
    registry: &NodeRegistry,
) -> AppResult<()> {
    let rows = sqlx::query(
        "SELECT id, supported_tools, last_seen_at, created_at FROM nodes WHERE status = 'enrolled'",
    )
    .fetch_all(&engine.db)
    .await?;
    for r in rows {
        let node_id: String = r.get("id");
        if registry.is_online(&node_id).await {
            engine.ingest(&node_id, "offline", 0.0).await?;
            let supported: Option<String> = r.get("supported_tools");
            let supported: Option<Vec<String>> =
                supported.and_then(|s| serde_json::from_str(&s).ok());
            for tool in ["node_overview", "disk_usage", "failed_units"] {
                if supported
                    .as_ref()
                    .is_some_and(|v| !v.iter().any(|t| t == tool))
                {
                    continue;
                }
                // Failures (tool not allowed, timeout) are expected on some nodes: skip silently.
                let _ = execute_signed_envelope(
                    &engine.db,
                    hub_keys,
                    registry,
                    &node_id,
                    tool,
                    json!({}),
                    None,
                    Duration::from_secs(15),
                )
                .await;
            }
        } else {
            let last: Option<i64> = r.get("last_seen_at");
            let since = last.unwrap_or_else(|| r.get("created_at"));
            let secs = ((now_ms() - since).max(0) as f64) / 1000.0;
            engine.ingest(&node_id, "offline", secs).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th() -> Thresholds {
        Thresholds::default()
    }

    #[test]
    fn level_buckets_and_recovery_margin() {
        let t = th();
        assert_eq!(level("disk", 80.0, &t).unwrap().bucket, 0);
        assert_eq!(level("disk", 85.0, &t).unwrap().bucket, 1);
        assert_eq!(level("disk", 90.0, &t).unwrap().bucket, 2);
        assert_eq!(level("disk", 97.0, &t).unwrap().bucket, 3);
        // Inside the hysteresis zone: not breaching, not recovered.
        let l = level("disk", 82.0, &t).unwrap();
        assert!(l.bucket == 0 && !l.recovered);
        assert!(level("disk", 79.0, &t).unwrap().recovered);
        assert_eq!(level("failed_units", 0.0, &t).unwrap().bucket, 0);
        assert!(level("failed_units", 0.0, &t).unwrap().recovered);
        assert_eq!(level("failed_units", 1.0, &t).unwrap().bucket, 1);
        assert_eq!(level("failed_units", 5.0, &t).unwrap().bucket, 3);
        assert_eq!(level("load", 2.6, &t).unwrap().bucket, 2);
        assert!(level("nonsense", 1.0, &t).is_none());
    }

    #[test]
    fn decide_fire_escalate_cooldown_and_resolve() {
        let cd = 3_600_000;
        let l1 = level("disk", 86.0, &th()).unwrap();
        let l2 = level("disk", 93.0, &th()).unwrap();
        let ok = level("disk", 50.0, &th()).unwrap();
        let mid = level("disk", 82.0, &th()).unwrap();
        assert_eq!(decide(None, l1, 0, cd), Action::Fire(1));
        assert_eq!(decide(None, ok, 0, cd), Action::None);
        let open = OpenState {
            bucket: 1,
            last_notified_ms: 0,
        };
        // Same bucket inside cooldown: silent. After cooldown: reminder.
        assert_eq!(decide(Some(open), l1, 1000, cd), Action::None);
        assert_eq!(decide(Some(open), l1, cd + 1, cd), Action::Renotify(1));
        // Higher bucket escalates immediately, ignoring cooldown.
        assert_eq!(decide(Some(open), l2, 1000, cd), Action::Escalate(2));
        // Hysteresis zone keeps it open; clear value resolves.
        assert_eq!(decide(Some(open), mid, cd * 5, cd), Action::None);
        assert_eq!(decide(Some(open), ok, 1000, cd), Action::Resolve);
    }

    #[test]
    fn config_overrides_and_validation() {
        let mut cfg = AlertConfig::default();
        cfg.nodes.insert(
            "node_a".into(),
            NodeOverride {
                disk_percent: Some(95.0),
                ..Default::default()
            },
        );
        assert_eq!(cfg.for_node("node_a").disk_percent, 95.0);
        assert_eq!(cfg.for_node("node_b").disk_percent, 85.0);
        assert!(cfg.validate().is_ok());
        cfg.global.disk_percent = 0.0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn readings_skip_failed_or_missing_data() {
        let mk = |ok: bool, data: Option<Value>| ActionResultPayload {
            action_id: "a".into(),
            ok,
            exit_code: Some(0),
            stdout: None,
            stderr: None,
            data,
            error: None,
            duration_ms: None,
        };
        let r = readings_from_result(
            "node_overview",
            &mk(
                true,
                Some(json!({"memTotalKb": 1000, "memAvailableKb": 100, "load1": 4.0, "cores": 2})),
            ),
        );
        assert_eq!(r.len(), 2);
        assert!((r[0].1 - 90.0).abs() < 1e-9);
        assert!((r[1].1 - 2.0).abs() < 1e-9);
        assert!(readings_from_result("node_overview", &mk(false, None)).is_empty());
        assert!(
            readings_from_result("node_overview", &mk(true, Some(json!({"uptime": "1"}))))
                .is_empty()
        );
        assert_eq!(
            readings_from_result("disk_usage", &mk(true, Some(json!({"maxUsedPercent": 91})))),
            vec![("disk", 91.0)]
        );
        assert!(readings_from_result("service_status", &mk(true, Some(json!({})))).is_empty());
    }

    #[tokio::test]
    async fn engine_persists_fires_escalates_resolves_and_notifies() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("alerts.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', 'x', 'admin', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO nodes (id, label, status, created_at) VALUES ('n1', 'web-01', 'enrolled', 1)")
            .execute(&pool)
            .await
            .unwrap();
        let engine = AlertEngine::new(pool.clone(), EventBus::new(), None);

        assert_eq!(
            engine.ingest("n1", "disk", 50.0).await.unwrap(),
            Action::None
        );
        assert_eq!(
            engine.ingest("n1", "disk", 88.0).await.unwrap(),
            Action::Fire(1)
        );
        assert_eq!(
            engine.ingest("n1", "disk", 88.0).await.unwrap(),
            Action::None
        );
        assert_eq!(
            engine.ingest("n1", "disk", 96.0).await.unwrap(),
            Action::Escalate(3)
        );
        assert_eq!(
            engine.ingest("n1", "disk", 40.0).await.unwrap(),
            Action::Resolve
        );

        let all = list_alerts(&pool, None, 50).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, "resolved");
        assert_eq!(all[0].node_label.as_deref(), Some("web-01"));

        // fire, escalate, resolve => 3 in-app notifications for the admin
        assert_eq!(notifications::unread_count(&pool, 1).await.unwrap(), 3);

        acknowledge(&pool, &all[0].id, 1).await.unwrap();
        let after = list_alerts(&pool, Some("resolved"), 50).await.unwrap();
        assert_eq!(after[0].acked_by, Some(1));
        assert!(acknowledge(&pool, "alr_missing", 1).await.is_err());
    }
}
