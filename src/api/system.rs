//! System information, component health and public bootstrap endpoints.

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::Row;

use crate::{
    audit::{self, AuditLog},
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

/// GET /api/hub/health - Hub process & control-plane health only (no host OS metrics).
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
    force: Option<u8>,
    #[serde(default)]
    check: Option<u8>,
}

const HUB_RELEASE_CACHE_TTL_MS: i64 = 6 * 60 * 60 * 1000;
const HUB_RELEASE_MANUAL_COOLDOWN_MS: i64 = 60 * 1000;
const HUB_RELEASE_BACKOFF_BASE_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Default)]
struct HubReleaseCacheRow {
    latest_version: Option<String>,
    release_url: Option<String>,
    last_successful_check_at: Option<i64>,
    last_attempt_at: Option<i64>,
    last_error: Option<String>,
    consecutive_failures: i64,
    next_allowed_at: Option<i64>,
}

fn release_backoff_ms(consecutive_failures: i64) -> i64 {
    let exp = consecutive_failures.saturating_sub(1).clamp(0, 10) as u32;
    HUB_RELEASE_BACKOFF_BASE_MS
        .saturating_mul(1_i64.checked_shl(exp).unwrap_or(i64::MAX))
        .min(HUB_RELEASE_CACHE_TTL_MS)
}

async fn load_hub_release_cache(db: &sqlx::SqlitePool) -> HubReleaseCacheRow {
    let row = sqlx::query(
        "SELECT latest_version, release_url, last_successful_check_at, last_attempt_at, last_error, consecutive_failures, next_allowed_at FROM hub_release_cache WHERE id = 1",
    )
    .fetch_optional(db)
    .await
    .ok()
    .flatten();

    match row {
        Some(r) => HubReleaseCacheRow {
            latest_version: r.try_get("latest_version").ok().flatten(),
            release_url: r.try_get("release_url").ok().flatten(),
            last_successful_check_at: r.try_get("last_successful_check_at").ok().flatten(),
            last_attempt_at: r.try_get("last_attempt_at").ok().flatten(),
            last_error: r.try_get("last_error").ok().flatten(),
            consecutive_failures: r.try_get("consecutive_failures").unwrap_or(0),
            next_allowed_at: r.try_get("next_allowed_at").ok().flatten(),
        },
        None => HubReleaseCacheRow::default(),
    }
}

async fn save_hub_release_cache(db: &sqlx::SqlitePool, row: &HubReleaseCacheRow) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO hub_release_cache (id, latest_version, release_url, last_successful_check_at, last_attempt_at, last_error, consecutive_failures, next_allowed_at)
         VALUES (1, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
           latest_version = excluded.latest_version,
           release_url = excluded.release_url,
           last_successful_check_at = excluded.last_successful_check_at,
           last_attempt_at = excluded.last_attempt_at,
           last_error = excluded.last_error,
           consecutive_failures = excluded.consecutive_failures,
           next_allowed_at = excluded.next_allowed_at",
    )
    .bind(&row.latest_version)
    .bind(&row.release_url)
    .bind(row.last_successful_check_at)
    .bind(row.last_attempt_at)
    .bind(&row.last_error)
    .bind(row.consecutive_failures)
    .bind(row.next_allowed_at)
    .execute(db)
    .await?;
    Ok(())
}

fn build_updates_payload(row: &HubReleaseCacheRow, current_version: &str) -> Value {
    let update_available = row
        .latest_version
        .as_deref()
        .map(|v| crate::update::is_newer(v, current_version))
        .unwrap_or(false);

    let status = if row.last_error.is_some() {
        "check_failed"
    } else if row.latest_version.is_none() {
        "never_checked"
    } else if update_available {
        "update_available"
    } else {
        "up_to_date"
    };

    let latest = row.latest_version.as_ref().map(|v| {
        json!({
            "version": v,
            "tag": format!("v{v}"),
            "url": row.release_url.clone().unwrap_or_else(|| format!("https://github.com/willtanoe/astermon/releases/tag/v{v}")),
        })
    });

    json!({
        "currentVersion": current_version,
        "commit": crate::GIT_SHA,
        "status": status,
        "updateAvailable": update_available,
        "latest": latest,
        "checkError": row.last_error,
        "lastSuccessfulCheckAt": row.last_successful_check_at,
        "lastAttemptAt": row.last_attempt_at,
        "nextAllowedAt": row.next_allowed_at,
        "consecutiveFailures": row.consecutive_failures,
        "upgradeDocs": "Download install.sh and SHA256SUMS from the release, verify checksums, run sh install.sh --dry-run, then sudo sh install.sh. Use /usr/local/bin/astermon-hub for CLI commands.",
    })
}

async fn resolve_system_updates<F>(
    state: &AppState,
    q: &UpdatesQuery,
    now: i64,
    fetcher: F,
) -> AppResult<Response>
where
    F: FnOnce() -> Result<crate::update::Release, String> + Send + 'static,
{
    let manual_check =
        q.refresh.unwrap_or(0) != 0 || q.force.unwrap_or(0) != 0 || q.check == Some(1);
    let auto_check = q.check.unwrap_or(1) != 0;
    let mut row = load_hub_release_cache(&state.db).await;

    if manual_check {
        if let Some(last_attempt) = row.last_attempt_at {
            let elapsed = now.saturating_sub(last_attempt);
            if elapsed < HUB_RELEASE_MANUAL_COOLDOWN_MS {
                let wait_secs = ((HUB_RELEASE_MANUAL_COOLDOWN_MS - elapsed + 999) / 1000).max(1);
                let mut payload = build_updates_payload(&row, crate::VERSION);
                payload["rateLimited"] = json!(true);
                payload["retryAfterSecs"] = json!(wait_secs);
                payload["error"] = json!(format!(
                    "Manual release check is rate-limited; try again in {wait_secs}s."
                ));
                return Ok((
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::RETRY_AFTER, wait_secs.to_string())],
                    Json(payload),
                )
                    .into_response());
            }
        }
    }

    let due_for_auto = auto_check
        && state.config.release_check_enabled
        && row.next_allowed_at.map(|t| now >= t).unwrap_or(true)
        && row
            .last_successful_check_at
            .map(|ts| now.saturating_sub(ts) >= HUB_RELEASE_CACHE_TTL_MS)
            .unwrap_or(true);

    if manual_check || due_for_auto {
        let res = tokio::task::spawn_blocking(fetcher)
            .await
            .unwrap_or_else(|e| Err(format!("release check task failed: {e}")));
        row.last_attempt_at = Some(now);
        match res {
            Ok(rel) => {
                row.latest_version = Some(rel.version);
                row.release_url = Some(rel.url);
                row.last_successful_check_at = Some(now);
                row.last_error = None;
                row.consecutive_failures = 0;
                row.next_allowed_at = Some(now + HUB_RELEASE_CACHE_TTL_MS);
            }
            Err(err) => {
                row.consecutive_failures = row.consecutive_failures.saturating_add(1);
                row.last_error = Some(err);
                row.next_allowed_at = Some(now + release_backoff_ms(row.consecutive_failures));
            }
        }
        save_hub_release_cache(&state.db, &row).await?;
    }

    Ok(Json(build_updates_payload(&row, crate::VERSION)).into_response())
}

async fn system_updates(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<UpdatesQuery>,
) -> AppResult<Response> {
    resolve_system_updates(
        &state,
        &q,
        db::now_ms(),
        crate::update::latest_release_blocking,
    )
    .await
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
    AdminUser(admin): AdminUser,
    ClientIp(client_ip): ClientIp,
    Json(body): Json<auth::hardening::SecuritySettings>,
) -> AppResult<Json<Value>> {
    let saved = auth::hardening::save(&state.db, body, Some(client_ip)).await?;
    audit::record_with_events(
        &state.db,
        &state.events,
        AuditLog::new("security.settings_update")
            .actor(&admin)
            .detail(format!(
                "ipAllowlist={} loginLockoutThreshold={} maxSessionsPerUser={} sessionIdleTimeoutMins={}",
                saved.ip_allowlist.len(),
                saved.login_lockout_threshold,
                saved.max_sessions_per_user,
                saved.session_idle_timeout_mins
            ))
            .success(),
    )
    .await;
    Ok(Json(json!({ "settings": saved })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn test_config(dir: &std::path::Path) -> Config {
        let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
        cfg.data_dir = dir.to_path_buf();
        cfg.release_check_enabled = true;
        cfg
    }

    async fn body_json(response: axum::response::Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn rel(version: &str) -> crate::update::Release {
        crate::update::Release {
            version: version.to_string(),
            name: format!("Astermon {version}"),
            url: format!("https://github.com/willtanoe/astermon/releases/tag/v{version}"),
            published_at: String::new(),
            notes: String::new(),
        }
    }

    #[tokio::test]
    async fn release_check_states_cache_backoff_and_manual_rate_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = test_config(dir.path());
        cfg.release_check_enabled = true;
        let state = AppState::new(cfg).await.unwrap();

        let t0: i64 = 1_700_000_000_000;
        let calls = Arc::new(AtomicUsize::new(0));

        // 1. check=0 on fresh DB -> never_checked
        let q_no = UpdatesQuery {
            refresh: None,
            force: None,
            check: Some(0),
        };
        let resp = resolve_system_updates(&state, &q_no, t0, || unreachable!())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let j = body_json(resp).await;
        assert_eq!(j["status"], "never_checked");
        assert!(j["lastSuccessfulCheckAt"].is_null());

        // 2. Auto check -> up_to_date (same version) and cached for 6h
        let q_auto = UpdatesQuery {
            refresh: None,
            force: None,
            check: None,
        };
        let calls_c = calls.clone();
        let resp = resolve_system_updates(&state, &q_auto, t0, move || {
            calls_c.fetch_add(1, Ordering::SeqCst);
            Ok(rel(crate::VERSION))
        })
        .await
        .unwrap();
        let j = body_json(resp).await;
        assert_eq!(j["status"], "up_to_date");
        assert_eq!(j["lastSuccessfulCheckAt"], t0);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 1 hour later (< 6h TTL): auto check uses DB cache without calling fetcher
        let calls_c = calls.clone();
        let resp = resolve_system_updates(&state, &q_auto, t0 + 3_600_000, move || {
            calls_c.fetch_add(1, Ordering::SeqCst);
            Ok(rel("99.0.0"))
        })
        .await
        .unwrap();
        let j = body_json(resp).await;
        assert_eq!(j["status"], "up_to_date");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 3. Manual check within 60s of t0 -> 429 rate limited
        let q_manual = UpdatesQuery {
            refresh: Some(1),
            force: None,
            check: None,
        };
        let resp = resolve_system_updates(&state, &q_manual, t0 + 10_000, || unreachable!())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        let j = body_json(resp).await;
        assert_eq!(j["rateLimited"], true);

        // 4. Manual check after cooldown returning newer version -> update_available
        let resp = resolve_system_updates(&state, &q_manual, t0 + 70_000, || Ok(rel("99.0.0")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let j = body_json(resp).await;
        assert_eq!(j["status"], "update_available");
        assert_eq!(j["updateAvailable"], true);
        assert_eq!(j["latest"]["version"], "99.0.0");

        // 5. Failed check -> check_failed with plain reason, backoff, and preserved lastSuccessfulCheckAt
        let resp = resolve_system_updates(&state, &q_manual, t0 + 140_000, || {
            Err("release server rate-limited the check (HTTP 403)".to_string())
        })
        .await
        .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let j = body_json(resp).await;
        assert_eq!(j["status"], "check_failed");
        assert_eq!(
            j["checkError"],
            "release server rate-limited the check (HTTP 403)"
        );
        assert_eq!(j["lastSuccessfulCheckAt"], t0 + 70_000);
        assert_eq!(j["consecutiveFailures"], 1);
        assert_eq!(
            j["nextAllowedAt"],
            t0 + 140_000 + HUB_RELEASE_BACKOFF_BASE_MS
        );
    }

    #[tokio::test]
    async fn put_security_writes_audit_entry() {
        use crate::auth::Role;
        use std::net::IpAddr;

        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(test_config(dir.path())).await.unwrap();
        let now = crate::db::now_ms();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at) VALUES (1, 'admin', 'x', 'admin', ?, ?)",
        )
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await
        .unwrap();
        let admin = AuthUser {
            id: 1,
            username: "admin".into(),
            display_name: "admin".into(),
            role: Role::Admin,
            session_id: "test".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        let body = auth::hardening::SecuritySettings {
            session_idle_timeout_mins: 30,
            max_sessions_per_user: 2,
            login_lockout_threshold: 6,
            ip_allowlist: Vec::new(),
        };
        let ip: IpAddr = "10.0.0.5".parse().unwrap();
        let _response = put_security(
            State(state.clone()),
            AdminUser(admin),
            ClientIp(ip),
            Json(body),
        )
        .await
        .unwrap();

        let action: Option<String> = sqlx::query_scalar(
            "SELECT action FROM audit_logs WHERE action = 'security.settings_update' ORDER BY id DESC LIMIT 1",
        )
        .fetch_optional(&state.db)
        .await
        .unwrap();
        assert_eq!(action.as_deref(), Some("security.settings_update"));

        // The audit detail must never carry the allowlist CIDRs themselves, only
        // the count of entries, so the audit trail cannot become a copy of the
        // policy. The connecting client IP is a connection attribute recorded in
        // its own column, not part of the settings detail.
        let detail: String = sqlx::query_scalar(
            "SELECT detail FROM audit_logs WHERE action = 'security.settings_update' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&state.db)
        .await
        .unwrap();
        assert_eq!(
            detail,
            "ipAllowlist=0 loginLockoutThreshold=6 maxSessionsPerUser=2 sessionIdleTimeoutMins=30"
        );
        assert!(!detail.contains("10.0.0.5"));
    }
}
