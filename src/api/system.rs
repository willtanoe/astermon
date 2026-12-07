//! System information, component health and public bootstrap endpoints.

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;
use std::sync::OnceLock;
use tokio::sync::Mutex;

use crate::{
    auth::{self, AdminUser, AuthUser, ClientIp},
    db,
    error::AppResult,
    state::AppState,
};

pub fn protected_routes() -> Router<AppState> {
    Router::new()
        .route("/api/hub/health", get(hub_health))
        .route("/api/system/info", get(system_info))
        .route("/api/system/components", get(components))
        .route("/api/system/summary", get(system_summary))
        .route("/api/system/updates", get(system_updates))
        .route("/api/system/security", get(get_security).put(put_security))
}

/// GET /api/hub/health — Hub process & control-plane health only (no host OS metrics).
async fn hub_health(State(state): State<AppState>, _user: AuthUser) -> AppResult<Json<Value>> {
    let db_ok = sqlx::query("SELECT 1").fetch_one(&state.db).await.is_ok();
    let db_path = state.config.db_path();
    let db_size_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    let wal_path = std::path::PathBuf::from(format!("{}-wal", db_path.display()));
    let wal_size_bytes = std::fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    let uptime_secs = ((db::now_ms().saturating_sub(state.started_at)) / 1000).max(0) as u64;
    let sse_client_count = state.events.subscriber_count();
    let rollups_paused = crate::ops::rollups::should_pause_rollup_writes(&state.config.data_dir);

    let llm_cfg = state.run_engine.get_llm_config().await;
    let sidecar_configured = !llm_cfg.api_key.trim().is_empty();
    let opencode_bin = crate::ops::sidecar::resolve_opencode_bin();
    let sidecar_reachable = sidecar_configured && opencode_bin.is_some();

    let mut issues = Vec::new();
    if !db_ok {
        issues.push("SQLite database check failed".to_string());
    }
    if rollups_paused {
        issues.push("Metric rollup writes paused (free disk below 500 MiB)".to_string());
    }
    if sidecar_configured && opencode_bin.is_none() {
        issues.push("LLM sidecar binary (opencode) not found".to_string());
    }

    let status = if issues.is_empty() { "ok" } else { "degraded" };

    Ok(Json(json!({
        "status": status,
        "version": crate::VERSION,
        "commit": crate::GIT_SHA,
        "uptimeSecs": uptime_secs,
        "dbOk": db_ok,
        "dbSizeBytes": db_size_bytes,
        "walSizeBytes": wal_size_bytes,
        "rollupsPaused": rollups_paused,
        "retentionDays": state.config.metrics_retention_days,
        "sseClientCount": sse_client_count,
        "sidecar": {
            "configured": sidecar_configured,
            "reachable": sidecar_reachable,
            "model": llm_cfg.default_model,
            "lastError": if sidecar_configured && opencode_bin.is_none() {
                Some("opencode binary not found")
            } else {
                None
            },
        },
        "issues": issues,
    })))
}

/// GET /healthz — minimal liveness probe for reverse proxies/monitoring.
pub async fn healthz(State(state): State<AppState>) -> Response {
    let db_ok = sqlx::query("SELECT 1").fetch_one(&state.db).await.is_ok();
    let mut response = if db_ok {
        (axum::http::StatusCode::OK, "ok").into_response()
    } else {
        (axum::http::StatusCode::SERVICE_UNAVAILABLE, "degraded").into_response()
    };
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub product: &'static str,
    pub description: &'static str,
    pub version: &'static str,
    pub setup_required: bool,
    pub setup_token_required: bool,
    pub registration_enabled: bool,
    /// True when the request carries a valid session cookie, so the SPA can go
    /// straight to the desktop instead of probing a protected endpoint (which
    /// would log a spurious 401 in the browser console).
    pub authenticated: bool,
    pub session_ttl_hours: i64,
    pub server_time: i64,
}

/// GET /api/bootstrap — unauthenticated metadata needed by the login screen.
pub async fn bootstrap(State(state): State<AppState>, headers: HeaderMap) -> Json<Bootstrap> {
    let authenticated =
        match crate::auth::cookie_value(&headers, crate::auth::session::SESSION_COOKIE) {
            Some(token) => {
                crate::auth::session::validate(&state.db, &token, state.config.session_ttl_hours)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
            }
            None => false,
        };
    Json(Bootstrap {
        product: crate::NAME,
        description: crate::DESCRIPTION,
        version: crate::VERSION,
        setup_required: !db::has_admin(&state.db).await,
        setup_token_required: state.config.setup_token_required,
        registration_enabled: false,
        authenticated,
        session_ttl_hours: state.config.session_ttl_hours,
        server_time: db::now_ms(),
    })
}

fn read_trimmed(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn hostname() -> String {
    let h = read_trimmed("/proc/sys/kernel/hostname");
    if h.is_empty() {
        "unknown".to_string()
    } else {
        h
    }
}

fn os_pretty_name() -> String {
    let text = read_trimmed("/etc/os-release");
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("PRETTY_NAME=") {
            return rest.trim_matches('"').to_string();
        }
    }
    "Linux".to_string()
}

fn meminfo() -> (u64, u64) {
    let text = read_trimmed("/proc/meminfo");
    let mut total = 0u64;
    let mut available = 0u64;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("MemTotal:") {
            total = v
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse::<u64>()
                .unwrap_or(0)
                * 1024;
        } else if let Some(v) = line.strip_prefix("MemAvailable:") {
            available = v
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse::<u64>()
                .unwrap_or(0)
                * 1024;
        }
    }
    (total, available)
}

fn uptime_secs() -> u64 {
    read_trimmed("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v as u64)
        .unwrap_or(0)
}

/// Filesystem usage of the storage directory.
fn disk_usage(path: &std::path::Path) -> Value {
    match sysinfo::Disks::new_with_refreshed_list() {
        Ok(disks) => {
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let mut best: Option<&sysinfo::Disk> = None;
            for disk in &disks {
                let mount = disk.mount_point();
                if canonical.starts_with(mount) {
                    match best {
                        Some(current)
                            if mount.as_os_str().len()
                                <= current.mount_point().as_os_str().len() => {}
                        _ => best = Some(disk),
                    }
                }
            }
            match best {
                Some(disk) => json!({
                    "available": true,
                    "mountPoint": disk.mount_point().display().to_string(),
                    "filesystem": disk.name().to_string_lossy(),
                    "totalBytes": disk.total_space(),
                    "availableBytes": disk.available_space(),
                    "usedBytes": disk.total_space().saturating_sub(disk.available_space()),
                    "kind": format!("{:?}", disk.kind()),
                    "removable": disk.is_removable(),
                }),
                None => json!({
                    "available": false,
                    "reason": "no filesystem matched the storage directory"
                }),
            }
        }
        Err(e) => json!({"available": false, "reason": format!("cannot read disks: {e}")}),
    }
}

fn db_file_size(path: &std::path::Path) -> Value {
    let main = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let wal = std::fs::metadata(format!("{}-wal", path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    json!({"mainBytes": main, "walBytes": wal, "totalBytes": main + wal})
}

/// GET /api/system/info
pub async fn system_info(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> AppResult<Json<Value>> {
    let (mem_total, mem_available) = meminfo();
    let users_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    let admin_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'admin' AND active = 1")
            .fetch_one(&state.db)
            .await?;
    let db_size = db_file_size(&state.config.db_path());
    let app_dirs: i64 = std::fs::read_dir(state.config.apps_dir())
        .map(|d| d.count() as i64)
        .unwrap_or(0);

    Ok(Json(json!({
        "product": crate::NAME,
        "description": crate::DESCRIPTION,
        "version": crate::VERSION,
        "host": {
            "hostname": hostname(),
            "os": os_pretty_name(),
            "kernel": read_trimmed("/proc/sys/kernel/osrelease"),
            "arch": std::env::consts::ARCH,
            "cpuCount": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            "memoryTotalBytes": mem_total,
            "memoryAvailableBytes": mem_available,
            "uptimeSecs": uptime_secs(),
        },
        "server": {
            "bind": state.config.bind.to_string(),
            "publicUrl": state.config.public_url,
            "dataDir": state.config.data_dir.display().to_string(),
            "configFile": state.config.loaded_from.as_ref().map(|p| p.display().to_string()),
            "sessionTtlHours": state.config.session_ttl_hours,
            "monitorIntervalSecs": state.config.monitor_interval_secs,
            "secureCookies": state.config.secure_cookies,
            "trustedProxies": state.config.trusted_proxies.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
            "startedAt": state.started_at,
        },
        "dataDisk": disk_usage(&state.config.data_dir),
        "counts": {
            "users": users_count,
            "admins": admin_count,
            "managedApps": app_dirs,
        },
        "database": db_size,
        "dataDisk": disk_usage(&state.config.data_dir),
        "serverTime": db::now_ms(),
    })))
}

/// GET /api/system/components — health of internal components.
/// Administrators see filesystem paths, DB ping details and global running jobs;
/// regular accounts see component health statuses and only their own running jobs.
pub async fn components(State(state): State<AppState>, user: AuthUser) -> AppResult<Json<Value>> {
    let is_admin = user.is_admin();
    let db_ok = sqlx::query("SELECT 1").fetch_one(&state.db).await.is_ok();
    let db_latency_ms = {
        let start = std::time::Instant::now();
        let _ = sqlx::query("SELECT 1").fetch_one(&state.db).await;
        start.elapsed().as_millis() as u64
    };
    let data_ok = state.config.data_dir.is_dir();
    let monitor = if is_admin {
        state.monitor.latest()
    } else {
        None
    };
    let monitor_fresh = state.monitor.is_fresh();
    let jobs_running: i64 = if is_admin {
        sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE status = 'running'")
            .fetch_one(&state.db)
            .await
            .unwrap_or(0)
    } else {
        sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE status = 'running' AND user_id = ?")
            .bind(user.id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0)
    };

    let data_detail = if is_admin {
        state.config.data_dir.display().to_string()
    } else if data_ok {
        "available".to_string()
    } else {
        "unavailable".to_string()
    };

    Ok(Json(json!({
        "components": [
            {"id": "database", "name": "Database", "status": if db_ok { "ok" } else { "error" },
             "detail": if is_admin { format!("SQLite, {db_latency_ms} ms ping") } else if db_ok { "healthy".to_string() } else { "unavailable".to_string() }},
            {"id": "data", "name": "Data directory", "status": if data_ok { "ok" } else { "error" },
             "detail": data_detail},
            {"id": "monitor", "name": "Resource monitor", "status": if monitor_fresh { "ok" } else { "warning" },
             "detail": if monitor_fresh { "sampling".to_string() } else { "no recent samples".to_string() },
             "latest": monitor},
        ],
        "jobsRunning": jobs_running,
        "serverTime": db::now_ms(),
    })))
}

/// GET /api/system/summary — safe basic system summary for any signed-in user
/// (Control Panel → Components read-only view). Never exposes server paths,
/// bind/proxy config, user/admin counts or database file sizes.
pub async fn system_summary(
    State(state): State<AppState>,
    _user: AuthUser,
) -> AppResult<Json<Value>> {
    Ok(Json(json!({
        "product": crate::NAME,
        "description": crate::DESCRIPTION,
        "version": crate::VERSION,
        "host": {
            "os": os_pretty_name(),
            "arch": std::env::consts::ARCH,
            "cpuCount": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            "uptimeSecs": uptime_secs(),
        },
        "server": {
            "startedAt": state.started_at,
        },
        "dataDisk": disk_usage(&state.config.data_dir),
        "serverTime": db::now_ms(),
    })))
}

/// Helper for row decoding in other modules.
pub fn row_i64(row: &sqlx::sqlite::SqliteRow, col: &str) -> i64 {
    row.get::<i64, _>(col)
}

#[derive(Debug, Deserialize)]
struct UpdatesQuery {
    #[serde(default)]
    refresh: Option<u8>,
    #[serde(default)]
    check: Option<u8>,
}

type UpdateCache = Mutex<Option<(i64, Result<crate::update::Release, String>)>>;
static UPDATE_CACHE: OnceLock<UpdateCache> = OnceLock::new();

async fn system_updates(_user: AuthUser, Query(q): Query<UpdatesQuery>) -> AppResult<Json<Value>> {
    let should_check = q.check.unwrap_or(1) != 0;
    let force_refresh = q.refresh.unwrap_or(0) != 0;
    let now = db::now_ms();
    let mut latest: Option<crate::update::Release> = None;
    let mut check_error: Option<String> = None;

    if should_check {
        let cache = UPDATE_CACHE.get_or_init(|| Mutex::new(None));
        let cached = if !force_refresh {
            let guard = cache.lock().await;
            guard
                .as_ref()
                .filter(|(ts, _)| now.saturating_sub(*ts) < 15 * 60 * 1000)
                .map(|(_, r)| r.clone())
        } else {
            None
        };
        let res = match cached {
            Some(r) => r,
            None => {
                let r = tokio::task::spawn_blocking(crate::update::latest_release_blocking)
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                let mut guard = cache.lock().await;
                *guard = Some((now, r.clone()));
                r
            }
        };
        match res {
            Ok(rel) => latest = Some(rel),
            Err(err) => check_error = Some(err),
        }
    }

    let update_available = latest
        .as_ref()
        .map(|r| crate::update::is_newer(&r.version, crate::VERSION))
        .unwrap_or(false);

    Ok(Json(json!({
        "currentVersion": crate::VERSION,
        "commit": crate::GIT_SHA,
        "updateAvailable": update_available,
        "latest": latest,
        "checkError": check_error,
        "upgradeDocs": "To upgrade manually, pull the latest release and run scripts/redeploy-hub.sh (or cargo build --release && systemctl restart astermon-hub). UI-triggered upgrades are disabled.",
    })))
}

async fn get_security(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    ClientIp(client_ip): ClientIp,
) -> AppResult<Json<Value>> {
    let settings = auth::hardening::load(&state.db).await;
    let audit_status = crate::ops::audit::load_scheduled_status(&state.db).await;
    let audit_ok = match &audit_status {
        Some(s) => s.result.valid && !s.anchor_stale,
        None => crate::ops::audit::verify_audit_chain(&state.db)
            .await
            .map(|r| r.valid)
            .unwrap_or(false),
    };
    let llm_key_set = !state
        .run_engine
        .get_llm_config()
        .await
        .api_key
        .trim()
        .is_empty();
    let active_sessions: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sessions WHERE revoked_at IS NULL AND expires_at > ?",
    )
    .bind(db::now_ms())
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    let total_nodes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM nodes WHERE revoked_at IS NULL")
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);

    let checks = vec![
        json!({
            "id": "csrf",
            "label": "CSRF token & origin checks on mutating routes",
            "ok": true,
            "detail": "Always enforced",
        }),
        json!({
            "id": "secureCookies",
            "label": "Secure cookies (HTTPS)",
            "ok": state.config.secure_cookies,
            "detail": if state.config.secure_cookies { "Enabled" } else { "Disabled (plain HTTP mode)" },
        }),
        json!({
            "id": "auditChain",
            "label": "Ops audit hash chain verified",
            "ok": audit_ok,
            "detail": if audit_ok { "Chain intact" } else { "Broken chain or stale anchor" },
        }),
        json!({
            "id": "ipAllowlist",
            "label": "Admin/API IP allowlist",
            "ok": !settings.ip_allowlist.is_empty(),
            "detail": if settings.ip_allowlist.is_empty() {
                "Open to all IPs (configure CIDRs below to restrict)".to_string()
            } else {
                format!("{} CIDR rule(s) active", settings.ip_allowlist.len())
            },
        }),
        json!({
            "id": "idleTimeout",
            "label": "Session idle timeout",
            "ok": settings.session_idle_timeout_mins > 0,
            "detail": if settings.session_idle_timeout_mins > 0 {
                format!("{} minutes", settings.session_idle_timeout_mins)
            } else {
                format!("Uses session TTL ({}h)", state.config.session_ttl_hours)
            },
        }),
        json!({
            "id": "llmKey",
            "label": "LLM gateway API key configured",
            "ok": llm_key_set,
            "detail": if llm_key_set { "Set in llm.env" } else { "Not set" },
        }),
    ];

    Ok(Json(json!({
        "settings": settings,
        "clientIp": client_ip.to_string(),
        "activeSessions": active_sessions,
        "enrolledNodes": total_nodes,
        "checks": checks,
    })))
}

async fn put_security(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    ClientIp(client_ip): ClientIp,
    Json(body): Json<auth::hardening::SecuritySettings>,
) -> AppResult<Json<Value>> {
    let saved = auth::hardening::save(&state.db, body, Some(client_ip)).await?;
    Ok(Json(json!({ "settings": saved })))
}
