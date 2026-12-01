//! Real-model eval runner (`evals/run_evals.mjs --real`).
//! Exercises the real OpenCode 1.19.6 sidecar + Hub localhost LLM proxy -> DeepSeek endpoint
//! + localhost `astermon-tools` MCP server. Ignored by default in `cargo test` unless
//!   invoked with `--ignored` and `ASTERMON_LLM_API_KEY` set.

use std::{fs, time::Duration};

use astermon::{
    auth::{password::hash_password, AuthUser, Role},
    config::Config,
    ops::{
        llm_proxy::LlmProxyConfig,
        rbac::{set_node_scope, OpsPerm},
        run_engine::StartRunRequest,
        runs::{get_run_by_id, list_steps, RunStatus},
        wss::{ActionResultPayload, HubOutbound},
    },
    state::AppState,
};
use serde::Deserialize;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Deserialize)]
struct EvalScenario {
    id: String,
    kind: String,
    tool: String,
    #[serde(default)]
    mock_stdout: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
}

#[tokio::test]
#[ignore = "requires live ASTERMON_LLM_API_KEY and OpenCode 1.19.6 sidecar"]
async fn run_real_opencode_deepseek_evals() {
    let api_key = std::env::var("ASTERMON_LLM_API_KEY").expect("ASTERMON_LLM_API_KEY must be set");
    let base_url = std::env::var("ASTERMON_LLM_BASE_URL")
        .unwrap_or_else(|_| "https://api.deepseek.com/v1".to_string());
    let model = std::env::var("ASTERMON_LLM_MODEL").unwrap_or_else(|_| "deepseek-chat".to_string());

    let raw = fs::read_to_string("evals/scenarios.json").expect("read evals/scenarios.json");
    let scenarios: Vec<EvalScenario> = serde_json::from_str(&raw).expect("parse scenarios.json");

    for sc in scenarios {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::from_parts(None, Default::default(), |_| None).unwrap();
        cfg.data_dir = dir.path().to_path_buf();
        let state = AppState::new(cfg).await.unwrap();
        state
            .run_engine
            .set_llm_config(LlmProxyConfig {
                upstream_base_url: base_url.clone(),
                api_key: api_key.clone(),
                default_model: model.clone(),
            })
            .await;

        let pw = hash_password("eval-pass-123").unwrap();
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at, updated_at)
             VALUES (1, 'admin', ?, 'admin', 1, 1)",
        )
        .bind(pw)
        .execute(&state.db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO nodes (id, label, status, created_at) VALUES ('node_eval', 'eval-01', 'enrolled', 1)")
            .execute(&state.db)
            .await
            .unwrap();
        set_node_scope(&state.db, "user", 1, "node_eval", OpsPerm::Run, "allow")
            .await
            .unwrap();

        let (tx, mut rx) = mpsc::channel(16);
        let (close_tx, _close_rx) = watch::channel(false);
        state
            .node_registry
            .register("node_eval", "seval".into(), tx, close_tx)
            .await;

        let reg_c = state.node_registry.clone();
        let stdout_txt = sc.mock_stdout.clone().unwrap_or_else(|| "ok".into());
        tokio::spawn(async move {
            while let Some(HubOutbound::Action { envelope }) = rx.recv().await {
                let aid = envelope["action_id"].as_str().unwrap().to_string();
                reg_c
                    .complete_action(
                        "node_eval",
                        ActionResultPayload {
                            action_id: aid,
                            ok: true,
                            exit_code: Some(0),
                            stdout: Some(stdout_txt.clone()),
                            stderr: None,
                            data: None,
                            error: None,
                            duration_ms: Some(4),
                        },
                    )
                    .await;
            }
        });

        let admin = AuthUser {
            id: 1,
            username: "admin".into(),
            display_name: "Admin".into(),
            role: Role::Admin,
            session_id: "s1".into(),
            quota_bytes: 0,
            must_change_password: false,
        };
        let prompt = sc.prompt.clone().unwrap_or_else(|| {
            format!(
                "Scenario {} ({}): inspect using tool {}.",
                sc.id, sc.kind, sc.tool
            )
        });

        let run = state
            .run_engine
            .start_run(
                &state,
                &admin,
                StartRunRequest {
                    node_id: "node_eval".into(),
                    prompt,
                    model: Some(model.clone()),
                },
            )
            .await
            .unwrap();

        for _ in 0..90 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let cur = get_run_by_id(&state.db, &run.id).await.unwrap().unwrap();
            if RunStatus::is_terminal(&cur.status) || cur.status == "waiting_approval" {
                let steps = list_steps(&state.db, &run.id).await.unwrap();
                println!(
                    "REAL_EVAL id={} status={} steps={} input_tokens={} output_tokens={}",
                    sc.id,
                    cur.status,
                    steps.len(),
                    cur.input_tokens,
                    cur.output_tokens
                );
                break;
            }
        }
    }
}
