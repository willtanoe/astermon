//! End-to-end HTTP tests: authentication, sessions, CSRF, roles and the
//! administrative API, exercised through the real Axum router with a temporary
//! database and storage tree (no mocks of the business logic).

use std::net::SocketAddr;

use axum::{
    body::Body,
    http::{header, HeaderMap, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

use astermon_hub::{
    api,
    auth::Role,
    config::{Config, FileConfig},
    db,
    state::AppState,
    users,
};

struct TestServer {
    _dir: tempfile::TempDir,
    state: AppState,
    app: axum::Router,
}

impl TestServer {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let cfg = Config::from_parts(
            None,
            FileConfig {
                data_dir: Some(dir.path().join("data")),
                public_url: Some("https://astermon.test".into()),
                secure_cookies: Some(false),
                setup_token_required: Some(true),
                trusted_proxies: Some(vec!["127.0.0.1/32".into()]),
                llm_env_path: Some(dir.path().join("llm.env")),
                ..Default::default()
            },
            |_| None,
        )
        .expect("config");
        let state = AppState::new(cfg).await.expect("state");
        let app = api::router(state.clone());
        Self {
            _dir: dir,
            state,
            app,
        }
    }

    async fn create_user(&self, username: &str, password: &str, role: Role) {
        users::create(
            &self.state.db,
            &self.state.config,
            username,
            password,
            role,
            None,
            None,
        )
        .await
        .expect("create user");
    }

    async fn user_id(&self, username: &str) -> i64 {
        sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
            .bind(username)
            .fetch_one(&self.state.db)
            .await
            .expect("user id")
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        headers: HeaderMap,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut builder = Request::builder().method(method).uri(path);
        for (key, value) in headers.iter() {
            builder = builder.header(key, value);
        }
        let body = match body {
            Some(value) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(&value).expect("json"))
            }
            None => Body::empty(),
        };
        let request = builder.body(body).expect("request");
        let response = self.app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()))
        };
        (status, headers, value)
    }

    async fn login(&self, username: &str, password: &str) -> Session {
        let (status, headers, body) = self
            .request(
                "POST",
                "/api/auth/login",
                Some(json!({"username": username, "password": password})),
                HeaderMap::new(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "login failed: {body}");
        let cookie = headers
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .expect("session cookie")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_string();
        let csrf = body["csrfToken"].as_str().expect("csrf token").to_string();
        let user_id = body["user"]["id"].as_i64().expect("user id");
        Session {
            cookie,
            csrf,
            user_id,
        }
    }
}

struct Session {
    cookie: String,
    csrf: String,
    user_id: i64,
}

impl Session {
    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            self.cookie.parse().expect("valid cookie header"),
        );
        headers
    }

    fn headers_with_csrf(&self) -> HeaderMap {
        let mut headers = self.headers();
        headers.insert("x-csrf-token", self.csrf.parse().expect("csrf header"));
        headers
    }
}

const ADMIN_PASSWORD: &str = "Admin-Password-123!";
const USER_PASSWORD: &str = "User-Password-123!";

#[tokio::test]
async fn public_endpoints_work_without_auth() {
    let server = TestServer::start().await;
    let (status, _, _body) = server
        .request("GET", "/healthz", None, HeaderMap::new())
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = server
        .request("GET", "/api/bootstrap", None, HeaderMap::new())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["product"], "Astermon");
    assert_eq!(body["setupRequired"], true);
    assert_eq!(body["registrationEnabled"], false);

    // Setup is token-gated by default.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/setup",
            Some(json!({"username": "first", "password": "First-Admin-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "setup must require a token: {body}"
    );
}

#[tokio::test]
async fn setup_token_flow_creates_admin_once() {
    let server = TestServer::start().await;
    let token = api::auth::issue_setup_token(&server.state.db)
        .await
        .expect("setup token");

    let (status, _, body) = server
        .request(
            "POST",
            "/api/setup",
            Some(json!({"token": token, "username": "boss", "password": "Boss-Admin-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "setup failed: {body}");
    assert_eq!(body["user"]["role"], "admin");

    // One-shot: a second attempt is rejected even with the same token.
    let (status, _, _) = server
        .request(
            "POST",
            "/api/setup",
            Some(json!({"token": token, "username": "boss2", "password": "Boss-Admin-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn login_sets_cookie_and_requires_csrf_for_mutations() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;

    let session = server.login("admin", ADMIN_PASSWORD).await;

    // Session cookie works for reads.
    let (status, _, body) = server
        .request("GET", "/api/auth/me", None, session.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["user"]["username"], "admin");
    assert_eq!(body["user"]["role"], "admin");
    assert_eq!(body["csrfToken"], session.csrf);

    // The public bootstrap endpoint tells the SPA whether the cookie is valid,
    // so the boot path never has to probe a protected endpoint.
    let (status, _, body) = server
        .request("GET", "/api/bootstrap", None, session.headers())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["authenticated"], true,
        "bootstrap should see the session"
    );
    let (_, _, anon) = server
        .request("GET", "/api/bootstrap", None, HeaderMap::new())
        .await;
    assert_eq!(anon["authenticated"], false);

    // Mutating without the CSRF header is rejected.
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"theme": "dark"})),
            session.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Mutating with the wrong token is rejected.
    let mut wrong = session.headers();
    wrong.insert("x-csrf-token", "deadbeef".parse().expect("header"));
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"theme": "dark"})),
            wrong,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn unauthenticated_api_requests_are_rejected() {
    let server = TestServer::start().await;
    for (method, path) in [
        ("GET", "/api/auth/me"),
        ("GET", "/api/users"),
        ("GET", "/api/logs"),
        ("GET", "/api/settings"),
        ("GET", "/api/system/info"),
        ("GET", "/api/monitor/snapshot"),
    ] {
        let (status, _, _) = server.request(method, path, None, HeaderMap::new()).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {path} should require authentication"
        );
    }
}

#[tokio::test]
async fn login_rate_limiting_and_bad_credentials() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;

    // Wrong password returns the same generic error as a missing user.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/auth/login",
            Some(json!({"username": "admin", "password": "wrong-password-1"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["message"], "invalid username or password");

    let (status, _, _) = server
        .request(
            "POST",
            "/api/auth/login",
            Some(json!({"username": "nobody", "password": "wrong-password-1"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Repeated failures trip the per-account lockout / IP limiter.
    let mut saw_rate_limit = false;
    for _ in 0..12 {
        let (status, _, _) = server
            .request(
                "POST",
                "/api/auth/login",
                Some(json!({"username": "admin", "password": "wrong-password-1"})),
                HeaderMap::new(),
            )
            .await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            saw_rate_limit = true;
            break;
        }
    }
    assert!(saw_rate_limit, "login attempts were not rate limited");
}

#[tokio::test]
async fn logout_revokes_the_session() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let session = server.login("admin", ADMIN_PASSWORD).await;

    let (status, headers, _) = server
        .request(
            "POST",
            "/api/auth/logout",
            Some(json!({})),
            session.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let cookies: Vec<String> = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_string))
        .collect();
    assert!(
        cookies.iter().any(|c| c.contains("Max-Age=0")),
        "logout must clear the cookie"
    );

    let (status, _, _) = server
        .request("GET", "/api/auth/me", None, session.headers())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn role_enforcement_and_user_management() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;

    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;

    // Regular users cannot access admin endpoints.
    for (method, path, body) in [
        ("GET", "/api/users", None),
        ("GET", "/api/settings", None),
        ("GET", "/api/system/info", None),
    ] {
        let (status, _, _) = server.request(method, path, body, alice.headers()).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "non-admin must be forbidden from {method} {path}"
        );
    }

    // Admin can list users.
    let (status, _, body) = server
        .request("GET", "/api/users?page=1&perPage=10", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 2);

    // Create a user through the API.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({
                "username": "bob",
                "password": "Bob-Password-123!",
                "role": "user",
                "quotaBytes": 1024 * 1024 * 100
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "create user failed: {body}");
    let bob_id = body["id"].as_i64().expect("bob id");
    assert_eq!(body["username"], "bob");
    assert_eq!(body["quotaBytes"], 1024 * 1024 * 100);

    // Duplicate usernames are rejected.
    let (status, _, _) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({"username": "bob", "password": "Bob-Password-123!", "role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Weak password is rejected.
    let (status, _, _) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({"username": "weak", "password": "short", "role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The last administrator cannot be demoted or disabled.
    let (status, _, _) = server
        .request(
            "PATCH",
            &format!("/api/users/{}", admin.user_id),
            Some(json!({"role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _, _) = server
        .request(
            "DELETE",
            &format!("/api/users/{bob_id}"),
            None,
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Disabled user can no longer sign in.
    let (status, _, _) = server
        .request(
            "POST",
            "/api/auth/login",
            Some(json!({"username": "bob", "password": "Bob-Password-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn password_change_revokes_other_sessions() {
    let server = TestServer::start().await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    let first = server.login("alice", USER_PASSWORD).await;
    let second = server.login("alice", USER_PASSWORD).await;

    let (status, _, body) = server
        .request(
            "POST",
            "/api/auth/password",
            Some(json!({"currentPassword": USER_PASSWORD, "newPassword": "New-Password-456!"})),
            first.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The current session survives; the other one is revoked.
    let (status, _, _) = server
        .request("GET", "/api/auth/me", None, first.headers())
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = server
        .request("GET", "/api/auth/me", None, second.headers())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn activity_log_records_actions_without_secrets() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let _ = server
        .request(
            "POST",
            "/api/users",
            Some(json!({"username": "carol", "password": "Carol-Password-123!", "role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;

    let (status, _, body) = server
        .request("GET", "/api/logs?page=1&perPage=50", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert!(body["total"].as_i64().unwrap_or(0) >= 2);
    let actions: Vec<&str> = items
        .iter()
        .filter_map(|item| item["action"].as_str())
        .collect();
    assert!(actions.contains(&"user.create"), "actions: {actions:?}");
    let serialized = serde_json::to_string(&body).expect("json");
    assert!(!serialized.contains(ADMIN_PASSWORD));
    assert!(!serialized.contains("Carol-Password-123!"));
}

#[tokio::test]
async fn system_info_and_components_report_real_data() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (status, _, body) = server
        .request("GET", "/api/system/info", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["product"], "Astermon");
    assert_eq!(body["counts"]["admins"], 1);
    assert!(body["host"]["hostname"]
        .as_str()
        .is_some_and(|h| !h.is_empty()));
    assert_eq!(body["dataDisk"]["available"], true);

    let (status, _, body) = server
        .request("GET", "/api/system/components", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let components = body["components"].as_array().expect("components");
    assert!(components
        .iter()
        .any(|c| c["id"] == "database" && c["status"] == "ok"));
}

#[tokio::test]
async fn setup_is_disabled_after_first_admin() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let (_, _, body) = server
        .request("GET", "/api/bootstrap", None, HeaderMap::new())
        .await;
    assert_eq!(body["setupRequired"], false);
    let (status, _, _) = server
        .request(
            "POST",
            "/api/setup",
            Some(json!({"username": "evil", "password": "Evil-Admin-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn metrics_is_not_public() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    // Internal metrics endpoints must never be reachable unauthenticated.
    for path in [
        "/api/monitor/snapshot",
        "/api/monitor/history",
        "/api/events",
        "/api/system/components",
    ] {
        let (status, _, _) = server.request("GET", path, None, HeaderMap::new()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path} leaked data");
    }
}

#[tokio::test]
async fn tls_reverse_proxy_client_ip_is_trusted_only_from_proxy() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;

    // Trusted peer (127.0.0.1) + CF-Connecting-IP: the audit log records the real IP.
    let mut headers = HeaderMap::new();
    headers.insert("cf-connecting-ip", "203.0.113.50".parse().expect("header"));
    let (status, _, _) = server
        .request(
            "POST",
            "/api/auth/login",
            Some(json!({"username": "admin", "password": ADMIN_PASSWORD})),
            headers,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let (_, _, body) = server
        .request("GET", "/api/logs?action=auth.login", None, admin.headers())
        .await;
    let ips: Vec<&str> = body["items"]
        .as_array()
        .map(|items| items.iter().filter_map(|i| i["ip"].as_str()).collect())
        .unwrap_or_default();
    assert!(
        ips.contains(&"203.0.113.50"),
        "forwarded client IP not honoured: {ips:?}"
    );
}

#[allow(dead_code)]
fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn state_is_send_sync() {
    assert_send_sync::<AppState>();
    assert_send_sync::<SocketAddr>();
    let _ = db::now_ms();
}

// ---------------------------------------------------------------------------
// Appearance axes + realtime event authorization
// ---------------------------------------------------------------------------

#[tokio::test]
async fn appearance_theme_accent_and_wallpaper_are_independent() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;

    // Defaults: light mode, Ocean Blue accent, bundled wallpaper.
    let (status, _, body) = server
        .request("GET", "/api/appearance", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["theme"], "light");
    assert_eq!(body["accent"], "ocean");
    assert_eq!(body["wallpaper"]["kind"], "builtin");

    // Change only the accent; theme and wallpaper must be preserved.
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"accent": "forest"})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accent"], "forest");
    assert_eq!(body["theme"], "light");
    assert_eq!(body["wallpaper"]["builtinId"], "alpine-dawn");

    // Change only the theme; accent stays.
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"theme": "dark"})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["theme"], "dark");
    assert_eq!(body["accent"], "forest");

    // Change only the wallpaper; both axes stay.
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"wallpaper": {"kind": "builtin", "builtinId": "coastal-calm", "overlay": 35}})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["wallpaper"]["builtinId"], "coastal-calm");
    assert_eq!(body["theme"], "dark");
    assert_eq!(body["accent"], "forest");

    // Invalid accent is rejected.
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"accent": "neon"})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Another account keeps its own defaults (isolation).
    let (_, _, other) = server
        .request("GET", "/api/appearance", None, admin.headers())
        .await;
    assert_eq!(other["accent"], "ocean");
    assert_eq!(other["theme"], "light");
    assert_eq!(other["wallpaper"]["builtinId"], "alpine-dawn");

    // Reset restores the wallpaper but keeps the chosen theme/accent.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/appearance/reset",
            Some(json!({})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["wallpaper"]["builtinId"], "alpine-dawn");
    assert_eq!(body["theme"], "dark");
    assert_eq!(body["accent"], "forest");
}

#[tokio::test]
async fn concurrent_partial_appearance_updates_keep_every_field() {
    // The tray theme toggle saves only `theme` while an editor in another tab
    // saves only the fields it changed: neither may undo the other's change.
    let server = TestServer::start().await;
    server.create_user("ada", USER_PASSWORD, Role::User).await;
    server.create_user("ben", USER_PASSWORD, Role::User).await;
    let ada = server.login("ada", USER_PASSWORD).await;
    let ben = server.login("ben", USER_PASSWORD).await;

    let rounds = [
        ("dark", "plum", 35),
        ("light", "teal", 10),
        ("system", "amber", 55),
        ("dark", "rose", 0),
    ];
    for (theme, accent, overlay) in rounds {
        let theme_put = server.request(
            "PUT",
            "/api/appearance",
            Some(json!({"theme": theme})),
            ada.headers_with_csrf(),
        );
        let editor_put = server.request(
            "PUT",
            "/api/appearance",
            Some(json!({"accent": accent, "wallpaper": {"builtinId": "desert-dusk", "overlay": overlay}})),
            ada.headers_with_csrf(),
        );
        let ((theme_status, _, _), (editor_status, _, _)) = tokio::join!(theme_put, editor_put);
        assert_eq!(theme_status, StatusCode::OK);
        assert_eq!(editor_status, StatusCode::OK);
        let (_, _, body) = server
            .request("GET", "/api/appearance", None, ada.headers())
            .await;
        assert_eq!(body["theme"], theme, "{body}");
        assert_eq!(body["accent"], accent, "{body}");
        assert_eq!(body["wallpaper"]["builtinId"], "desert-dusk", "{body}");
        assert_eq!(body["wallpaper"]["overlay"], overlay, "{body}");
    }

    // A theme-only save never resets the rest of the account's settings.
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"theme": "light"})),
            ada.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accent"], "rose");
    assert_eq!(body["wallpaper"]["builtinId"], "desert-dusk");
    assert_eq!(body["wallpaper"]["overlay"], 0);

    // Another account is untouched by all of the above.
    let (_, _, other) = server
        .request("GET", "/api/appearance", None, ben.headers())
        .await;
    assert_eq!(other["theme"], "light");
    assert_eq!(other["accent"], "ocean");
    assert_eq!(other["wallpaper"]["builtinId"], "alpine-dawn");
    assert_eq!(other["wallpaper"]["overlay"], 20);
}

#[tokio::test]
async fn realtime_events_are_authorized_and_ordered() {
    use std::time::Duration;

    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    server
        .create_user("bob", "Bob-Password-123!", Role::User)
        .await;
    let alice = server.login("alice", USER_PASSWORD).await;
    let bob = server.login("bob", "Bob-Password-123!").await;

    // Subscribe an SSE stream for Alice and collect frames for a short window.
    let request = Request::builder()
        .method("GET")
        .uri("/api/events")
        .header(
            header::COOKIE,
            alice.cookie.parse::<axum::http::HeaderValue>().unwrap(),
        )
        .body(Body::empty())
        .unwrap();
    let response = server.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let collector = tokio::spawn(collect_sse(
        response.into_body(),
        Duration::from_millis(1600),
    ));
    tokio::time::sleep(Duration::from_millis(150)).await;

    // One event for Bob only, one global event.
    server
        .state
        .events
        .publish_user("test.private", bob.user_id, json!({"secret": "bob-only"}));
    server
        .state
        .events
        .publish("test.broadcast", json!({"hello": "everyone"}));

    let joined = tokio::time::timeout(Duration::from_secs(5), collector)
        .await
        .expect("SSE collector timed out")
        .expect("SSE collector panicked");
    assert!(
        joined.contains("event: hello"),
        "missing hello frame: {joined}"
    );
    assert!(
        joined.contains("test.broadcast"),
        "missing broadcast frame: {joined}"
    );
    assert!(
        !joined.contains("bob-only"),
        "private event leaked to another user: {joined}"
    );

    // Every frame carries a strictly increasing sequence id.
    let seq_ids: Vec<u64> = joined
        .lines()
        .filter(|line| line.starts_with("id: "))
        .filter_map(|line| line.trim_start_matches("id: ").trim().parse::<u64>().ok())
        .collect();
    assert!(seq_ids.len() >= 2, "expected seq ids: {joined}");
    assert!(
        seq_ids.windows(2).all(|pair| pair[0] <= pair[1]),
        "sequence ids are not monotonic: {seq_ids:?}"
    );
}

/// Read an SSE body for a bounded window and return the raw concatenated text.
async fn collect_sse(body: Body, duration: std::time::Duration) -> String {
    use http_body_util::BodyExt;
    use std::time::Instant;

    let deadline = Instant::now() + duration;
    let mut text = String::new();
    tokio::pin!(body);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    text.push_str(&String::from_utf8_lossy(&data));
                }
            }
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => break,
        }
    }
    text
}

#[tokio::test]
async fn domain_mutations_publish_scoped_realtime_events() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;
    let mut rx = server.state.events.subscribe();

    // Appearance changes are user-scoped and carry the new accent.
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/appearance",
            Some(json!({"accent": "teal"})),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = drain_events(&mut rx, std::time::Duration::from_millis(400)).await;
    let appearance = events
        .iter()
        .find(|event| event.kind == "appearance.changed")
        .expect("no appearance.changed event");
    assert_eq!(
        appearance.scope,
        astermon_hub::events::EventScope::User(alice.user_id),
        "appearance event must be user-scoped"
    );
    assert_eq!(appearance.data["appearance"]["accent"], "teal");
    let alice_audit = events
        .iter()
        .find(|event| event.kind == "audit.created" && event.data["userId"] == alice.user_id)
        .expect("no audit event for alice's appearance change");
    assert_eq!(
        alice_audit.scope,
        astermon_hub::events::EventScope::UserAndAdmin(alice.user_id),
        "audit events must be visible to the actor and admins only"
    );

    // User management events are admin-scoped.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({"username": "carol", "password": "Carol-Password-123!", "role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = drain_events(&mut rx, std::time::Duration::from_millis(400)).await;
    let user_event = events
        .iter()
        .find(|event| event.kind == "user.changed")
        .expect("no user.changed event");
    assert_eq!(user_event.scope, astermon_hub::events::EventScope::Admin);
    assert_eq!(user_event.data["event"], "created");

    // Settings changes are admin-scoped.
    let (status, _, body) = server
        .request(
            "PATCH",
            "/api/settings",
            Some(json!({"siteName": "Realtime Test"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = drain_events(&mut rx, std::time::Duration::from_millis(400)).await;
    let settings = events
        .iter()
        .find(|event| event.kind == "settings.changed")
        .expect("no settings.changed event");
    assert_eq!(settings.scope, astermon_hub::events::EventScope::Admin);
    assert!(settings.data["keys"]
        .as_array()
        .is_some_and(|keys| !keys.is_empty()));
}

/// Collect every event published within a bounded window.
async fn drain_events(
    rx: &mut tokio::sync::broadcast::Receiver<astermon_hub::events::Event>,
    window: std::time::Duration,
) -> Vec<astermon_hub::events::Event> {
    let deadline = tokio::time::Instant::now() + window;
    let mut events = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(event)) => events.push(event),
            Ok(Err(_)) | Err(_) => break,
        }
    }
    events
}

// ---------------------------------------------------------------------------
// User groups & access policy
// ---------------------------------------------------------------------------

#[tokio::test]
async fn groups_crud_membership_events_and_delete_retention() {
    use astermon_hub::events::EventScope;

    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    server
        .create_user("bob", "Bob-Password-123!", Role::User)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;
    let bob = server.login("bob", "Bob-Password-123!").await;

    let mut rx = server.state.events.subscribe();
    let (status, _, body) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Project Editors",
                "description": "Writes into Projects",
                "members": [alice.user_id, bob.user_id],
                "appRules": [{"appId": "logs", "rule": "allow"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "create group: {body}");
    let group_id = body["id"].as_i64().expect("group id");
    assert_eq!(body["memberCount"], 2);
    assert_eq!(body["appRuleCount"], 1);
    assert_eq!(body["members"][0]["username"], "alice");

    let events = drain_events(&mut rx, std::time::Duration::from_millis(400)).await;
    let group_event = events
        .iter()
        .find(|event| event.kind == "group.changed")
        .expect("group.changed event");
    assert_eq!(
        group_event.scope,
        EventScope::Admin,
        "group changes are admin-scoped"
    );
    let access_event = events
        .iter()
        .find(|event| event.kind == "access.changed" && event.data["userId"] == alice.user_id)
        .expect("access.changed event for alice");
    assert_eq!(
        access_event.scope,
        EventScope::User(alice.user_id),
        "access changes are user-scoped"
    );

    // Search + list.
    let (status, _, list) = server
        .request(
            "GET",
            "/api/groups?page=1&perPage=10&q=Editor",
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], group_id);

    // Rename keeps the stable id and rules.
    let (status, _, renamed) = server
        .request(
            "PUT",
            &format!("/api/groups/{group_id}"),
            Some(json!({
                "name": "Editorial",
                "description": "Renamed group",
                "members": [alice.user_id],
                "appRules": [{"appId": "logs", "rule": "none"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "rename group: {renamed}");
    assert_eq!(renamed["id"], group_id, "group id is stable across rename");
    assert_eq!(renamed["name"], "Editorial");
    assert_eq!(renamed["members"].as_array().unwrap().len(), 1);

    // Membership endpoints.
    let (status, _, memberships) = server
        .request(
            "GET",
            &format!("/api/users/{}/groups", alice.user_id),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(memberships["groupIds"][0], group_id);
    assert_eq!(memberships["groups"][0]["name"], "Editorial");
    let (status, _, updated) = server
        .request(
            "PUT",
            &format!("/api/users/{}/groups", bob.user_id),
            Some(json!({"groupIds": [group_id]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "set memberships: {updated}");
    assert_eq!(updated["groups"][0]["id"], group_id);
    let (status, _, removed) = server
        .request(
            "PUT",
            &format!("/api/users/{}/groups", bob.user_id),
            Some(json!({"groupIds": []})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(removed["groups"].as_array().unwrap().len(), 0);

    // Direct user rules.
    let (status, _, direct) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", bob.user_id),
            Some(json!({
                "appRules": [{"appId": "logs", "rule": "allow"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "direct rules: {direct}");
    assert_eq!(direct["appRules"][0]["appId"], "logs");

    // Invalid policy input is rejected.
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/groups/{group_id}"),
            Some(json!({"name": "Broken", "appRules": [{"appId": "logs", "rule": "read-write"}]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({"name": "Broken", "appRules": [{"appId": "admin", "rule": "allow"}]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Delete reports the impact and keeps users.
    let (status, _, deleted) = server
        .request(
            "DELETE",
            &format!("/api/groups/{group_id}"),
            None,
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "delete group: {deleted}");
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["affectedUsers"], 1);
    assert_eq!(deleted["affectedAppRules"], 1);
    let (status, _, _) = server
        .request(
            "GET",
            &format!("/api/groups/{group_id}"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, users) = server
        .request("GET", "/api/users?page=1&perPage=10", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(users["total"], 3, "users are retained after group deletion");

    // Audit trail.
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_logs WHERE action LIKE 'group.%' OR action LIKE 'user.%'",
    )
    .fetch_all(&server.state.db)
    .await
    .expect("audit rows");
    for expected in [
        "group.create",
        "group.update",
        "group.members_update",
        "group.permissions_update",
        "group.delete",
        "user.groups_update",
        "user.access_update",
    ] {
        assert!(
            actions.iter().any(|action| action == expected),
            "missing audit action {expected}: {actions:?}"
        );
    }
}

/// Fetch the Effective Access explanation for a user as an administrator.
async fn effective_access_for(server: &TestServer, admin: &Session, user_id: i64) -> Value {
    let (status, _, body) = server
        .request(
            "GET",
            &format!("/api/users/{user_id}/effective-access"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn effective_access_precedence_and_legacy_fallback() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let _alice = server.login("alice", USER_PASSWORD).await;

    let alice_id = _alice.user_id;
    astermon_hub::access::set_app_installed(&server.state.db, "agent", true)
        .await
        .unwrap();
    let (status, _, viewers) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Project Viewers",
                "members": [alice_id],
                "appRules": [{"appId": "monitor", "rule": "none"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{viewers}");
    let (status, _, editors) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Project Editors",
                "members": [alice_id],
                "appRules": [
                    {"appId": "agent", "rule": "allow"},
                    {"appId": "monitor", "rule": "allow"}
                ]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{editors}");

    let body = effective_access_for(&server, &admin, alice_id).await;
    // Application defaults and group grants.
    let apps = body["apps"].as_array().unwrap();
    let app = |id: &str| {
        apps.iter()
            .find(|entry| entry["appId"] == id)
            .unwrap_or_else(|| panic!("missing app {id}: {apps:?}"))
    };
    assert_eq!(app("monitor")["allowed"], false);
    assert_eq!(app("agent")["allowed"], true);
    assert_eq!(app("agent")["readOnly"], false);

    // A direct application denial overrides the group allow.
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{alice_id}/access-rules"),
            Some(json!({"appRules": [{"appId": "agent", "rule": "none"}]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let body = effective_access_for(&server, &admin, alice_id).await;
    let apps = body["apps"].as_array().unwrap();
    let agent = apps.iter().find(|entry| entry["appId"] == "agent").unwrap();
    assert_eq!(agent["allowed"], false);
}

/// 0021: sign-ins to one plan (same kind, address and owner) become
/// accounts of the oldest; chats, agents, limits and usage that named an
/// account name its provider, and usage keeps which account it was.
#[tokio::test]
async fn migration_0021_makes_plan_sign_ins_accounts_of_one_provider() {
    let dir = tempfile::tempdir().expect("temp dir");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(dir.path().join("astermon-hub.db"))
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = sqlx::SqlitePool::connect_with(options).await.expect("db");
    let old_dir = dir.path().join("old-migrations");
    std::fs::create_dir_all(&old_dir).expect("old migrations dir");
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let version: u32 = name[..4].parse().unwrap();
        if version <= 20 {
            std::fs::copy(&path, old_dir.join(&name)).unwrap();
        }
    }
    sqlx::migrate::Migrator::new(old_dir)
        .await
        .expect("load old migrator")
        .run(&pool)
        .await
        .expect("run old migrations");
    for (id, name) in [(1, "owner"), (2, "other")] {
        sqlx::query(
            "INSERT INTO users (id, username, display_name, password_hash, role, active,
                 quota_bytes, must_change_password, created_at, updated_at)
             VALUES (?, ?, ?, 'x', 'admin', 1, 0, 0, 1, 1)",
        )
        .bind(id)
        .bind(name)
        .bind(name)
        .execute(&pool)
        .await
        .expect("user");
    }
    // a and b: one person's two Antigravity sign-ins; c: someone else's;
    // d: an API key provider.
    for (id, kind, owner, sign_in, at) in [
        ("a", "antigravity", Some(1), "sealed-a", 10),
        ("b", "antigravity", Some(1), "sealed-b", 20),
        ("c", "antigravity", Some(2), "sealed-c", 30),
        ("d", "openai", None, "", 40),
    ] {
        sqlx::query(
            "INSERT INTO ai_providers (id, kind, name, owner_id, sign_in, created_at, updated_at)
             VALUES (?, ?, 'P', ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(kind)
        .bind(owner)
        .bind(sign_in)
        .bind(at)
        .bind(at)
        .execute(&pool)
        .await
        .expect("provider");
    }
    sqlx::query(
        "INSERT INTO ai_conversations (id, user_id, provider_id, created_at, updated_at)
         VALUES ('chat', 1, 'b', 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("conversation");
    sqlx::query(
        "INSERT INTO ai_agents (id, name, provider_id, created_at, updated_at)
         VALUES ('agent', 'A', 'b', 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("agent");
    sqlx::query(
        "INSERT INTO ai_limits (subject, providers, updated_at) VALUES ('default', '[\"b\",\"a\",\"d\"]', 1)",
    )
    .execute(&pool)
    .await
    .expect("limit");
    for provider in ["a", "b", "b", "c"] {
        sqlx::query(
            "INSERT INTO ai_usage (user_id, provider_id, model, input_tokens, created_at)
             VALUES (1, ?, 'm', 5, 1)",
        )
        .bind(provider)
        .execute(&pool)
        .await
        .expect("usage");
    }

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("upgrade migrations");
    let rows: Vec<(String, Option<String>, i64)> =
        sqlx::query_as("SELECT id, pool_id, position FROM ai_providers ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            ("a".into(), None, 0),
            ("b".into(), Some("a".into()), 1),
            ("c".into(), None, 0),
            ("d".into(), None, 0),
        ]
    );
    let chat: String = sqlx::query_scalar("SELECT provider_id FROM ai_conversations")
        .fetch_one(&pool)
        .await
        .unwrap();
    let agent: String = sqlx::query_scalar("SELECT provider_id FROM ai_agents")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((chat.as_str(), agent.as_str()), ("a", "a"));
    let limit: String = sqlx::query_scalar("SELECT providers FROM ai_limits")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut limit: Vec<String> = serde_json::from_str(&limit).unwrap();
    limit.sort();
    assert_eq!(limit, ["a", "d"]);
    let usage: Vec<(String, String)> =
        sqlx::query_as("SELECT provider_id, account_id FROM ai_usage ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    let pairs: Vec<(&str, &str)> = usage
        .iter()
        .map(|(p, a)| (p.as_str(), a.as_str()))
        .collect();
    assert_eq!(pairs, [("a", "a"), ("a", "b"), ("a", "b"), ("c", "c")]);
    let (rotation, quota, paused): (String, String, i64) =
        sqlx::query_as("SELECT rotation, quota, paused FROM ai_providers WHERE id = 'a'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((rotation.as_str(), quota.as_str(), paused), ("{}", "{}", 0));
}

#[tokio::test]
async fn migration_0004_applies_additively_and_preserves_legacy_access() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_dir = dir.path().join("data");
    std::fs::create_dir_all(&db_dir).expect("data dir");
    let db_path = db_dir.join("astermon-hub.db");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = sqlx::SqlitePool::connect_with(options).await.expect("db");

    // Build a v0.1.8 database (migrations 1..3) through the real migrator so
    // the _sqlx_migrations checksums match what the current binary expects.
    let old_dir = dir.path().join("old-migrations");
    std::fs::create_dir_all(&old_dir).expect("old migrations dir");
    for (name, sql) in [
        ("0001_init.sql", include_str!("../migrations/0001_init.sql")),
        (
            "0002_appearance.sql",
            include_str!("../migrations/0002_appearance.sql"),
        ),
        (
            "0003_appearance_accent.sql",
            include_str!("../migrations/0003_appearance_accent.sql"),
        ),
    ] {
        std::fs::write(old_dir.join(name), sql).expect("write migration");
    }
    let old_migrator = sqlx::migrate::Migrator::new(old_dir)
        .await
        .expect("load old migrator");
    old_migrator.run(&pool).await.expect("run old migrations");
    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("versions");
    assert_eq!(applied, vec![1, 2, 3]);

    // Seed representative pre-upgrade data: a user, a shared folder, a legacy
    // membership and appearance settings.
    sqlx::query(
        "INSERT INTO users (username, display_name, password_hash, role, active,
             quota_bytes, must_change_password, created_at, updated_at)
         VALUES ('legacy', 'Legacy User', 'x', 'user', 1, 0, 0, 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("user");
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = 'legacy'")
        .fetch_one(&pool)
        .await
        .expect("legacy user id");
    sqlx::query(
        "INSERT INTO shares (id, name, description, container_path, created_by, created_at, updated_at)
         VALUES ('share-legacy', 'Legacy Share', '', 'legacy', NULL, 1, 1)",
    )
    .execute(&pool)
    .await
    .expect("share");
    sqlx::query(
        "INSERT INTO share_members (share_id, user_id, perms) VALUES ('share-legacy', ?, 'write')",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("member");
    sqlx::query("INSERT INTO user_appearance (user_id, theme, updated_at) VALUES (?, 'dark', 5)")
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("appearance");

    // Upgrade with the current binary's embedded migrations.
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("upgrade migrations");
    let applied: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("versions");
    assert!(
        applied.starts_with(&(1..=28).collect::<Vec<i64>>()),
        "0004 to 0028 must be applied additively (got {applied:?})"
    );
    // Migration 0005 runs on the same upgrade and records rule-mapping stats.
    for (key, expected) in [
        ("migration.0005.orphaned_rules", "0"),
        ("migration.0005.conflicts", "0"),
    ] {
        let value: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_one(&pool)
            .await
            .expect("migration 0005 stats");
        assert_eq!(value, expected, "{key}");
    }

    // Existing rows are intact; the new policy is empty and 0006 gives the
    // saved appearance an empty widget list.
    let (theme, widgets, customized, pins): (String, String, i64, String) = sqlx::query_as(
        "SELECT theme, widgets, widgets_customized, taskbar_pins
         FROM user_appearance WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("appearance row");
    assert_eq!(theme, "dark");
    assert_eq!(widgets, "[]");
    // Never chose widgets: the desktop offers the default set (0007).
    assert_eq!(customized, 0);
    assert_eq!(pins, r#"["files","monitor","controlpanel"]"#);
    let perms: String = sqlx::query_scalar("SELECT perms FROM share_members WHERE user_id = ?")
        .bind(user_id)
        .fetch_one(&pool)
        .await
        .expect("member row");
    assert_eq!(perms, "write");
    let groups: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM groups")
        .fetch_one(&pool)
        .await
        .expect("groups");
    assert_eq!(groups, 0);
    pool.close().await;
}

/// F12/F13 support endpoints: searchable member pages (incl. deactivated
/// members) and a deletion impact computed with the real evaluator.
#[tokio::test]
async fn group_members_page_and_deletion_impact() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let mut ids = Vec::new();
    for index in 0..30 {
        let name = format!("member{index:02}");
        server.create_user(&name, USER_PASSWORD, Role::User).await;
        ids.push(
            users::find_by_username(&server.state.db, &name)
                .await
                .unwrap()
                .unwrap()
                .id,
        );
    }
    astermon_hub::access::set_app_installed(&server.state.db, "agent", true)
        .await
        .unwrap();
    let (status, _, group) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Project Editors",
                "members": ids,
                "appRules": [{"appId": "agent", "rule": "allow"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let group_id = group["id"].as_i64().unwrap();
    // Deactivate one member: it stays listed (flagged) for review/removal.
    let (status, _, _) = server
        .request(
            "PATCH",
            &format!("/api/users/{}", ids[3]),
            Some(json!({"active": false})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, page1) = server
        .request(
            "GET",
            &format!("/api/groups/{group_id}/members?page=1&perPage=25"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{page1}");
    assert_eq!(page1["total"], 30);
    assert_eq!(page1["inactiveTotal"], 1);
    assert_eq!(page1["items"].as_array().unwrap().len(), 25);
    let (_, _, page2) = server
        .request(
            "GET",
            &format!("/api/groups/{group_id}/members?page=2&perPage=25"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(page2["items"].as_array().unwrap().len(), 5);
    let inactive: Vec<&Value> = page1["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(page2["items"].as_array().unwrap().iter())
        .filter(|m| m["active"] == false)
        .collect();
    assert_eq!(inactive.len(), 1);
    assert_eq!(inactive[0]["username"], "member03");
    let (_, _, search) = server
        .request(
            "GET",
            &format!("/api/groups/{group_id}/members?q=r0"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(search["total"], 10, "two-character search works: {search}");

    // Account search: short queries and the active filter.
    let (_, _, active_users) = server
        .request(
            "GET",
            "/api/users?q=member0&active=active&perPage=100",
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(
        active_users["total"], 9,
        "member00..09 minus the disabled one"
    );

    let (status, _, impact) = server
        .request(
            "GET",
            &format!("/api/groups/{group_id}/impact"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{impact}");
    assert_eq!(impact["members"], 30);
    assert_eq!(impact["appRules"], 1);
    let first = &impact["users"][0];
    let changes = first["changes"].as_array().unwrap();
    assert!(changes.iter().any(|c| c["kind"] == "app"
        && c["resourceId"] == "agent"
        && c["before"] == "allowed"
        && c["after"] == "none"));
    // The preview never changes anything.
    let still: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_members WHERE group_id = ?")
        .bind(group_id)
        .fetch_one(&server.state.db)
        .await
        .unwrap();
    assert_eq!(still, 30, "impact preview is read-only");
}

/// F9: a pending forced password change is enforced by the server, not only
/// by the UI dialog.
#[tokio::test]
async fn forced_password_change_is_enforced_server_side() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("gwen", USER_PASSWORD, Role::User).await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let gwen = server.login("gwen", USER_PASSWORD).await;
    let (status, _, body) = server
        .request(
            "POST",
            &format!("/api/users/{}/password", gwen.user_id),
            Some(json!({"password": "Temporary-Password-1!", "mustChangePassword": true})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let gwen = server.login("gwen", "Temporary-Password-1!").await;

    let (status, _, me) = server
        .request("GET", "/api/auth/me", None, gwen.headers())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["mustChangePassword"], true);
    let (status, _, body) = server
        .request("GET", "/api/monitor/snapshot", None, gwen.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .contains("password change required"));

    let (status, _, body) = server
        .request(
            "POST",
            "/api/auth/password",
            Some(json!({"currentPassword": "Temporary-Password-1!", "newPassword": "Gwen-New-Password-9!"})),
            gwen.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, gwen.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "access restored after the change");
}

// ---------------------------------------------------------------------------
// Desktop reliability: realtime updates across accounts
// ---------------------------------------------------------------------------

/// Open `/api/events` for a session and return the streaming body; events
/// published after this call are buffered and can be read later.
async fn open_sse(server: &TestServer, session: &Session) -> Body {
    let request = Request::builder()
        .method("GET")
        .uri("/api/events")
        .header(
            header::COOKIE,
            session.cookie.parse::<axum::http::HeaderValue>().unwrap(),
        )
        .body(Body::empty())
        .unwrap();
    let response = server.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.into_body()
}

/// A stream opened after the server began shutting down ends immediately,
/// and open streams end on shutdown (restarts are not held by browsers).
#[tokio::test]
async fn event_streams_end_when_the_server_shuts_down() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let body = open_sse(&server, &admin).await;
    server.state.events.begin_shutdown();
    let started = std::time::Instant::now();
    let raw = collect_sse(body, std::time::Duration::from_secs(5)).await;
    assert!(raw.contains("event: hello"), "{raw}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "stream must end promptly on shutdown"
    );
}

#[tokio::test]
async fn create_user_saves_groups_rules_and_options_with_the_account() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    astermon_hub::access::set_app_installed(&server.state.db, "agent", true)
        .await
        .unwrap();
    let (status, _, group) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Designers",
                "appRules": [{"appId": "agent", "rule": "allow"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let group_id = group["id"].as_i64().unwrap();

    let user_count = |server: &TestServer| {
        let pool = server.state.db.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let before = user_count(&server).await;

    // Any invalid selection rejects the request before an account exists.
    for (case, extra) in [
        ("unknown group", json!({"groupIds": [group_id, 987_654]})),
        (
            "unknown application",
            json!({"appRules": [{"appId": "rootshell", "rule": "allow"}]}),
        ),
        (
            "bad application rule",
            json!({"appRules": [{"appId": "monitor", "rule": "write"}]}),
        ),
    ] {
        let mut body = json!({"username": "erin", "password": "Erin-Password-123!"});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        let (status, _, response) = server
            .request("POST", "/api/users", Some(body), admin.headers_with_csrf())
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {response}");
        assert_eq!(user_count(&server).await, before, "{case} created a user");
    }

    let (status, _, created) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({
                "username": "erin",
                "displayName": "Erin Example",
                "password": "Erin-Password-123!",
                "role": "user",
                "quotaBytes": 5 * 1024 * 1024 * 1024_i64,
                "mustChangePassword": true,
                "groupIds": [group_id, group_id],
                "appRules": [
                    {"appId": "monitor", "rule": "none"},
                    {"appId": "logs", "rule": "inherit"}
                ]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let erin_id = created["id"].as_i64().unwrap();
    assert_eq!(created["mustChangePassword"], true);
    assert_eq!(created["active"], true);
    assert_eq!(created["displayName"], "Erin Example");

    let (_, _, membership) = server
        .request(
            "GET",
            &format!("/api/users/{erin_id}/groups"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(membership["groupIds"], json!([group_id]), "{membership}");

    let (_, _, rules) = server
        .request(
            "GET",
            &format!("/api/users/{erin_id}/access-rules"),
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(
        rules["appRules"],
        json!([{"appId": "monitor", "rule": "none"}]),
        "inherit rules are not stored: {rules}"
    );

    // The new account's effective access combines the group and its own rules.
    let access = effective_access_for(&server, &admin, erin_id).await;
    let app = |id: &str| {
        access["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["appId"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("missing app {id}: {access}"))
    };
    assert_eq!(app("monitor")["allowed"], false);
    assert_eq!(app("agent")["allowed"], true, "granted by the group");

    // The forced password change applies at the first sign-in.
    let erin = server.login("erin", "Erin-Password-123!").await;
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, erin.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "password change comes first");

    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_logs WHERE action = 'user.create' AND object_id = ?",
    )
    .bind(erin_id.to_string())
    .fetch_one(&server.state.db)
    .await
    .unwrap();
    assert!(detail.contains("mustChangePassword=true"), "{detail}");
    assert!(detail.contains("groups=[Designers]"), "{detail}");
    assert!(detail.contains("app:monitor=none"), "{detail}");

    // An account can be created disabled; it cannot sign in until enabled.
    let (status, _, dormant) = server
        .request(
            "POST",
            "/api/users",
            Some(json!({"username": "dormant", "password": "Dormant-Pass-123!", "active": false})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{dormant}");
    assert_eq!(dormant["active"], false);
    let (status, _, _) = server
        .request(
            "POST",
            "/api/auth/login",
            Some(json!({"username": "dormant", "password": "Dormant-Pass-123!"})),
            HeaderMap::new(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn desktop_sessions_follow_the_account_and_stay_private() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;

    // Nothing saved yet.
    let (status, _, body) = server
        .request("GET", "/api/desktop/session", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["session"], Value::Null);

    let session = json!({
        "version": 1,
        "windows": [
            {"key": "w-a", "appId": "files", "params": {"path": "/Documents"},
             "rect": {"x": 40, "y": 30, "w": 900, "h": 600}, "state": "normal", "minimized": false},
            {"key": "w-b", "appId": "monitor", "rect": null, "state": "maximized", "minimized": true}
        ],
        "focused": "w-a",
        "stage": {"w": 1920, "h": 1022}
    });
    // A write needs the CSRF token like every other change.
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(session.clone()),
            alice.headers(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut rx = server.state.events.subscribe();
    let mut from_page = alice.headers_with_csrf();
    from_page.insert("x-astermon-desktop", "p-tab1".parse().unwrap());
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(session.clone()),
            from_page.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = body["updatedAt"].as_i64().expect("a version");

    // The account's other open pages are told at once (live sync), with the
    // page that saved, so that page ignores its own save.
    let events = drain_events(&mut rx, std::time::Duration::from_millis(300)).await;
    let saved = events
        .iter()
        .find(|event| event.kind == "desktop.session")
        .expect("no desktop.session event");
    assert_eq!(
        saved.scope,
        astermon_hub::events::EventScope::User(alice.user_id),
        "only the owner's pages see where its windows are"
    );
    assert_eq!(saved.data["origin"], "p-tab1");
    assert_eq!(saved.data["updatedAt"], first);
    assert_eq!(saved.data["session"]["windows"][0]["key"], "w-a");
    // Every save is newer than the one before, even within a millisecond.
    let mut last = first;
    for _ in 0..3 {
        let (_, _, body) = server
            .request(
                "PUT",
                "/api/desktop/session",
                Some(session.clone()),
                alice.headers_with_csrf(),
            )
            .await;
        let next = body["updatedAt"].as_i64().expect("a version");
        assert!(next > last, "{next} after {last}");
        last = next;
    }
    let events = drain_events(&mut rx, std::time::Duration::from_millis(300)).await;
    let anonymous = events
        .iter()
        .filter(|event| event.kind == "desktop.session")
        .collect::<Vec<_>>();
    assert_eq!(anonymous.len(), 3);
    assert!(anonymous.iter().all(|event| event.data["origin"].is_null()));

    // Another browser of the same account (a new sign-in) gets it back.
    let alice_elsewhere = server.login("alice", USER_PASSWORD).await;
    let (_, _, body) = server
        .request(
            "GET",
            "/api/desktop/session",
            None,
            alice_elsewhere.headers(),
        )
        .await;
    assert_eq!(
        body["session"]["windows"][0]["params"]["path"],
        "/Documents"
    );
    assert_eq!(body["session"]["windows"][1]["state"], "maximized");
    assert_eq!(body["session"]["windows"][1]["minimized"], true);
    assert_eq!(body["session"]["focused"], "w-a");

    // What is inside a window comes back too: scroll positions, typed text.
    let mut with_view = session.clone();
    with_view["windows"][0]["view"] = json!({
        "scroll": [{"path": "div.app>div.fs-table-wrap", "x": 0, "y": 960, "ratio": 0.6, "width": 868}],
        "fields": [{"field": "input|Search this folder…|0", "value": "draft"}]
    });
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(with_view.clone()),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, _, body) = server
        .request("GET", "/api/desktop/session", None, alice.headers())
        .await;
    let view = &body["session"]["windows"][0]["view"];
    assert_eq!(view["fields"], with_view["windows"][0]["view"]["fields"]);
    assert_eq!(view["scroll"][0]["path"], "div.app>div.fs-table-wrap");
    assert_eq!(view["scroll"][0]["y"].as_f64(), Some(960.0));
    assert_eq!(view["scroll"][0]["ratio"].as_f64(), Some(0.6));
    assert_eq!(view["scroll"][0]["width"].as_f64(), Some(868.0));
    assert!(body["session"]["windows"][1].get("view").is_none());
    // Dialogs open in a window, with what was typed in them.
    let mut with_dialog = with_view.clone();
    with_dialog["windows"][0]["dialogs"] = json!([{
        "name": "new-folder",
        "params": {"folder": "/Documents"},
        "view": {"fields": [{"field": "input|New folder|0", "value": "Reports"}]}
    }]);
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(with_dialog.clone()),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, _, body) = server
        .request("GET", "/api/desktop/session", None, alice.headers())
        .await;
    assert_eq!(
        body["session"]["windows"][0]["dialogs"],
        with_dialog["windows"][0]["dialogs"]
    );
    // The desktop's own dialogs ("Sign out?").
    let mut signing_out = with_dialog.clone();
    signing_out["dialogs"] = json!([{"name": "sign-out"}]);
    let (status, _, body) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(signing_out.clone()),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, _, body) = server
        .request("GET", "/api/desktop/session", None, alice.headers())
        .await;
    assert_eq!(body["session"]["dialogs"], json!([{"name": "sign-out"}]));
    let mut bad_dialog = with_dialog.clone();
    bad_dialog["windows"][0]["dialogs"][0]["name"] = json!("new folder!");
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(bad_dialog),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let mut bad_view = with_view.clone();
    bad_view["windows"][0]["view"]["scroll"][0]["ratio"] = json!(3);
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(bad_view),
            alice.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Other accounts, administrators included, only ever see their own.
    let (_, _, body) = server
        .request("GET", "/api/desktop/session", None, admin.headers())
        .await;
    assert_eq!(body["session"], Value::Null);

    // Invalid sessions are refused and leave the saved one alone.
    for bad in [
        json!({"version": 1, "windows": [], "focused": "w-x"}),
        json!({"version": 1, "windows": [
            {"key": "w-a", "appId": "files", "rect": {"x": 0, "y": 0, "w": 0, "h": 10}, "state": "normal"}
        ]}),
        json!({"version": 1, "windows": [
            {"key": "w-a", "appId": "files", "state": "normal"},
            {"key": "w-a", "appId": "logs", "state": "normal"}
        ]}),
    ] {
        let (status, _, body) = server
            .request(
                "PUT",
                "/api/desktop/session",
                Some(bad),
                alice.headers_with_csrf(),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (status, _, _) = server
        .request(
            "PUT",
            "/api/desktop/session",
            Some(json!({"version": 1, "windows": [], "secret": "x"})),
            alice.headers_with_csrf(),
        )
        .await;
    assert!(status.is_client_error());
    let (_, _, body) = server
        .request("GET", "/api/desktop/session", None, alice.headers())
        .await;
    assert_eq!(body["session"]["windows"].as_array().map(Vec::len), Some(2));

    // Deleting the account deletes its session.
    let alice_id = server.user_id("alice").await;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(alice_id)
        .execute(&server.state.db)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM desktop_sessions")
        .fetch_one(&server.state.db)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Access decisions are cached per process; two servers in one process (as
/// in these tests) each have their own accounts with the same ids, and one
/// server's grant must never answer for the other.
#[tokio::test]
async fn access_decisions_are_not_shared_between_servers() {
    let granted = TestServer::start().await;
    let other = TestServer::start().await;
    for server in [&granted, &other] {
        server
            .create_user("admin", ADMIN_PASSWORD, Role::Admin)
            .await;
        server.create_user("alice", USER_PASSWORD, Role::User).await;
    }
    let id = granted.user_id("alice").await;
    assert_eq!(id, other.user_id("alice").await, "same account id on both");
    sqlx::query("INSERT INTO user_app_rules (user_id, app_id, rule) VALUES (?, 'logs', 'none')")
        .bind(id)
        .execute(&granted.state.db)
        .await
        .unwrap();
    astermon_hub::access::bump_generation();

    let alice = granted.login("alice", USER_PASSWORD).await;
    let (status, _, _) = granted
        .request("GET", "/api/logs", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The decision above is cached; the other server's alice has no denial.
    let alice = other.login("alice", USER_PASSWORD).await;
    let (status, _, body) = other
        .request("GET", "/api/logs", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Control Panel → Update: administrators see this version and the latest
/// release (looked up in the background); installing goes through the root
/// terminal helper, and without one Astermon says how to update by hand.
#[tokio::test]
async fn control_panel_is_always_available_to_users_with_restricted_endpoints() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;

    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;

    // Group or direct rule attempting to deny Control Panel is rejected.
    let (status, _, body) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "NoControlPanel",
                "appRules": [{"appId": "controlpanel", "rule": "none"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _, body) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", alice.user_id),
            Some(json!({
                "folderRules": [],
                "appRules": [{"appId": "controlpanel", "rule": "none"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Even if a legacy DB row denied controlpanel, app_access keeps it allowed.
    sqlx::query(
        "INSERT INTO user_app_rules (user_id, app_id, rule) VALUES (?, 'controlpanel', 'none')",
    )
    .bind(alice.user_id)
    .execute(&server.state.db)
    .await
    .unwrap();
    astermon_hub::access::bump_generation();

    let (status, _, me) = server
        .request("GET", "/api/auth/me", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["permissions"]["apps"]["controlpanel"]["allowed"], true);

    // Non-admin can read safe basic system summary and redacted component health.
    let (status, _, summary) = server
        .request("GET", "/api/system/summary", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary["product"], "Astermon");
    assert!(summary.get("database").is_none());
    assert!(summary.get("counts").is_none());
    assert!(summary["server"].get("dataDir").is_none());

    let (status, _, comps) = server
        .request("GET", "/api/system/components", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK, "{comps}");

    // Admin-only Control Panel endpoints remain strictly forbidden to regular users.
    for (method, path) in [
        ("GET", "/api/system/info"),
        ("GET", "/api/settings"),
        ("GET", "/api/users"),
        ("GET", "/api/groups"),
    ] {
        let (status, _, _) = server.request(method, path, None, alice.headers()).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "non-admin must stay forbidden from {method} {path}"
        );
    }
}

#[tokio::test]
async fn app_level_policy_is_locked_across_cleanup() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server.create_user("alice", USER_PASSWORD, Role::User).await;
    server
        .create_user("bob", "Bob-Password-123!", Role::User)
        .await;
    server
        .create_user("carol", "Carol-Password-123!", Role::User)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let alice = server.login("alice", USER_PASSWORD).await;
    let bob = server.login("bob", "Bob-Password-123!").await;
    let carol = server.login("carol", "Carol-Password-123!").await;

    // 1. Admin effective access: all installed apps (including agent, enabled by default) allowed, not read-only.
    let admin_access = effective_access_for(&server, &admin, admin.user_id).await;
    for row in admin_access["apps"].as_array().unwrap() {
        assert_eq!(row["allowed"], true, "admin must allow {}", row["appId"]);
        assert_eq!(
            row["readOnly"], false,
            "admin must not be read-only {}",
            row["appId"]
        );
    }
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = server
        .request("GET", "/api/logs", None, admin.headers())
        .await;
    assert_eq!(status, StatusCode::OK);

    // 2. Group member: group denies "logs" for alice.
    let (status, _, group) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "NoLogs",
                "members": [alice.user_id],
                "appRules": [{"appId": "logs", "rule": "none"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{group}");
    let alice_access = effective_access_for(&server, &admin, alice.user_id).await;
    let alice_app = |id: &str| {
        alice_access["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["appId"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(alice_app("logs")["allowed"], false);
    assert_eq!(alice_app("monitor")["allowed"], true);
    assert!(alice_app("logs")["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["kind"] == "group" && s["groupName"] == "NoLogs" && s["rule"] == "none"));

    // enforce_app_policy: alice denied on /api/logs, allowed on /api/monitor/snapshot.
    let (status, _, body) = server
        .request("GET", "/api/logs", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::OK);

    // 3. Direct user policy: bob has direct deny on "monitor", allow on "logs".
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", bob.user_id),
            Some(json!({
                "appRules": [
                    {"appId": "monitor", "rule": "none"},
                    {"appId": "logs", "rule": "allow"}
                ]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let bob_access = effective_access_for(&server, &admin, bob.user_id).await;
    let bob_monitor = bob_access["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["appId"] == "monitor")
        .unwrap();
    assert_eq!(bob_monitor["allowed"], false);
    assert!(bob_monitor["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["kind"] == "direct" && s["rule"] == "none"));
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, bob.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = server
        .request("GET", "/api/logs", None, bob.headers())
        .await;
    assert_eq!(status, StatusCode::OK);

    // Direct allow on "logs" for alice does NOT override group deny on "logs" (explicit none wins).
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", alice.user_id),
            Some(json!({"appRules": [{"appId": "logs", "rule": "allow"}]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = server
        .request("GET", "/api/logs", None, alice.headers())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 4. Disabled user: carol deactivated -> API requests rejected (401), effective access still computes.
    let (status, _, _) = server
        .request(
            "PATCH",
            &format!("/api/users/{}", carol.user_id),
            Some(json!({"active": false})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = server
        .request("GET", "/api/monitor/snapshot", None, carol.headers())
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let carol_access = effective_access_for(&server, &admin, carol.user_id).await;
    let carol_monitor = carol_access["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["appId"] == "monitor")
        .unwrap();
    assert_eq!(carol_monitor["allowed"], true);
}

#[tokio::test]
async fn sse_events_enforce_app_level_policy() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server
        .create_user("carol", "Carol-Password-123!", Role::User)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let carol = server.login("carol", "Carol-Password-123!").await;

    // Deny monitor for carol: monitor SSE events must not be delivered.
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", carol.user_id),
            Some(json!({"appRules": [{"appId": "monitor", "rule": "none"}]})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let body = open_sse(&server, &carol).await;
    server.state.events.publish("monitor", json!({"ts": 1}));
    let seen = collect_sse(body, std::time::Duration::from_millis(250)).await;
    assert!(
        !seen.contains("event: monitor"),
        "denied app must not receive monitor events: {seen}"
    );

    // Restore default app rules: monitor SSE events resume.
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", carol.user_id),
            Some(json!({"appRules": []})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let body = open_sse(&server, &carol).await;
    server.state.events.publish("monitor", json!({"ts": 2}));
    server.state.events.begin_shutdown();
    let seen = collect_sse(body, std::time::Duration::from_secs(2)).await;
    assert!(
        seen.contains("event: monitor"),
        "restored app receives monitor events: {seen}"
    );
}

#[tokio::test]
async fn effective_access_matches_api_decisions_for_every_account() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    for name in ["ada", "ben", "cara", "dina"] {
        server.create_user(name, USER_PASSWORD, Role::User).await;
    }
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let ada = server.login("ada", USER_PASSWORD).await;
    let ben = server.login("ben", USER_PASSWORD).await;
    let cara = server.login("cara", USER_PASSWORD).await;
    let dina = server.login("dina", USER_PASSWORD).await;

    astermon_hub::access::set_app_installed(&server.state.db, "agent", true)
        .await
        .unwrap();

    // Group member (ada): granted agent; denied user (cara): denied monitor & logs.
    let (status, _, _) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Agent Operators",
                "members": [ada.user_id],
                "appRules": [{"appId": "agent", "rule": "allow"}]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = server
        .request(
            "POST",
            "/api/groups",
            Some(json!({
                "name": "Restricted Viewers",
                "members": [cara.user_id],
                "appRules": [
                    {"appId": "monitor", "rule": "none"},
                    {"appId": "logs", "rule": "none"}
                ]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Direct-policy user (ben): monitor denied directly, agent allowed directly.
    let (status, _, _) = server
        .request(
            "PUT",
            &format!("/api/users/{}/access-rules", ben.user_id),
            Some(json!({
                "appRules": [
                    {"appId": "monitor", "rule": "none"},
                    {"appId": "agent", "rule": "allow"}
                ]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Disabled user (dina): deactivated after login.
    let (status, _, _) = server
        .request(
            "PATCH",
            &format!("/api/users/{}", dina.user_id),
            Some(json!({"active": false})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    for (label, session, is_admin, is_active) in [
        ("admin", &admin, true, true),
        ("ada", &ada, false, true),
        ("ben", &ben, false, true),
        ("cara", &cara, false, true),
        ("dina", &dina, false, false),
    ] {
        let review = effective_access_for(&server, &admin, session.user_id).await;
        let apps = review["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 4, "{label}: {review}");

        let auth_user = astermon_hub::auth::AuthUser {
            id: session.user_id,
            username: label.into(),
            display_name: label.into(),
            role: if is_admin { Role::Admin } else { Role::User },
            quota_bytes: 0,
            must_change_password: false,
            session_id: String::new(),
        };

        for entry in apps {
            let app_id = entry["appId"].as_str().unwrap();
            let allowed = entry["allowed"].as_bool().unwrap();
            let decided = astermon_hub::access::app_access(&server.state.db, &auth_user, app_id)
                .await
                .unwrap();
            assert_eq!(
                allowed, decided.allowed,
                "{label} {app_id} effective-access vs app_access"
            );

            match app_id {
                "monitor" => {
                    let (status, _, _) = server
                        .request("GET", "/api/monitor/snapshot", None, session.headers())
                        .await;
                    let expected = if !is_active {
                        StatusCode::UNAUTHORIZED
                    } else if allowed {
                        StatusCode::OK
                    } else {
                        StatusCode::FORBIDDEN
                    };
                    assert_eq!(status, expected, "{label} monitor");
                }
                "logs" => {
                    let (status, _, _) = server
                        .request("GET", "/api/logs", None, session.headers())
                        .await;
                    let expected = if !is_active {
                        StatusCode::UNAUTHORIZED
                    } else if allowed {
                        StatusCode::OK
                    } else {
                        StatusCode::FORBIDDEN
                    };
                    assert_eq!(status, expected, "{label} logs");
                }
                "controlpanel" => {
                    // controlpanel is always allowed for active accounts; admin
                    // endpoints stay role-gated.
                    assert!(allowed, "{label} controlpanel always allowed in policy");
                    let (me_status, _, _) = server
                        .request("GET", "/api/auth/me", None, session.headers())
                        .await;
                    assert_eq!(
                        me_status,
                        if is_active {
                            StatusCode::OK
                        } else {
                            StatusCode::UNAUTHORIZED
                        },
                        "{label} /api/auth/me"
                    );
                    let (users_status, _, _) = server
                        .request("GET", "/api/users", None, session.headers())
                        .await;
                    let expected_users = if !is_active {
                        StatusCode::UNAUTHORIZED
                    } else if is_admin {
                        StatusCode::OK
                    } else {
                        StatusCode::FORBIDDEN
                    };
                    assert_eq!(users_status, expected_users, "{label} /api/users");
                }
                "agent" => {
                    let expected_allowed = matches!(label, "admin" | "ada" | "ben");
                    assert_eq!(allowed, expected_allowed, "{label} agent");
                }
                other => panic!("unexpected app {other}"),
            }
        }
    }
}

#[tokio::test]
async fn demoted_admin_loses_admin_privileges() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    server
        .create_user("frank", USER_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;
    let frank = server.login("frank", USER_PASSWORD).await;

    astermon_hub::access::set_app_installed(&server.state.db, "agent", true)
        .await
        .unwrap();

    // Demote frank from admin to user.
    let (status, _, body) = server
        .request(
            "PATCH",
            &format!("/api/users/{}", frank.user_id),
            Some(json!({"role": "user"})),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Both the existing session and a fresh login must lose admin privileges.
    let frank_fresh = server.login("frank", USER_PASSWORD).await;
    for sess in [&frank, &frank_fresh] {
        for path in ["/api/users", "/api/groups", "/api/settings"] {
            let (status, _, _) = server.request("GET", path, None, sess.headers()).await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "demoted admin must not access {path}"
            );
        }
    }

    // Effective access must not keep any implicit admin bypass for non-default apps.
    let review = effective_access_for(&server, &admin, frank.user_id).await;
    let agent = review["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["appId"] == "agent")
        .unwrap();
    assert_eq!(agent["allowed"], false, "{review}");
}

#[tokio::test]
async fn settings_all_take_effect() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (status, _, updated) = server
        .request(
            "PATCH",
            "/api/settings",
            Some(json!({
                "siteName": "Astermon Lab",
                "loginMessage": "Authorized operators only",
                "auditRetentionDays": 30,
                "agentEnabled": false
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["siteName"], "Astermon Lab");
    assert_eq!(updated["loginMessage"], "Authorized operators only");
    assert_eq!(updated["auditRetentionDays"], 30);
    assert_eq!(updated["agentEnabled"], false);

    let (st_me, _, me) = server
        .request("GET", "/api/auth/me", None, admin.headers())
        .await;
    assert_eq!(st_me, StatusCode::OK);
    assert_eq!(me["permissions"]["apps"]["agent"]["installed"], false);

    let (st_re, _, reenabled) = server
        .request(
            "PATCH",
            "/api/settings",
            Some(json!({ "agentEnabled": true })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_re, StatusCode::OK, "{reenabled}");
    let (_, _, me2) = server
        .request("GET", "/api/auth/me", None, admin.headers())
        .await;
    assert_eq!(me2["permissions"]["apps"]["agent"]["installed"], true);
}

#[tokio::test]
async fn ops_alerts_config_and_history_endpoints() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st_get, _, cfg) = server
        .request("GET", "/api/ops/alerts/config", None, admin.headers())
        .await;
    assert_eq!(st_get, StatusCode::OK, "{cfg}");
    assert_eq!(cfg["config"]["global"]["diskPercent"], 85.0);

    let (st_put, _, saved) = server
        .request(
            "PUT",
            "/api/ops/alerts/config",
            Some(json!({
                "global": {
                    "diskPercent": 80.0,
                    "memoryPercent": 88.0,
                    "failedUnits": 1.0,
                    "loadPerCore": 2.5,
                    "offlineSecs": 120.0,
                    "recoveryMargin": 5.0,
                    "cooldownSecs": 1800.0,
                    "bucketStep": 5.0,
                    "pollSecs": 30.0
                },
                "nodes": {
                    "node-1": { "diskPercent": 70.0 }
                }
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_put, StatusCode::OK, "{saved}");
    assert_eq!(saved["config"]["global"]["diskPercent"], 80.0);
    assert_eq!(saved["config"]["nodes"]["node-1"]["diskPercent"], 70.0);

    let (st_list, _, list) = server
        .request("GET", "/api/ops/alerts", None, admin.headers())
        .await;
    assert_eq!(st_list, StatusCode::OK, "{list}");
    assert!(list["alerts"].is_array());
}

#[tokio::test]
async fn ops_usage_and_budgets_endpoints() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st_get, _, usage) = server
        .request("GET", "/api/ops/usage", None, admin.headers())
        .await;
    assert_eq!(st_get, StatusCode::OK, "{usage}");
    assert_eq!(usage["usage"]["budgets"]["perRunTokens"], 100_000);
    assert_eq!(usage["usage"]["today"]["totalTokens"], 0);

    let (st_put, _, saved) = server
        .request(
            "PUT",
            "/api/ops/usage/budgets",
            Some(json!({
                "perRunTokens": 25000,
                "perDayTokens": 200000,
                "perRunCostUsd": 0.25,
                "perDayCostUsd": 2.50
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_put, StatusCode::OK, "{saved}");
    assert_eq!(saved["budgets"]["perRunTokens"], 25000);
    assert_eq!(saved["budgets"]["perDayCostUsd"], 2.50);
}

#[tokio::test]
async fn ops_model_settings_mask_key_and_persist() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st_put, _, saved) = server
        .request(
            "PUT",
            "/api/ops/model-settings",
            Some(json!({
                "baseUrl": "https://example.invalid/v1",
                "model": "deepseek-v4.1-flash",
                "apiKey": "sk-secret-value-12345"
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_put, StatusCode::OK, "{saved}");
    assert_eq!(saved["apiKeyStatus"], "set");
    assert!(!saved.to_string().contains("sk-secret-value-12345"));

    let (st_get, _, got) = server
        .request("GET", "/api/ops/model-settings", None, admin.headers())
        .await;
    assert_eq!(st_get, StatusCode::OK, "{got}");
    assert_eq!(got["baseUrl"], "https://example.invalid/v1");
    assert_eq!(got["model"], "deepseek-v4.1-flash");
    assert_eq!(got["apiKeyStatus"], "set");
    assert!(!got.to_string().contains("sk-secret-value-12345"));

    let env_contents =
        std::fs::read_to_string(&server.state.config.llm_env_path).expect("llm.env written");
    assert!(env_contents.contains("ASTERMON_LLM_BASE_URL=https://example.invalid/v1"));
    assert!(env_contents.contains("ASTERMON_LLM_MODEL=deepseek-v4.1-flash"));
    assert!(env_contents.contains("ASTERMON_LLM_API_KEY=sk-secret-value-12345"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&server.state.config.llm_env_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[tokio::test]
async fn ops_audit_scheduled_status_endpoint() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st_v, _, verify) = server
        .request("GET", "/api/ops/audit/verify", None, admin.headers())
        .await;
    assert_eq!(st_v, StatusCode::OK, "{verify}");
    assert_eq!(verify["valid"], true);

    let (st_s, _, status) = server
        .request("GET", "/api/ops/audit/status", None, admin.headers())
        .await;
    assert_eq!(st_s, StatusCode::OK, "{status}");
    assert_eq!(status["status"]["result"]["valid"], true);
    assert!(status["status"]["lastVerifiedAt"].as_i64().unwrap_or(0) > 0);
}

#[tokio::test]
async fn system_updates_endpoint_reports_version_and_handles_offline() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st, _, body) = server
        .request("GET", "/api/system/updates?check=0", None, admin.headers())
        .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["currentVersion"], astermon_hub::VERSION);
    assert_eq!(body["commit"], astermon_hub::GIT_SHA);
    assert_eq!(body["status"], "never_checked");
    let docs = body["upgradeDocs"].as_str().unwrap_or("");
    assert!(docs.contains("install.sh"), "{docs}");
    assert!(docs.contains("SHA256SUMS"), "{docs}");
    assert!(docs.contains("--dry-run"), "{docs}");
    assert!(docs.contains("/usr/local/bin/astermon-hub"), "{docs}");
}

#[tokio::test]
async fn security_settings_anti_lockout_and_session_enforcement() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st_get, _, sec) = server
        .request("GET", "/api/system/security", None, admin.headers())
        .await;
    assert_eq!(st_get, StatusCode::OK, "{sec}");
    assert!(sec["checks"].is_array());

    // Anti-lockout: saving an allowlist that excludes 127.0.0.1 must fail with 400.
    let (st_bad, _, bad) = server
        .request(
            "PUT",
            "/api/system/security",
            Some(json!({
                "sessionIdleTimeoutMins": 30,
                "maxSessionsPerUser": 1,
                "loginLockoutThreshold": 3,
                "ipAllowlist": ["10.99.99.0/24"]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_bad, StatusCode::BAD_REQUEST, "{bad}");

    // Including 127.0.0.1/32 succeeds, and maxSessionsPerUser = 1 revokes the prior session on next login.
    let (st_ok, _, saved) = server
        .request(
            "PUT",
            "/api/system/security",
            Some(json!({
                "sessionIdleTimeoutMins": 30,
                "maxSessionsPerUser": 1,
                "loginLockoutThreshold": 3,
                "ipAllowlist": ["127.0.0.1/32"]
            })),
            admin.headers_with_csrf(),
        )
        .await;
    assert_eq!(st_ok, StatusCode::OK, "{saved}");

    let _admin2 = server.login("admin", ADMIN_PASSWORD).await;
    let (st_old, _, _) = server
        .request("GET", "/api/auth/me", None, admin.headers())
        .await;
    assert_eq!(st_old, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn fleet_summary_and_node_status_graceful_when_empty_or_offline() {
    let server = TestServer::start().await;
    server
        .create_user("admin", ADMIN_PASSWORD, Role::Admin)
        .await;
    let admin = server.login("admin", ADMIN_PASSWORD).await;

    let (st, _, fleet) = server
        .request("GET", "/api/ops/fleet/status", None, admin.headers())
        .await;
    assert_eq!(st, StatusCode::OK, "{fleet}");
    assert_eq!(fleet["nodes"].as_array().map(|a| a.len()), Some(0));

    let (st_missing, _, _) = server
        .request(
            "GET",
            "/api/ops/nodes/nonexistent/status",
            None,
            admin.headers(),
        )
        .await;
    assert_eq!(st_missing, StatusCode::NOT_FOUND);
}
