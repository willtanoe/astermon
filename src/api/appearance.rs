//! Appearance API: per-user theme and built-in wallpaper preferences.
//!
//! All routes are mounted in the protected router (authentication + CSRF
//! middleware).

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};

use crate::{
    appearance,
    audit::{self, AuditLog},
    auth::{AuthUser, ClientIp},
    error::AppResult,
    state::AppState,
};

/// Notify the user's other sessions (and their own open tabs) that appearance
/// changed. The originating session id lets a preview dialog distinguish its own
/// save from an external change.
fn publish_appearance_changed(
    state: &AppState,
    user: &AuthUser,
    reason: &str,
    appearance: Option<&appearance::AppearanceDto>,
) {
    let data = serde_json::json!({
        "reason": reason,
        "originSessionId": user.session_id,
        "appearance": appearance,
    });
    state
        .events
        .publish_user("appearance.changed", user.id, data);
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/appearance",
            get(get_appearance).put(update_appearance),
        )
        .route("/api/appearance/reset", post(reset_appearance))
}

/// GET /api/appearance
pub async fn get_appearance(
    State(state): State<AppState>,
    user: AuthUser,
) -> AppResult<Json<appearance::AppearanceDto>> {
    Ok(Json(appearance::get(&state.db, user.id).await?))
}

/// PUT /api/appearance
pub async fn update_appearance(
    State(state): State<AppState>,
    user: AuthUser,
    ip: ClientIp,
    Json(body): Json<appearance::UpdateAppearanceRequest>,
) -> AppResult<Json<appearance::AppearanceDto>> {
    let updated = appearance::update(&state.db, &user, body).await?;
    publish_appearance_changed(&state, &user, "update", Some(&updated));
    audit::record_with_events(
        &state.db,
        &state.events,
        AuditLog::new("appearance.update")
            .actor(&user)
            .object("appearance", user.id.to_string())
            .success()
            .detail(format!(
                "theme={} wallpaper={} widgets={} pins={}",
                updated.theme,
                updated.wallpaper.kind,
                updated.widgets.len(),
                updated.taskbar_pins.join(",")
            ))
            .ip(ip.as_string()),
    )
    .await;
    Ok(Json(updated))
}

/// POST /api/appearance/reset — reset the wallpaper, keep the theme.
pub async fn reset_appearance(
    State(state): State<AppState>,
    user: AuthUser,
    ip: ClientIp,
) -> AppResult<Json<appearance::AppearanceDto>> {
    let updated = appearance::reset(&state.db, &user).await?;
    publish_appearance_changed(&state, &user, "reset", Some(&updated));
    audit::record_with_events(
        &state.db,
        &state.events,
        AuditLog::new("appearance.reset")
            .actor(&user)
            .object("appearance", user.id.to_string())
            .success()
            .detail("wallpaper reset to default")
            .ip(ip.as_string()),
    )
    .await;
    Ok(Json(updated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::Role,
        config::{Config, FileConfig},
        state::AppState,
    };
    use axum::{
        body::Body,
        http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode},
        Extension,
    };
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    fn test_config(dir: &std::path::Path) -> Config {
        Config::from_parts(
            None,
            FileConfig {
                data_dir: Some(dir.join("data")),
                monitor_interval_secs: Some(300),
                ..Default::default()
            },
            |_| None,
        )
        .expect("test config")
    }

    fn auth_user(id: i64, username: &str, role: Role) -> AuthUser {
        AuthUser {
            id,
            username: username.to_string(),
            display_name: username.to_string(),
            role,
            session_id: "test".into(),
            quota_bytes: 0,
            must_change_password: false,
        }
    }

    async fn state_with_users(role: Role) -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(test_config(dir.path())).await.unwrap();
        for (id, username, user_role) in [
            (1_i64, "alice", role.as_str()),
            (2, "bob", "user"),
            (3, "admin2", "admin"),
        ] {
            sqlx::query(
                "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
                 VALUES (?, ?, 'x', ?, 1, 1)",
            )
            .bind(id)
            .bind(username)
            .bind(user_role)
            .execute(&state.db)
            .await
            .unwrap();
        }
        (dir, state)
    }

    fn json_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers
    }

    async fn request(
        app: &Router,
        method: Method,
        uri: &str,
        headers: HeaderMap,
        body: Body,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in headers.iter() {
            builder = builder.header(name, value);
        }
        let response = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, headers, bytes.to_vec())
    }

    async fn json_call(
        app: &Router,
        method: Method,
        uri: &str,
        value: Value,
    ) -> (StatusCode, Value) {
        let (status, _, bytes) = request(
            app,
            method,
            uri,
            json_headers(),
            Body::from(value.to_string()),
        )
        .await;
        let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, parsed)
    }

    async fn app_for(state: &AppState, user: AuthUser) -> Router {
        routes().layer(Extension(user)).with_state(state.clone())
    }

    #[tokio::test]
    async fn defaults_roundtrip_and_validation() {
        let (_dir, state) = state_with_users(Role::User).await;
        let alice = auth_user(1, "alice", Role::User);
        let app = app_for(&state, alice.clone()).await;

        let (status, body) = json_call(&app, Method::GET, "/api/appearance", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["theme"], "light");
        assert_eq!(body["wallpaper"]["kind"], "builtin");
        assert_eq!(body["wallpaper"]["builtinId"], "alpine-dawn");
        assert_eq!(body["wallpaper"]["uploadId"], Value::Null);
        assert_eq!(body["wallpaper"]["color"], "#1B2430");
        assert_eq!(body["wallpaper"]["fit"], "cover");
        assert_eq!(body["wallpaper"]["position"], "center");
        assert_eq!(body["wallpaper"]["overlay"], 20);
        assert_eq!(body["uploads"], json!([]));
        // Desktop defaults: no widgets chosen yet, the three standard pins.
        assert_eq!(body["widgetsCustomized"], false);
        assert_eq!(
            body["taskbarPins"],
            json!(["monitor", "controlpanel"])
        );
        assert_eq!(body["limits"]["maxBytes"], appearance::MAX_UPLOAD_BYTES);
        assert_eq!(
            body["limits"]["maxUploads"],
            appearance::MAX_UPLOADS_PER_USER
        );

        let (status, body) = json_call(
            &app,
            Method::PUT,
            "/api/appearance",
            json!({
                "theme": "dark",
                "wallpaper": {
                    "kind": "builtin",
                    "builtinId": "forest-mist",
                    "uploadId": null,
                    "color": "#0a0b0c",
                    "fit": "contain",
                    "position": "bottom-right",
                    "overlay": 35
                }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["theme"], "dark");
        assert_eq!(body["wallpaper"]["builtinId"], "forest-mist");
        assert_eq!(body["wallpaper"]["color"], "#0A0B0C");
        assert_eq!(body["wallpaper"]["fit"], "contain");
        assert_eq!(body["wallpaper"]["position"], "bottom-right");
        assert_eq!(body["wallpaper"]["overlay"], 35);

        // Pins are the account's own, in its order.
        let (status, body) = json_call(
            &app,
            Method::PUT,
            "/api/appearance",
            json!({"taskbarPins": ["logs", "monitor"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["taskbarPins"], json!(["logs", "monitor"]));

        // Persisted across requests.
        let (status, body) = json_call(&app, Method::GET, "/api/appearance", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["theme"], "dark");
        assert_eq!(body["wallpaper"]["builtinId"], "forest-mist");
        assert_eq!(body["taskbarPins"], json!(["logs", "monitor"]));

        // Invalid payloads are rejected with our JSON error shape.
        for payload in [
            json!({"theme": "neon"}),
            json!({"wallpaper": {"kind": "sticker"}}),
            json!({"wallpaper": {"builtinId": "unknown-wallpaper"}}),
            json!({"wallpaper": {"fit": "stretch"}}),
            json!({"wallpaper": {"position": "middle"}}),
            json!({"wallpaper": {"color": "blue"}}),
            json!({"wallpaper": {"overlay": 61}}),
            json!({"wallpaper": {"overlay": -1}}),
            json!({"wallpaper": {"kind": "upload"}}),
            json!({"taskbarPins": ["weather"]}),
            json!({"taskbarPins": ["monitor", "monitor"]}),
        ] {
            let (status, body) = json_call(&app, Method::PUT, "/api/appearance", payload).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "payload should be rejected: {body}"
            );
            assert!(body["error"]["message"].is_string());
        }

        // Reset keeps the theme but restores wallpaper defaults.
        let (status, _body) = json_call(
            &app,
            Method::PUT,
            "/api/appearance",
            json!({"theme": "system"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, bytes) = request(
            &app,
            Method::POST,
            "/api/appearance/reset",
            json_headers(),
            Body::from("{}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["theme"], "system");
        assert_eq!(body["wallpaper"]["kind"], "builtin");
        assert_eq!(body["wallpaper"]["builtinId"], "alpine-dawn");

        // Mutations were audited.
        let actions: Vec<String> =
            sqlx::query_scalar("SELECT action FROM audit_logs WHERE user_id = 1 ORDER BY id")
                .fetch_all(&state.db)
                .await
                .unwrap();
        assert!(actions.iter().any(|action| action == "appearance.update"));
        assert!(actions.iter().any(|action| action == "appearance.reset"));
    }

    #[tokio::test]
    async fn display_crop_persists_validates_and_resets() {
        let (_tmp, state) = state_with_users(Role::User).await;
        let app = app_for(&state, auth_user(1, "alice", Role::User)).await;

        let (status, body) = json_call(
            &app,
            Method::PUT,
            "/api/appearance",
            json!({
                "wallpaper": { "cropX": 22.5, "cropY": 78.25, "cropZoom": 1.65 }
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "body: {body}");
        assert_eq!(body["wallpaper"]["cropX"], 22.5);
        assert_eq!(body["wallpaper"]["cropY"], 78.25);
        assert_eq!(body["wallpaper"]["cropZoom"], 1.65);

        let (status, _) = json_call(
            &app,
            Method::PUT,
            "/api/appearance",
            json!({ "wallpaper": { "cropZoom": 9.0 } }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _, bytes) = request(
            &app,
            Method::POST,
            "/api/appearance/reset",
            HeaderMap::new(),
            Body::empty(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["wallpaper"]["cropX"], 50.0);
        assert_eq!(body["wallpaper"]["cropY"], 50.0);
        assert_eq!(body["wallpaper"]["cropZoom"], 1.0);
    }
}
