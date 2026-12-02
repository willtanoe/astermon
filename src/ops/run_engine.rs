//! Run engine orchestrating OpenCode `1.19.6` sidecar runs with:
//! - Ephemeral localhost MCP + LLM proxy servers
//! - Active-time timeout that pauses while `status == 'waiting_approval'`
//! - Live `EventBus` step streaming & SSE reconnect/resume
//! - Cancellation cleanup (kills child, expires pending approval, revokes run token)

use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{watch, Mutex, OnceCell},
};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::{
        audit::{append_audit, NewAuditEntry},
        llm_proxy::{start_llm_proxy, LlmProxyConfig, LlmProxyState},
        mcp::{start_mcp_server, ApprovalNotification, McpServerState},
        prompt::{render_run_prompt, PROMPT_VERSION},
        rbac::{require_node_permission, OpsPerm},
        redact::redact_str,
        runs::{append_step, get_run_by_id, insert_run, OpsRun, RunStatus},
        sidecar::{
            build_opencode_config, resolve_opencode_bin, spawn_opencode_run,
            verify_opencode_version,
        },
    },
    state::AppState,
};

pub const DEFAULT_MAX_RUN_TOKENS: u64 = 100_000;
pub const DEFAULT_ACTIVE_TIMEOUT_MS: i64 = 180_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunRequest {
    pub node_id: String,
    pub prompt: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone)]
pub struct RunEngine {
    llm_config: Arc<RwLockConfig>,
    servers: Arc<OnceCell<(SocketAddr, SocketAddr)>>,
    cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

type RwLockConfig = tokio::sync::RwLock<LlmProxyConfig>;

impl Default for RunEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for RunEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunEngine").finish()
    }
}

impl RunEngine {
    pub fn new() -> Self {
        Self {
            llm_config: Arc::new(tokio::sync::RwLock::new(LlmProxyConfig::default())),
            servers: Arc::new(OnceCell::new()),
            cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn set_llm_config(&self, cfg: LlmProxyConfig) {
        *self.llm_config.write().await = cfg;
    }

    pub async fn ensure_servers(&self, state: &AppState) -> AppResult<(SocketAddr, SocketAddr)> {
        let pair = self
            .servers
            .get_or_try_init(|| async {
                let (mcp_addr, _) = start_mcp_server(McpServerState {
                    db: state.db.clone(),
                    hub_keys: state.hub_keys.clone(),
                    node_registry: state.node_registry.clone(),
                    run_tokens: state.run_tokens.clone(),
                    approval_waiters: state.approval_waiters.clone(),
                    events: state.events.clone(),
                })
                .await
                .map_err(|e| AppError::internal(format!("cannot start MCP server: {e}")))?;

                let llm_cfg = self.llm_config.read().await.clone();
                let (llm_addr, _) = start_llm_proxy(LlmProxyState {
                    db: state.db.clone(),
                    run_tokens: state.run_tokens.clone(),
                    config: llm_cfg,
                })
                .await
                .map_err(|e| AppError::internal(format!("cannot start LLM proxy: {e}")))?;

                Ok::<(SocketAddr, SocketAddr), AppError>((mcp_addr, llm_addr))
            })
            .await?;
        Ok(*pair)
    }

    pub async fn start_run(
        &self,
        state: &AppState,
        user: &AuthUser,
        req: StartRunRequest,
    ) -> AppResult<OpsRun> {
        let prompt = req.prompt.trim();
        if prompt.is_empty() || prompt.len() > 4000 {
            return Err(AppError::bad_request("prompt must be 1..4000 characters"));
        }

        require_node_permission(&state.db, user, &req.node_id, OpsPerm::Run).await?;

        let node_row: Option<(String, String)> =
            sqlx::query_as("SELECT label, status FROM nodes WHERE id = ?")
                .bind(&req.node_id)
                .fetch_optional(&state.db)
                .await?;
        let (node_label, node_status) = node_row.ok_or(AppError::NotFound("node not found"))?;
        if node_status == "revoked" {
            return Err(AppError::Forbidden("node is revoked"));
        }
        if !state.node_registry.is_online(&req.node_id).await {
            return Err(AppError::Conflict("node is offline".into()));
        }

        let (mcp_addr, llm_addr) = self.ensure_servers(state).await?;
        let model = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.llm_config.blocking_read_fallback_model());

        let run = insert_run(
            &state.db,
            user.id,
            &req.node_id,
            prompt,
            PROMPT_VERSION,
            &model,
        )
        .await?;

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancels.lock().await.insert(run.id.clone(), cancel_tx);

        let state_c = state.clone();
        let user_c = user.clone();
        let run_c = run.clone();
        let engine_c = self.clone();

        tokio::spawn(async move {
            engine_c
                .execute_run(
                    state_c, user_c, run_c, node_label, mcp_addr, llm_addr, cancel_rx,
                )
                .await;
        });

        Ok(run)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_run(
        &self,
        state: AppState,
        user: AuthUser,
        run: OpsRun,
        node_label: String,
        mcp_addr: SocketAddr,
        llm_addr: SocketAddr,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let run_token = state
            .run_tokens
            .issue(
                user.clone(),
                run.id.clone(),
                run.node_id.clone(),
                DEFAULT_MAX_RUN_TOKENS,
            )
            .await;

        let started_at = now_ms();
        let _ = sqlx::query("UPDATE ops_runs SET status = 'running', started_at = ? WHERE id = ?")
            .bind(started_at)
            .bind(&run.id)
            .execute(&state.db)
            .await;

        state.events.publish(
            "ops.run",
            json!({"runId": run.id, "type": "status", "status": "running"}),
        );

        let result: Result<String, (RunStatus, String)> = async {
            let bin = resolve_opencode_bin().ok_or_else(|| {
                (
                    RunStatus::Failed,
                    "opencode sidecar binary not found".to_string(),
                )
            })?;
            verify_opencode_version(&bin)
                .await
                .map_err(|e| (RunStatus::Failed, e.to_string()))?;

            let workdir = state.config.data_dir.join("ops_runs").join(&run.id);
            std::fs::create_dir_all(&workdir)
                .map_err(|e| (RunStatus::Failed, format!("workdir create error: {e}")))?;
            let cfg_path = workdir.join("opencode.json");
            let cfg_val = build_opencode_config(
                &format!("http://{llm_addr}/v1"),
                &format!("http://{mcp_addr}/mcp"),
                &run_token,
                &run.model,
            );
            std::fs::write(&cfg_path, serde_json::to_vec_pretty(&cfg_val).unwrap())
                .map_err(|e| (RunStatus::Failed, format!("write config error: {e}")))?;

            let full_prompt = render_run_prompt(&run.node_id, &node_label, &run.prompt);
            let mut child = spawn_opencode_run(&bin, &cfg_path, &workdir, &full_prompt)
                .map_err(|e| (RunStatus::Failed, e.to_string()))?;

            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| (RunStatus::Failed, "missing sidecar stdout".to_string()))?;
            let mut lines = BufReader::new(stdout).lines();
            let mut text_chunks: Vec<String> = Vec::new();
            let mut error_chunks: Vec<String> = Vec::new();
            let mut reported_tokens: u64 = 0;
            let mut tick = tokio::time::interval(Duration::from_secs(1));

            loop {
                tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            let _ = child.kill().await;
                            return Err((RunStatus::Cancelled, "run cancelled by operator".into()));
                        }
                    }
                    _ = tick.tick() => {
                        let paused_ms = state.run_tokens.paused_ms_for_run(&run.id).await as i64;
                        let is_paused: Option<i64> = sqlx::query_scalar("SELECT paused_at FROM ops_runs WHERE id = ?")
                            .bind(&run.id)
                            .fetch_optional(&state.db)
                            .await
                            .ok()
                            .flatten()
                            .flatten();
                        if is_paused.is_none() {
                            let active = now_ms() - started_at - paused_ms;
                            if active >= DEFAULT_ACTIVE_TIMEOUT_MS {
                                let _ = child.kill().await;
                                return Err((RunStatus::TimedOut, "run exceeded active time budget".into()));
                            }
                        }
                    }
                    line_res = lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                                    if let Some(txt) = extract_opencode_text(&ev) {
                                        text_chunks.push(txt);
                                    }
                                    if let Some(err) = extract_opencode_error(&ev) {
                                        error_chunks.push(err);
                                    }
                                    if let Some(tot) = ev.pointer("/part/tokens/total").and_then(|v| v.as_u64()) {
                                        reported_tokens = reported_tokens.saturating_add(tot);
                                    }
                                }
                            }
                            Ok(None) => break,
                            Err(e) => {
                                let _ = child.kill().await;
                                return Err((RunStatus::Failed, format!("stdout read error: {e}")));
                            }
                        }
                    }
                }
            }

            let status = child
                .wait()
                .await
                .map_err(|e| (RunStatus::Failed, format!("sidecar wait error: {e}")))?;
            if reported_tokens > 0 {
                let _ = sqlx::query(
                    "UPDATE ops_runs SET tokens_used = MAX(tokens_used, ?) WHERE id = ?",
                )
                .bind(reported_tokens as i64)
                .bind(&run.id)
                .execute(&state.db)
                .await;
            }
            if !status.success() && text_chunks.is_empty() {
                let detail = if error_chunks.is_empty() {
                    format!("sidecar exited with {status}")
                } else {
                    format!("sidecar exited with {status}: {}", error_chunks.join("; "))
                };
                return Err((RunStatus::Failed, detail));
            }
            let final_text = redact_str(&text_chunks.join(""));
            Ok(if final_text.is_empty() {
                "Run completed with no text output.".to_string()
            } else {
                final_text
            })
        }
        .await;

        let finished_at = now_ms();
        let paused_ms = state.run_tokens.paused_ms_for_run(&run.id).await as i64;
        let active_ms = (finished_at - started_at - paused_ms).max(0);
        state.run_tokens.revoke(&run_token).await;
        self.cancels.lock().await.remove(&run.id);
        let _ = std::fs::remove_dir_all(state.config.data_dir.join("ops_runs").join(&run.id));

        match result {
            Ok(summary) => {
                let _ = sqlx::query(
                    "UPDATE ops_runs
                     SET status = 'completed', active_ms = ?, paused_at = NULL, final_summary = ?, finished_at = ?
                     WHERE id = ? AND status NOT IN ('cancelled', 'timed_out')",
                )
                .bind(active_ms)
                .bind(&summary)
                .bind(finished_at)
                .bind(&run.id)
                .execute(&state.db)
                .await;
                let _ = append_step(
                    &state.db,
                    &run.id,
                    "summary",
                    None,
                    None,
                    Some(&json!({"text": summary})),
                    None,
                    "ok",
                )
                .await;
                let _ = append_audit(
                    &state.db,
                    NewAuditEntry {
                        user_id: Some(user.id),
                        run_id: Some(&run.id),
                        node_id: Some(&run.node_id),
                        tool: None,
                        action_hash: None,
                        approval_id: None,
                        event_type: "run_completed",
                        status: "completed",
                        summary: "run completed",
                    },
                )
                .await;
                state.events.publish(
                    "ops.run",
                    json!({"runId": run.id, "type": "completed", "summary": summary}),
                );
            }
            Err((term_status, msg)) => {
                let st_str = term_status.as_str();
                let _ = sqlx::query(
                    "UPDATE ops_runs
                     SET status = ?, active_ms = ?, paused_at = NULL, error = ?, finished_at = ?
                     WHERE id = ? AND status NOT IN ('completed', 'failed', 'cancelled', 'timed_out')",
                )
                .bind(st_str)
                .bind(active_ms)
                .bind(&msg)
                .bind(finished_at)
                .bind(&run.id)
                .execute(&state.db)
                .await;
                let _ = append_step(
                    &state.db,
                    &run.id,
                    "error",
                    None,
                    None,
                    Some(&json!({"error": msg})),
                    None,
                    st_str,
                )
                .await;
                let _ = append_audit(
                    &state.db,
                    NewAuditEntry {
                        user_id: Some(user.id),
                        run_id: Some(&run.id),
                        node_id: Some(&run.node_id),
                        tool: None,
                        action_hash: None,
                        approval_id: None,
                        event_type: "run_ended",
                        status: st_str,
                        summary: &msg,
                    },
                )
                .await;
                state.events.publish(
                    "ops.run",
                    json!({"runId": run.id, "type": st_str, "error": msg}),
                );
            }
        }
    }

    pub async fn cancel_run(
        &self,
        state: &AppState,
        user: &AuthUser,
        run_id: &str,
    ) -> AppResult<OpsRun> {
        let run = get_run_by_id(&state.db, run_id)
            .await?
            .ok_or(AppError::NotFound("run not found"))?;
        if run.user_id != user.id {
            require_node_permission(&state.db, user, &run.node_id, OpsPerm::Run).await?;
        }

        if let Some(tx) = self.cancels.lock().await.get(run_id) {
            let _ = tx.send(true);
        }

        // Expire any pending approvals tied to this run and unblock waiter.
        let pending_ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM approvals WHERE run_id = ? AND status = 'pending'")
                .bind(run_id)
                .fetch_all(&state.db)
                .await?;
        for aid in pending_ids {
            let _ = sqlx::query(
                "UPDATE approvals SET status = 'expired' WHERE id = ? AND status = 'pending'",
            )
            .bind(&aid)
            .execute(&state.db)
            .await;
            state
                .approval_waiters
                .notify(ApprovalNotification {
                    approval_id: aid,
                    status: "expired".into(),
                    reason: Some("run cancelled".into()),
                    result: None,
                })
                .await;
        }

        if !RunStatus::is_terminal(&run.status) {
            let now = now_ms();
            let _ = sqlx::query(
                "UPDATE ops_runs
                 SET status = 'cancelled', error = COALESCE(error, 'cancelled by operator'), finished_at = COALESCE(finished_at, ?)
                 WHERE id = ? AND status NOT IN ('completed', 'failed', 'cancelled', 'timed_out')",
            )
            .bind(now)
            .bind(run_id)
            .execute(&state.db)
            .await;
            state
                .events
                .publish("ops.run", json!({"runId": run_id, "type": "cancelled"}));
        }

        get_run_by_id(&state.db, run_id)
            .await?
            .ok_or(AppError::NotFound("run not found"))
    }
}

trait FallbackModel {
    fn blocking_read_fallback_model(&self) -> String;
}

impl FallbackModel for RwLockConfig {
    fn blocking_read_fallback_model(&self) -> String {
        self.try_read()
            .map(|c| c.default_model.clone())
            .unwrap_or_else(|_| crate::ops::sidecar::DEFAULT_MODEL.to_string())
    }
}

fn extract_opencode_text(ev: &Value) -> Option<String> {
    if ev.get("type").and_then(|v| v.as_str()) == Some("text") {
        if let Some(t) = ev.pointer("/part/text").and_then(|v| v.as_str()) {
            return Some(t.to_string());
        }
        if let Some(t) = ev.get("text").and_then(|v| v.as_str()) {
            return Some(t.to_string());
        }
    }
    None
}

fn extract_opencode_error(ev: &Value) -> Option<String> {
    if ev.get("type").and_then(|v| v.as_str()) == Some("error") {
        if let Some(m) = ev.pointer("/error/data/message").and_then(|v| v.as_str()) {
            return Some(m.to_string());
        }
        if let Some(m) = ev.pointer("/error/message").and_then(|v| v.as_str()) {
            return Some(m.to_string());
        }
    }
    None
}
