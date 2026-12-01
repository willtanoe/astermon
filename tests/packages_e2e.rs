//! Verify that Package Center and apphost HTTP routes are unregistered in the
//! slim hub while the underlying modules remain available for unit tests.

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use serde_json::{json, Value};
use tower::ServiceExt;

use astermon::{
    api,
    auth::Role,
    config::{Config, FileConfig},
    state::AppState,
    users,
};

#[tokio::test]
async fn packages_and_apphost_routes_are_unregistered() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cfg = Config::from_parts(
        None,
        FileConfig {
            data_dir: Some(dir.path().join("data")),
            public_url: Some("https://astermon.test".into()),
            secure_cookies: Some(false),
            setup_token_required: Some(false),
            packages_check_interval_minutes: Some(0),
            ..Default::default()
        },
        |_| None,
    )
    .expect("test config");
    cfg.ensure_dirs().expect("dirs");
    let state = AppState::new(cfg).await.expect("state");
    users::create(
        &state.db,
        &state.config,
        "admin",
        "Admin-Password-123!",
        Role::Admin,
        None,
        None,
    )
    .await
    .expect("admin");
    let app = api::router(state);

    let login_req = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"username": "admin", "password": "Admin-Password-123!"}).to_string(),
        ))
        .unwrap();
    let login_res = app.clone().oneshot(login_req).await.unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);
    let cookie = login_res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or("").trim().to_string())
        .find(|s| !s.is_empty())
        .expect("session cookie");

    for path in [
        "/api/packages",
        "/api/appfiles",
        "/api/appweb/key/index.html",
    ] {
        let req = Request::builder()
            .method("GET")
            .uri(path)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            res.status(),
            StatusCode::NOT_FOUND,
            "{path} should be unregistered"
        );
    }
    let _ = Value::Null;
}
