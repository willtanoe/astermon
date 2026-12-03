//! Local OpenAI-compatible LLM proxy bound on `127.0.0.1`.
//!
//! - Requires a valid per-run bearer token from `RunTokenRegistry`.
//! - Enforces per-run token budget.
//! - Redacts secrets from outbound messages before forwarding to upstream.
//! - Streams or forwards responses, records token usage on `ops_runs`, and audits calls.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, RwLock};

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tokio_stream::wrappers::ReceiverStream;

use crate::{
    config::{default_model_prices, ModelPrice},
    db::now_ms,
    ops::{
        audit::{append_audit, NewAuditEntry},
        mcp::RunTokenRegistry,
        redact::redact_value,
        usage,
    },
};

#[derive(Clone)]
pub struct LlmProxyConfig {
    pub upstream_base_url: String,
    pub api_key: String,
    pub default_model: String,
    pub model_prices: HashMap<String, ModelPrice>,
}

impl Default for LlmProxyConfig {
    fn default() -> Self {
        let api_key = std::env::var("ASTERMON_LLM_API_KEY").unwrap_or_default();
        let default_model = std::env::var("ASTERMON_LLM_MODEL").unwrap_or_else(|_| {
            if api_key.trim().is_empty() {
                crate::ops::sidecar::DEFAULT_MODEL.to_string()
            } else {
                "deepseek-chat".to_string()
            }
        });
        Self {
            upstream_base_url: std::env::var("ASTERMON_LLM_BASE_URL")
                .unwrap_or_else(|_| "https://api.deepseek.com/v1".to_string()),
            api_key,
            default_model,
            model_prices: default_model_prices(),
        }
    }
}

#[derive(Clone)]
pub struct LlmProxyState {
    pub db: SqlitePool,
    pub run_tokens: RunTokenRegistry,
    pub config: Arc<RwLock<LlmProxyConfig>>,
    pub events: Option<crate::events::EventBus>,
}

pub async fn start_llm_proxy(
    state: LlmProxyState,
) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let app = Router::new()
        .route("/v1/chat/completions", post(handle_chat_completions))
        .route("/chat/completions", post(handle_chat_completions))
        .with_state(state);
    let handle = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(error = %e, "localhost LLM proxy exited");
        }
    });
    Ok((addr, handle))
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
}

async fn handle_chat_completions(
    State(state): State<LlmProxyState>,
    headers: HeaderMap,
    Json(mut payload): Json<Value>,
) -> Response {
    let Some(token) = extract_bearer(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"message": "missing run token"}})),
        )
            .into_response();
    };
    let Some(binding) = state.run_tokens.get(token).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": {"message": "invalid or expired run token"}})),
        )
            .into_response();
    };

    let cfg = state.config.read().await.clone();
    let model = payload
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.default_model)
        .to_string();

    if binding.input_tokens.saturating_add(binding.output_tokens) >= binding.max_tokens {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": {"message": "run token budget exceeded"}})),
        )
            .into_response();
    }
    let budgets = usage::load_budgets(&state.db).await;
    if let Ok(today) = usage::user_today_usage(&state.db, binding.user.id, now_ms()).await {
        let run_cost = usage::run_cost_usd(&state.db, &binding.run_id).await;
        let price_known = usage::model_has_price(&cfg.model_prices, &model);
        if let Err(msg) = usage::check_budgets(
            &budgets,
            binding.input_tokens.saturating_add(binding.output_tokens),
            run_cost,
            &today,
            price_known,
        ) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error": {"message": msg}})),
            )
                .into_response();
        }
    }

    // Redact outbound messages before leaving localhost.
    if let Some(msgs) = payload.get_mut("messages") {
        *msgs = redact_value(msgs);
    }
    let is_stream = payload
        .get("stream")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let url = format!(
        "{}/chat/completions",
        cfg.upstream_base_url.trim_end_matches('/')
    );
    let api_key = cfg.api_key.clone();
    let body_str = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    let req_id = format!("lreq_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let req_started = std::time::Instant::now();
    let llm_guard = state.run_tokens.begin_in_flight(&binding.run_id);
    if let Some(bus) = &state.events {
        bus.publish(
            "ops.run",
            json!({
                "runId": binding.run_id,
                "type": "status",
                "status": "running",
                "phase": "thinking",
            }),
        );
    }

    if is_stream {
        let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(32);
        let state_c = state.clone();
        let token_owned = token.to_string();
        let run_id = binding.run_id.clone();
        let node_id = binding.node_id.clone();
        let user_id = binding.user.id;
        let model_c = model.clone();
        let req_id_c = req_id.clone();

        tokio::task::spawn_blocking(move || {
            let _llm_guard = llm_guard;
            let agent = ureq::Agent::new_with_config(
                ureq::config::Config::builder()
                    .timeout_global(Some(std::time::Duration::from_secs(60)))
                    .build(),
            );
            let mut req = agent.post(&url).header("Content-Type", "application/json");
            if !api_key.is_empty() {
                req = req.header("Authorization", &format!("Bearer {api_key}"));
            }
            let resp = match req.send(&body_str) {
                Ok(r) => r,
                Err(e) => {
                    let outcome = if matches!(e, ureq::Error::Timeout(_)) {
                        "timeout"
                    } else {
                        "error"
                    };
                    tracing::info!(
                        request_id = %req_id_c,
                        run_id = %run_id,
                        stream = true,
                        upstream_status = 0u16,
                        bytes = 0usize,
                        ttfb_ms = req_started.elapsed().as_millis() as u64,
                        total_ms = req_started.elapsed().as_millis() as u64,
                        outcome = outcome,
                        "llm_proxy_request"
                    );
                    let err_evt =
                        format!("data: {}\n\n", json!({"error": {"message": e.to_string()}}));
                    let _ = tx.blocking_send(Ok(Bytes::from(err_evt)));
                    return;
                }
            };

            let upstream_status = resp.status().as_u16();
            let mut reader = BufReader::new(resp.into_body().into_reader());
            let mut line = String::new();
            let mut prompt_tok = 0u64;
            let mut comp_tok = 0u64;
            let mut explicit_cost: Option<f64> = None;
            let mut total_bytes: usize = 0;
            let mut ttfb_ms: Option<u64> = None;
            let mut outcome = "ok";

            loop {
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(n) => {
                        if ttfb_ms.is_none() {
                            ttfb_ms = Some(req_started.elapsed().as_millis() as u64);
                        }
                        total_bytes = total_bytes.saturating_add(n);
                    }
                    Err(e) => {
                        outcome = if e.kind() == std::io::ErrorKind::TimedOut {
                            "timeout"
                        } else {
                            "error"
                        };
                        break;
                    }
                }
                if let Some(data) = line.strip_prefix("data: ") {
                    let trimmed = data.trim();
                    if trimmed != "[DONE]" {
                        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                            if let Some(u) = v.get("usage") {
                                prompt_tok = u
                                    .get("prompt_tokens")
                                    .and_then(|x| x.as_u64())
                                    .unwrap_or(prompt_tok);
                                comp_tok = u
                                    .get("completion_tokens")
                                    .and_then(|x| x.as_u64())
                                    .unwrap_or(comp_tok);
                                if let Some(c) = u
                                    .get("cost")
                                    .or_else(|| u.get("total_cost"))
                                    .or_else(|| u.get("cost_usd"))
                                    .and_then(|x| x.as_f64())
                                {
                                    explicit_cost = Some(c);
                                }
                            }
                        }
                    }
                }
                if tx.blocking_send(Ok(Bytes::from(line.clone()))).is_err() {
                    break;
                }
                line.clear();
            }

            let total_ms = req_started.elapsed().as_millis() as u64;
            tracing::info!(
                request_id = %req_id_c,
                run_id = %run_id,
                stream = true,
                upstream_status = upstream_status,
                bytes = total_bytes,
                ttfb_ms = ttfb_ms.unwrap_or(total_ms),
                total_ms = total_ms,
                outcome = outcome,
                "llm_proxy_request"
            );

            let rt = tokio::runtime::Handle::current();
            rt.block_on(record_llm_usage(
                &state_c,
                &token_owned,
                user_id,
                &run_id,
                &node_id,
                &model_c,
                prompt_tok,
                comp_tok,
                explicit_cost,
            ));
        });

        let stream = ReceiverStream::new(rx);
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    // Non-streaming pass-through
    let upstream_res = tokio::task::spawn_blocking(move || {
        let mut req = ureq::post(&url).header("Content-Type", "application/json");
        if !api_key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {api_key}"));
        }
        let mut resp = req.send(&body_str).map_err(|e| {
            let is_to = matches!(e, ureq::Error::Timeout(_));
            (is_to, e.to_string())
        })?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| (matches!(e, ureq::Error::Timeout(_)), e.to_string()))?;
        Ok::<(u16, String), (bool, String)>((status, text))
    })
    .await;

    match upstream_res {
        Ok(Ok((status, text))) => {
            let total_ms = req_started.elapsed().as_millis() as u64;
            tracing::info!(
                request_id = %req_id,
                run_id = %binding.run_id,
                stream = false,
                upstream_status = status,
                bytes = text.len(),
                ttfb_ms = total_ms,
                total_ms = total_ms,
                outcome = "ok",
                "llm_proxy_request"
            );
            let parsed: Value =
                serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text}));
            let prompt_tok = parsed
                .pointer("/usage/prompt_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            let comp_tok = parsed
                .pointer("/usage/completion_tokens")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            let explicit_cost = parsed
                .pointer("/usage/cost")
                .or_else(|| parsed.pointer("/usage/total_cost"))
                .or_else(|| parsed.pointer("/usage/cost_usd"))
                .and_then(|x| x.as_f64());

            record_llm_usage(
                &state,
                token,
                binding.user.id,
                &binding.run_id,
                &binding.node_id,
                &model,
                prompt_tok,
                comp_tok,
                explicit_cost,
            )
            .await;

            let sc = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
            (sc, Json(parsed)).into_response()
        }
        Ok(Err((is_to, e))) => {
            let outcome = if is_to { "timeout" } else { "error" };
            let total_ms = req_started.elapsed().as_millis() as u64;
            tracing::info!(
                request_id = %req_id,
                run_id = %binding.run_id,
                stream = false,
                upstream_status = 0u16,
                bytes = 0usize,
                ttfb_ms = total_ms,
                total_ms = total_ms,
                outcome = outcome,
                "llm_proxy_request"
            );
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": {"message": format!("upstream LLM error: {e}")}})),
            )
                .into_response()
        }
        Err(e) => {
            let total_ms = req_started.elapsed().as_millis() as u64;
            tracing::info!(
                request_id = %req_id,
                run_id = %binding.run_id,
                stream = false,
                upstream_status = 0u16,
                bytes = 0usize,
                ttfb_ms = total_ms,
                total_ms = total_ms,
                outcome = "error",
                "llm_proxy_request"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": {"message": e.to_string()}})),
            )
                .into_response()
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn record_llm_usage(
    state: &LlmProxyState,
    token: &str,
    user_id: i64,
    run_id: &str,
    node_id: &str,
    model: &str,
    prompt_tok: u64,
    comp_tok: u64,
    explicit_cost: Option<f64>,
) {
    state
        .run_tokens
        .add_usage(token, prompt_tok, comp_tok)
        .await;
    let prices = &state.config.read().await.model_prices;
    let cost_opt = usage::calculate_cost_usd(prices, model, prompt_tok, comp_tok, explicit_cost);
    let cost_delta = cost_opt.unwrap_or(0.0);
    let _ = sqlx::query(
        "UPDATE ops_runs
         SET input_tokens = input_tokens + ?,
             output_tokens = output_tokens + ?,
             cost_usd = cost_usd + ?,
             model = CASE WHEN model = '' THEN ? ELSE model END
         WHERE id = ?",
    )
    .bind(prompt_tok as i64)
    .bind(comp_tok as i64)
    .bind(cost_delta)
    .bind(model)
    .bind(run_id)
    .execute(&state.db)
    .await;

    let summary = json!({
        "model": model,
        "input_tokens": prompt_tok,
        "output_tokens": comp_tok,
        "cost_usd": cost_opt,
        "price_status": if cost_opt.is_some() { "known" } else { "price unknown" },
    })
    .to_string();
    let _ = append_audit(
        &state.db,
        NewAuditEntry {
            user_id: Some(user_id),
            run_id: Some(run_id),
            node_id: Some(node_id),
            tool: None,
            action_hash: None,
            approval_id: None,
            event_type: "llm_call",
            status: "ok",
            summary: &summary,
        },
    )
    .await;
}

pub fn write_llm_env(path: &Path, cfg: &LlmProxyConfig) -> Result<(), String> {
    for (k, v) in [
        ("baseUrl", cfg.upstream_base_url.as_str()),
        ("model", cfg.default_model.as_str()),
        ("apiKey", cfg.api_key.as_str()),
    ] {
        if v.contains(['\n', '\r', '\0']) {
            return Err(format!("{k} contains invalid control characters"));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
    }
    let body = format!(
        "ASTERMON_LLM_BASE_URL={}\nASTERMON_LLM_MODEL={}\nASTERMON_LLM_API_KEY={}\n",
        cfg.upstream_base_url.trim(),
        cfg.default_model.trim(),
        cfg.api_key.trim()
    );
    std::fs::write(path, body).map_err(|e| format!("write {} failed: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod 0600 {} failed: {e}", path.display()))?;
    }
    Ok(())
}

pub async fn test_llm_connection(cfg: LlmProxyConfig) -> Result<String, String> {
    let base = cfg
        .upstream_base_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err("baseUrl must start with http:// or https://".into());
    }
    let model = cfg.default_model.trim().to_string();
    if model.is_empty() {
        return Err("model must not be empty".into());
    }
    let url = format!("{base}/chat/completions");
    let api_key = cfg.api_key.clone();
    let payload = json!({
        "model": model,
        "messages": [{"role": "user", "content": "Reply with OK."}],
        "max_tokens": 8,
        "stream": false
    })
    .to_string();

    tokio::task::spawn_blocking(move || {
        let mut req = ureq::post(&url)
            .header("Content-Type", "application/json")
            .config()
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .build();
        if !api_key.is_empty() {
            req = req.header("Authorization", &format!("Bearer {api_key}"));
        }
        let mut resp = req
            .send(&payload)
            .map_err(|e| format!("connection failed: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        if (200..300).contains(&status) {
            let reply_model = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("model").and_then(|m| m.as_str()).map(str::to_string))
                .unwrap_or(model);
            Ok(format!("HTTP {status} from {reply_model}"))
        } else {
            Err(format!("upstream returned HTTP {status}"))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::{AuthUser, Role},
        ops::runs::insert_run,
    };
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[tokio::test]
    async fn llm_proxy_enforces_token_redacts_tracks_usage_and_budget() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("proxy.db"), 2)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', 'x', 'admin', 1, 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO nodes (id, label, status, created_at)
             VALUES ('node_1', 'web-1', 'enrolled', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let run = insert_run(&pool, 1, "node_1", "check", "v1", "mock")
            .await
            .unwrap();

        let seen_bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_c = seen_bodies.clone();
        let mock_app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(v): Json<Value>| {
                let seen = seen_c.clone();
                async move {
                    seen.lock().await.push(v);
                    Json(json!({
                        "id": "chatcmpl-1",
                        "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 60, "completion_tokens": 50}
                    }))
                }
            }),
        );
        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(mock_listener, mock_app).await.unwrap();
        });

        let run_tokens = RunTokenRegistry::new();
        let user = AuthUser {
            id: 1,
            username: "admin".into(),
            display_name: "Admin".into(),
            role: Role::Admin,
            session_id: "s1".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        let token = run_tokens
            .issue(user, run.id.clone(), "node_1".into(), 100)
            .await;

        let (proxy_addr, _h) = start_llm_proxy(LlmProxyState {
            db: pool.clone(),
            run_tokens: run_tokens.clone(),
            config: Arc::new(RwLock::new(LlmProxyConfig {
                upstream_base_url: format!("http://{mock_addr}/v1"),
                api_key: "upstream-secret".into(),
                default_model: "mock".into(),
                model_prices: HashMap::from([(
                    "mock".to_string(),
                    ModelPrice {
                        input_per_million: 0.10,
                        output_per_million: 0.20,
                    },
                )]),
            })),
            events: None,
        })
        .await
        .unwrap();

        // Missing token -> 401
        let status = tokio::task::spawn_blocking(move || {
            let res = ureq::post(&format!("http://{proxy_addr}/v1/chat/completions"))
                .header("Content-Type", "application/json")
                .config()
                .http_status_as_error(false)
                .build()
                .send(&json!({"messages": []}).to_string())
                .unwrap();
            res.status().as_u16()
        })
        .await
        .unwrap();
        assert_eq!(status, 401);

        // Valid token with secret -> redacted before upstream, usage recorded (60+50 = 110 >= 100)
        let tok_c = token.clone();
        let status2 = tokio::task::spawn_blocking(move || {
            let res = ureq::post(&format!("http://{proxy_addr}/v1/chat/completions"))
                .header("Authorization", &format!("Bearer {tok_c}"))
                .header("Content-Type", "application/json")
                .send(&json!({
                    "model": "mock",
                    "messages": [{"role": "user", "content": "key is sk-1234567890abcdef123456"}]
                }).to_string())
                .unwrap();
            res.status().as_u16()
        })
        .await
        .unwrap();
        assert_eq!(status2, 200);

        let captured = seen_bodies.lock().await;
        let sent_msg = captured[0]["messages"][0]["content"].as_str().unwrap();
        assert!(!sent_msg.contains("sk-1234567890"));
        assert!(sent_msg.contains("[REDACTED_TOKEN]"));

        // Second call exceeds budget -> 429
        let tok_c2 = token.clone();
        let status3 = tokio::task::spawn_blocking(move || {
            let res = ureq::post(&format!("http://{proxy_addr}/v1/chat/completions"))
                .header("Authorization", &format!("Bearer {tok_c2}"))
                .header("Content-Type", "application/json")
                .config()
                .http_status_as_error(false)
                .build()
                .send(&json!({"messages": []}).to_string())
                .unwrap();
            res.status().as_u16()
        })
        .await
        .unwrap();
        assert_eq!(status3, 429);
    }
}
