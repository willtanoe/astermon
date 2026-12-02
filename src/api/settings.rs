//! Control-panel settings (admin), jobs and SSE endpoints.

use axum::{extract::State, routing::get, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    audit::{self, AuditLog},
    auth::AdminUser,
    db,
    error::{AppError, AppResult},
    state::AppState,
};

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/settings", get(get_settings).patch(update_settings))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDto {
    pub site_name: String,
    pub login_message: String,
    pub audit_retention_days: i64,
    pub agent_enabled: bool,
    pub config: Value,
}

async fn read_setting(pool: &sqlx::SqlitePool, key: &str, default: &str) -> String {
    db::get_setting(pool, key)
        .await
        .unwrap_or_else(|| default.to_string())
}

/// GET /api/settings
pub async fn get_settings(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> AppResult<Json<SettingsDto>> {
    let site_name = read_setting(&state.db, "siteName", crate::NAME).await;
    let login_message = read_setting(&state.db, "loginMessage", "").await;
    let audit_retention_days = read_setting(&state.db, "auditRetentionDays", "90")
        .await
        .parse()
        .unwrap_or(90);
    let agent_enabled = crate::access::app_installed(&state.db, "agent").await;

    Ok(Json(SettingsDto {
        site_name,
        login_message,
        audit_retention_days,
        agent_enabled,
        config: json!({
            "bind": state.config.bind.to_string(),
            "publicUrl": state.config.public_url,
            "dataDir": state.config.data_dir.display().to_string(),
            "sessionTtlHours": state.config.session_ttl_hours,
            "monitorIntervalSecs": state.config.monitor_interval_secs,
            "secureCookies": state.config.secure_cookies,
            "registrationEnabled": false,
            "readOnly": ["bind", "dataDir", "sessionTtlHours",
                         "monitorIntervalSecs"],
        }),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    pub site_name: Option<String>,
    pub login_message: Option<String>,
    pub audit_retention_days: Option<i64>,
    pub agent_enabled: Option<bool>,
}

/// PATCH /api/settings
pub async fn update_settings(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(body): Json<UpdateSettingsRequest>,
) -> AppResult<Json<SettingsDto>> {
    let mut changed: Vec<&str> = Vec::new();
    if let Some(name) = body.site_name {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(AppError::bad_request("site name must be 1-64 characters"));
        }
        db::set_setting(&state.db, "siteName", name).await?;
        changed.push("siteName");
    }
    if let Some(msg) = body.login_message {
        if msg.chars().count() > 200 {
            return Err(AppError::bad_request(
                "login message must be at most 200 characters",
            ));
        }
        db::set_setting(&state.db, "loginMessage", msg.trim()).await?;
        changed.push("loginMessage");
    }
    if let Some(days) = body.audit_retention_days {
        if !(1..=3650).contains(&days) {
            return Err(AppError::bad_request(
                "audit retention must be between 1 and 3650 days",
            ));
        }
        db::set_setting(&state.db, "auditRetentionDays", &days.to_string()).await?;
        changed.push("auditRetentionDays");
    }
    if let Some(enabled) = body.agent_enabled {
        if crate::access::set_app_installed(&state.db, "agent", enabled).await? {
            changed.push("agentEnabled");
            let reason = if enabled {
                "app_installed"
            } else {
                "app_uninstalled"
            };
            state.events.publish(
                "access.changed",
                json!({ "appId": "agent", "reason": reason }),
            );
        }
    }
    state
        .events
        .publish_admin("settings.changed", json!({"keys": changed}));
    audit::record_with_events(
        &state.db,
        &state.events,
        AuditLog::new("settings.update")
            .actor(&admin.0)
            .object("settings", changed.join(","))
            .success(),
    )
    .await;
    get_settings(State(state), admin).await
}
