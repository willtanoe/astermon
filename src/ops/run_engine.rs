//! Run engine orchestrating OpenCode `1.19.6` sidecar runs with:
//! - Ephemeral localhost MCP + LLM proxy servers
//! - Active-time timeout that pauses while `status == 'waiting_approval'`
//! - Live `EventBus` step streaming & SSE reconnect/resume
//! - Cancellation cleanup (kills child, expires pending approval, revokes run token)

use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::Duration};

use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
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
        prompt::{render_scoped_run_prompt, PROMPT_VERSION},
        rbac::{evaluate_node_permission, require_node_permission, OpsPerm},
        redact::redact_str,
        runs::{
            append_step, create_conversation, get_conversation_for_user, get_run_by_id,
            insert_run_with_scope, OpsRun, RunStatus,
        },
        sidecar::{
            build_opencode_config, kill_child_process_group, resolve_opencode_bin,
            spawn_opencode_run, verify_opencode_version,
        },
        usage,
    },
    state::AppState,
};

pub const DEFAULT_MAX_RUN_TOKENS: u64 = 100_000;
pub const DEFAULT_ACTIVE_TIMEOUT_MS: i64 = 300_000;
pub const DEFAULT_SIDECAR_IDLE_SECS: u64 = 30;
pub const DEFAULT_RUN_QUEUE_TIMEOUT_SECS: u64 = 60;
pub const DEFAULT_RUN_CONCURRENCY: usize = 4;

fn configured_run_queue_timeout() -> Duration {
    let secs = std::env::var("ASTERMON_RUN_QUEUE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(DEFAULT_RUN_QUEUE_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

fn configured_run_concurrency() -> usize {
    std::env::var("ASTERMON_RUN_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&c| c > 0)
        .unwrap_or(DEFAULT_RUN_CONCURRENCY)
}

fn configured_run_timeout_ms() -> i64 {
    std::env::var("ASTERMON_RUN_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|&s| s > 0)
        .map(|s| s.saturating_mul(1000))
        .unwrap_or(DEFAULT_ACTIVE_TIMEOUT_MS)
}

fn configured_sidecar_idle_timeout() -> Duration {
    let secs = std::env::var("ASTERMON_SIDECAR_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(DEFAULT_SIDECAR_IDLE_SECS);
    Duration::from_secs(secs)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunRequest {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub scope_mode: Option<String>,
    #[serde(default)]
    pub scope_node_ids: Option<Vec<String>>,
    pub prompt: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone)]
pub struct RunEngine {
    llm_config: Arc<RwLockConfig>,
    servers: Arc<OnceCell<(SocketAddr, SocketAddr)>>,
    cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    slots: Arc<tokio::sync::Semaphore>,
    queue_waiters: Arc<Mutex<Vec<String>>>,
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
            slots: Arc::new(tokio::sync::Semaphore::new(configured_run_concurrency())),
            queue_waiters: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub async fn set_llm_config(&self, cfg: LlmProxyConfig) {
        *self.llm_config.write().await = cfg;
    }

    pub async fn get_llm_config(&self) -> LlmProxyConfig {
        self.llm_config.read().await.clone()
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

                let (llm_addr, _) = start_llm_proxy(LlmProxyState {
                    db: state.db.clone(),
                    run_tokens: state.run_tokens.clone(),
                    config: Arc::clone(&self.llm_config),
                    events: Some(state.events.clone()),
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

        let scope_mode = req
            .scope_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if req.scope_node_ids.as_ref().is_some_and(|v| !v.is_empty()) {
                    "selected"
                } else if req.node_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    "single"
                } else {
                    "all"
                }
            })
            .to_string();

        let mut scope_nodes: Vec<(String, String)> = Vec::new();
        match scope_mode.as_str() {
            "single" => {
                let nid = req
                    .node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::bad_request("nodeId is required for single-node scope")
                    })?;
                require_node_permission(&state.db, user, nid, OpsPerm::Run).await?;
                let node_row: Option<(String, String)> =
                    sqlx::query_as("SELECT label, status FROM nodes WHERE id = ?")
                        .bind(nid)
                        .fetch_optional(&state.db)
                        .await?;
                let (node_label, node_status) =
                    node_row.ok_or(AppError::NotFound("node not found"))?;
                if node_status == "revoked" {
                    return Err(AppError::Forbidden("node is revoked"));
                }
                if !state.node_registry.is_online(nid).await {
                    return Err(AppError::Conflict("node is offline".into()));
                }
                scope_nodes.push((nid.to_string(), node_label));
            }
            "selected" => {
                let ids = req
                    .scope_node_ids
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    return Err(AppError::bad_request("scopeNodeIds must not be empty"));
                }
                for nid in &ids {
                    require_node_permission(&state.db, user, nid, OpsPerm::Run).await?;
                    let node_row: Option<(String, String)> =
                        sqlx::query_as("SELECT label, status FROM nodes WHERE id = ?")
                            .bind(nid)
                            .fetch_optional(&state.db)
                            .await?;
                    let (node_label, node_status) =
                        node_row.ok_or(AppError::NotFound("node not found"))?;
                    if node_status == "revoked" {
                        return Err(AppError::Forbidden("node is revoked"));
                    }
                    scope_nodes.push((nid.clone(), node_label));
                }
                let mut any_online = false;
                for (nid, _) in &scope_nodes {
                    if state.node_registry.is_online(nid).await {
                        any_online = true;
                        break;
                    }
                }
                if !any_online {
                    return Err(AppError::Conflict("all selected nodes are offline".into()));
                }
            }
            "all" => {
                let rows = sqlx::query(
                    "SELECT id, label FROM nodes WHERE status = 'enrolled' ORDER BY created_at ASC",
                )
                .fetch_all(&state.db)
                .await?;
                for r in rows {
                    let nid: String = r.get("id");
                    let label: String = r.get("label");
                    if evaluate_node_permission(
                        &state.db,
                        user.id,
                        user.is_admin(),
                        &nid,
                        OpsPerm::Run,
                    )
                    .await?
                    .allowed
                    {
                        scope_nodes.push((nid, label));
                    }
                }
                if scope_nodes.is_empty() {
                    return Err(AppError::Forbidden(
                        "no enrolled nodes authorized for ops.run",
                    ));
                }
                let mut any_online = false;
                for (nid, _) in &scope_nodes {
                    if state.node_registry.is_online(nid).await {
                        any_online = true;
                        break;
                    }
                }
                if !any_online {
                    return Err(AppError::Conflict(
                        "all authorized nodes are offline".into(),
                    ));
                }
            }
            other => {
                return Err(AppError::bad_request(format!(
                    "invalid scopeMode '{other}' (expected single, selected, or all)"
                )));
            }
        }

        let scope_ids: Vec<String> = scope_nodes.iter().map(|(id, _)| id.clone()).collect();
        let primary_node_id = if scope_ids.len() == 1 {
            scope_ids[0].clone()
        } else {
            format!("scope:{scope_mode}")
        };

        let conv_id = if let Some(cid) = req
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let conv = get_conversation_for_user(&state.db, user.id, cid)
                .await?
                .ok_or(AppError::NotFound("conversation not found"))?;
            conv.id
        } else {
            let title: String = prompt.chars().take(48).collect();
            let conv =
                create_conversation(&state.db, user.id, &title, &scope_mode, &scope_ids).await?;
            conv.id
        };

        let model = req
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.llm_config.blocking_read_fallback_model());

        let budgets = usage::load_budgets(&state.db).await;
        let today_usage = usage::user_today_usage(&state.db, user.id, now_ms()).await?;
        let price_known = usage::model_has_price(&state.config.model_prices, &model);
        if let Err(msg) = usage::check_budgets(&budgets, 0, 0.0, &today_usage, price_known) {
            return Err(AppError::TooManyRequests {
                retry_after_secs: 60,
                message: msg,
            });
        }

        let (mcp_addr, llm_addr) = self.ensure_servers(state).await?;

        let run = insert_run_with_scope(
            &state.db,
            user.id,
            Some(&conv_id),
            &primary_node_id,
            &scope_ids,
            prompt,
            PROMPT_VERSION,
            &model,
        )
        .await?;

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.cancels.lock().await.insert(run.id.clone(), cancel_tx);

        let queue_pos = {
            let mut q = self.queue_waiters.lock().await;
            q.push(run.id.clone());
            q.len()
        };
        state.events.publish(
            "ops.run",
            json!({
                "runId": run.id,
                "type": "status",
                "status": "queued",
                "phase": "queued",
                "queuePosition": queue_pos,
            }),
        );

        let state_c = state.clone();
        let user_c = user.clone();
        let run_c = run.clone();
        let engine_c = self.clone();

        tokio::spawn(async move {
            engine_c
                .execute_run(
                    state_c,
                    user_c,
                    run_c,
                    scope_nodes,
                    mcp_addr,
                    llm_addr,
                    cancel_rx,
                )
                .await;
        });

        Ok(run)
    }

    /// Startup recovery: re-enqueue `queued` runs that have zero executed steps;
    /// mark `running`, `waiting_approval`, or any run with executed steps as `failed` (`hub_restarted`).
    pub async fn recover_stale(&self, state: &AppState) -> AppResult<()> {
        let rows = sqlx::query(
            "SELECT r.id, r.user_id, r.node_id, r.scope_node_ids, r.status,
                    (SELECT COUNT(*) FROM ops_steps s WHERE s.run_id = r.id) AS step_count
             FROM ops_runs r
             WHERE r.status IN ('queued', 'running', 'waiting_approval')",
        )
        .fetch_all(&state.db)
        .await?;

        if rows.is_empty() {
            return Ok(());
        }

        let now = now_ms();
        for row in rows {
            let run_id: String = row.get("id");
            let user_id: i64 = row.get("user_id");
            let node_id: String = row.get("node_id");
            let scope_raw: String = row
                .try_get("scope_node_ids")
                .unwrap_or_else(|_| "[]".into());
            let status: String = row.get("status");
            let step_count: i64 = row.get("step_count");

            let can_reenqueue = status == "queued" && step_count == 0;
            if can_reenqueue {
                if let (Ok(Some(user)), Ok(Some(run)), Ok((mcp_addr, llm_addr))) = (
                    crate::users::find_by_id(&state.db, user_id).await,
                    get_run_by_id(&state.db, &run_id).await,
                    self.ensure_servers(state).await,
                ) {
                    if user.active {
                        let scope_ids: Vec<String> =
                            serde_json::from_str(&scope_raw).unwrap_or_default();
                        let mut scope_nodes: Vec<(String, String)> = Vec::new();
                        for sid in &scope_ids {
                            if let Ok(Some((label, st))) = sqlx::query_as::<_, (String, String)>(
                                "SELECT label, status FROM nodes WHERE id = ?",
                            )
                            .bind(sid)
                            .fetch_optional(&state.db)
                            .await
                            {
                                if st == "enrolled" {
                                    scope_nodes.push((sid.clone(), label));
                                }
                            }
                        }
                        if !scope_nodes.is_empty() {
                            let auth_user = AuthUser {
                                id: user.id,
                                username: user.username,
                                display_name: user.display_name,
                                role: user.role,
                                session_id: String::new(),
                                quota_bytes: user.quota_bytes,
                                must_change_password: false,
                            };
                            let (cancel_tx, cancel_rx) = watch::channel(false);
                            self.cancels.lock().await.insert(run_id.clone(), cancel_tx);
                            self.queue_waiters.lock().await.push(run_id.clone());
                            let state_c = state.clone();
                            let engine_c = self.clone();
                            tokio::spawn(async move {
                                engine_c
                                    .execute_run(
                                        state_c,
                                        auth_user,
                                        run,
                                        scope_nodes,
                                        mcp_addr,
                                        llm_addr,
                                        cancel_rx,
                                    )
                                    .await;
                            });
                            continue;
                        }
                    }
                }
            }

            let _ = sqlx::query(
                "UPDATE ops_runs
                 SET status = 'failed', error = 'hub_restarted', paused_at = NULL, finished_at = COALESCE(finished_at, ?)
                 WHERE id = ? AND status IN ('queued', 'running', 'waiting_approval')",
            )
            .bind(now)
            .bind(&run_id)
            .execute(&state.db)
            .await;

            let _ = sqlx::query(
                "UPDATE approvals SET status = 'expired' WHERE run_id = ? AND status = 'pending'",
            )
            .bind(&run_id)
            .execute(&state.db)
            .await;

            let _ = append_audit(
                &state.db,
                NewAuditEntry {
                    user_id: Some(user_id),
                    run_id: Some(&run_id),
                    node_id: Some(&node_id),
                    tool: None,
                    action_hash: None,
                    approval_id: None,
                    event_type: "hub_restarted",
                    status: "failed",
                    summary: "hub_restarted",
                },
            )
            .await;

            state.events.publish(
                "ops.run",
                json!({"runId": run_id, "type": "failed", "error": "hub_restarted"}),
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_run(
        &self,
        state: AppState,
        user: AuthUser,
        run: OpsRun,
        scope_nodes: Vec<(String, String)>,
        mcp_addr: SocketAddr,
        llm_addr: SocketAddr,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let queue_timeout = configured_run_queue_timeout();
        let queue_started = tokio::time::Instant::now();
        let mut queue_tick = tokio::time::interval(Duration::from_secs(5));
        queue_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        let _permit = loop {
            let acquire_fut = self.slots.acquire();
            tokio::pin!(acquire_fut);
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                        self.queue_waiters.lock().await.retain(|id| id != &run.id);
                        return;
                    }
                }
                _ = queue_tick.tick() => {
                    let elapsed = queue_started.elapsed();
                    if elapsed >= queue_timeout {
                        self.queue_waiters.lock().await.retain(|id| id != &run.id);
                        let now = now_ms();
                        let _ = sqlx::query(
                            "UPDATE ops_runs
                             SET status = 'failed', error = 'queue_timeout', finished_at = ?
                             WHERE id = ? AND status = 'queued'",
                        )
                        .bind(now)
                        .bind(&run.id)
                        .execute(&state.db)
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
                                event_type: "run_queue_timeout",
                                status: "failed",
                                summary: "queue_timeout",
                            },
                        )
                        .await;
                        state.events.publish(
                            "ops.run",
                            json!({"runId": run.id, "type": "failed", "error": "queue_timeout"}),
                        );
                        self.cancels.lock().await.remove(&run.id);
                        return;
                    }
                    let pos = {
                        let q = self.queue_waiters.lock().await;
                        q.iter().position(|id| id == &run.id).map(|i| i + 1).unwrap_or(1)
                    };
                    let reason = if resolve_opencode_bin().is_none() {
                        "sidecar unavailable".to_string()
                    } else {
                        format!("waiting for a run slot (position {pos})")
                    };
                    state.events.publish(
                        "ops.run",
                        json!({
                            "runId": run.id,
                            "type": "status",
                            "status": "queued",
                            "phase": "queued",
                            "queuePosition": pos,
                            "reason": reason,
                        }),
                    );
                }
                permit = &mut acquire_fut => {
                    self.queue_waiters.lock().await.retain(|id| id != &run.id);
                    match permit {
                        Ok(p) => break p,
                        Err(_) => return,
                    }
                }
            }
        };

        let allowed_ids: Vec<String> = scope_nodes.iter().map(|(id, _)| id.clone()).collect();
        let labels_map: HashMap<String, String> = scope_nodes.iter().cloned().collect();
        let budgets = usage::load_budgets(&state.db).await;
        let max_run_tokens = if budgets.per_run_tokens > 0 {
            budgets.per_run_tokens
        } else {
            u64::MAX
        };
        let run_token = state
            .run_tokens
            .issue_scoped(
                user.clone(),
                run.id.clone(),
                run.node_id.clone(),
                allowed_ids,
                labels_map,
                max_run_tokens,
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
            json!({
                "runId": run.id,
                "type": "status",
                "status": "running",
                "phase": "starting_sidecar",
            }),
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

            let full_prompt = render_scoped_run_prompt(&scope_nodes, &run.prompt);
            let mut child = spawn_opencode_run(&bin, &cfg_path, &workdir, &full_prompt)
                .map_err(|e| (RunStatus::Failed, e.to_string()))?;

            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| (RunStatus::Failed, "missing sidecar stdout".to_string()))?;
            if let Some(stderr) = child.stderr.take() {
                tokio::spawn(async move {
                    let mut err_lines = BufReader::new(stderr).lines();
                    while let Ok(Some(_)) = err_lines.next_line().await {}
                });
            }
            let mut lines = BufReader::new(stdout).lines();
            let mut text_chunks: Vec<String> = Vec::new();
            let mut error_chunks: Vec<String> = Vec::new();
            let mut reported_tokens: u64 = 0;
            let mut final_turn_at: Option<tokio::time::Instant> = None;
            let mut killed_after_final_turn = false;
            let final_turn_grace = Duration::from_millis(
                std::env::var("ASTERMON_SIDECAR_FINAL_TURN_GRACE_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1500),
            );
            let max_run_ms = configured_run_timeout_ms();
            let idle_timeout = configured_sidecar_idle_timeout();
            let mut last_activity = tokio::time::Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(500));

            loop {
                tokio::select! {
                    _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                            kill_child_process_group(&mut child).await;
                            return Err((RunStatus::Cancelled, "run cancelled by operator".into()));
                        }
                    }
                    _ = tick.tick() => {
                        if final_turn_at.is_some_and(|t| t.elapsed() >= final_turn_grace) {
                            kill_child_process_group(&mut child).await;
                            killed_after_final_turn = true;
                            break;
                        }
                        let paused_ms = state.run_tokens.paused_ms_for_run(&run.id).await as i64;
                        let is_paused: Option<i64> = sqlx::query_scalar("SELECT paused_at FROM ops_runs WHERE id = ?")
                            .bind(&run.id)
                            .fetch_optional(&state.db)
                            .await
                            .ok()
                            .flatten()
                            .flatten();
                        let in_flight = state.run_tokens.has_in_flight(&run.id);
                        if in_flight || is_paused.is_some() {
                            last_activity = tokio::time::Instant::now();
                        } else if last_activity.elapsed() >= idle_timeout {
                            kill_child_process_group(&mut child).await;
                            return Err((RunStatus::Failed, "sidecar_stalled".into()));
                        }
                        if is_paused.is_none() {
                            let active = now_ms() - started_at - paused_ms;
                            if active >= max_run_ms {
                                kill_child_process_group(&mut child).await;
                                return Err((RunStatus::Failed, "run_timeout".into()));
                            }
                        }
                    }
                    line_res = lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                last_activity = tokio::time::Instant::now();
                                if let Ok(ev) = serde_json::from_str::<Value>(&line) {
                                    if let Some(txt) = extract_opencode_text(&ev) {
                                        state.events.publish(
                                            "ops.run",
                                            json!({
                                                "runId": run.id,
                                                "type": "text_delta",
                                                "text": txt,
                                            }),
                                        );
                                        text_chunks.push(txt);
                                    }
                                    if let Some(err) = extract_opencode_error(&ev) {
                                        error_chunks.push(err);
                                    }
                                    if let Some(tot) = ev.pointer("/part/tokens/total").and_then(|v| v.as_u64()) {
                                        reported_tokens = reported_tokens.saturating_add(tot);
                                    }
                                    if ev.get("type").and_then(|v| v.as_str()) == Some("step_start") {
                                        final_turn_at = None;
                                    } else if is_opencode_final_turn(&ev) {
                                        state.events.publish(
                                            "ops.run",
                                            json!({
                                                "runId": run.id,
                                                "type": "status",
                                                "status": "running",
                                                "phase": "finalizing",
                                            }),
                                        );
                                        final_turn_at = Some(tokio::time::Instant::now());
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
            if !status.success() && text_chunks.is_empty() && !killed_after_final_turn {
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
                        event_type: if msg == "run_timeout" {
                            "run_timeout"
                        } else if msg == "sidecar_stalled" {
                            "sidecar_stalled"
                        } else {
                            "run_ended"
                        },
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

fn is_opencode_final_turn(ev: &Value) -> bool {
    ev.get("type").and_then(|v| v.as_str()) == Some("step_finish")
        && ev.pointer("/part/reason").and_then(|v| v.as_str()) == Some("stop")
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
