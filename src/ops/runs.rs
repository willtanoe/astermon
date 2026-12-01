//! Database models and persistence helpers for `ops_runs`, `ops_steps`, and `push_subscriptions`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqlitePool};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::{AppError, AppResult},
    ops::rbac::{evaluate_node_permission, OpsPerm},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn is_terminal(s: &str) -> bool {
        matches!(s, "completed" | "failed" | "cancelled" | "timed_out")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsRun {
    pub id: String,
    pub user_id: i64,
    pub node_id: String,
    pub prompt: String,
    pub prompt_version: String,
    pub status: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub active_ms: i64,
    pub paused_at: Option<i64>,
    pub final_summary: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsStep {
    pub id: i64,
    pub run_id: String,
    pub seq: i64,
    pub step_type: String,
    pub tool: Option<String>,
    pub args: Option<Value>,
    pub output: Option<Value>,
    pub approval_id: Option<String>,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSubscriptionRecord {
    pub id: String,
    pub user_id: i64,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    pub user_agent: String,
    pub created_at: i64,
}

pub async fn insert_run(
    db: &SqlitePool,
    user_id: i64,
    node_id: &str,
    prompt: &str,
    prompt_version: &str,
    model: &str,
) -> AppResult<OpsRun> {
    let id = format!("run_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let now = now_ms();
    sqlx::query(
        "INSERT INTO ops_runs
         (id, user_id, node_id, prompt, prompt_version, status, model, created_at)
         VALUES (?, ?, ?, ?, ?, 'queued', ?, ?)",
    )
    .bind(&id)
    .bind(user_id)
    .bind(node_id)
    .bind(prompt)
    .bind(prompt_version)
    .bind(model)
    .bind(now)
    .execute(db)
    .await?;

    get_run_by_id(db, &id)
        .await?
        .ok_or_else(|| AppError::internal("inserted run missing"))
}

pub async fn get_run_by_id(db: &SqlitePool, run_id: &str) -> AppResult<Option<OpsRun>> {
    let row = sqlx::query(
        "SELECT id, user_id, node_id, prompt, prompt_version, status, model,
                input_tokens, output_tokens, active_ms, paused_at, final_summary,
                error, created_at, started_at, finished_at
         FROM ops_runs WHERE id = ?",
    )
    .bind(run_id)
    .fetch_optional(db)
    .await?;

    Ok(row.map(|r| OpsRun {
        id: r.get("id"),
        user_id: r.get("user_id"),
        node_id: r.get("node_id"),
        prompt: r.get("prompt"),
        prompt_version: r.get("prompt_version"),
        status: r.get("status"),
        model: r.get("model"),
        input_tokens: r.get("input_tokens"),
        output_tokens: r.get("output_tokens"),
        active_ms: r.get("active_ms"),
        paused_at: r.get("paused_at"),
        final_summary: r.get("final_summary"),
        error: r.get("error"),
        created_at: r.get("created_at"),
        started_at: r.get("started_at"),
        finished_at: r.get("finished_at"),
    }))
}

pub async fn list_runs_for_user(db: &SqlitePool, user: &AuthUser) -> AppResult<Vec<OpsRun>> {
    let rows = sqlx::query(
        "SELECT id, user_id, node_id, prompt, prompt_version, status, model,
                input_tokens, output_tokens, active_ms, paused_at, final_summary,
                error, created_at, started_at, finished_at
         FROM ops_runs
         ORDER BY created_at DESC
         LIMIT 100",
    )
    .fetch_all(db)
    .await?;

    let mut out = Vec::new();
    for r in rows {
        let node_id: String = r.get("node_id");
        let owner_id: i64 = r.get("user_id");
        if owner_id != user.id
            && !user.is_admin()
            && !evaluate_node_permission(db, user.id, false, &node_id, OpsPerm::Run)
                .await?
                .allowed
        {
            continue;
        }
        out.push(OpsRun {
            id: r.get("id"),
            user_id: owner_id,
            node_id,
            prompt: r.get("prompt"),
            prompt_version: r.get("prompt_version"),
            status: r.get("status"),
            model: r.get("model"),
            input_tokens: r.get("input_tokens"),
            output_tokens: r.get("output_tokens"),
            active_ms: r.get("active_ms"),
            paused_at: r.get("paused_at"),
            final_summary: r.get("final_summary"),
            error: r.get("error"),
            created_at: r.get("created_at"),
            started_at: r.get("started_at"),
            finished_at: r.get("finished_at"),
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub async fn append_step(
    db: &SqlitePool,
    run_id: &str,
    step_type: &str,
    tool: Option<&str>,
    args: Option<&Value>,
    output: Option<&Value>,
    approval_id: Option<&str>,
    status: &str,
) -> AppResult<OpsStep> {
    let next_seq: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) + 1 FROM ops_steps WHERE run_id = ?")
            .bind(run_id)
            .fetch_one(db)
            .await?;

    let now = now_ms();
    let args_json = args.map(|v| serde_json::to_string(v).unwrap_or_default());
    let output_json = output.map(|v| serde_json::to_string(v).unwrap_or_default());

    let res = sqlx::query(
        "INSERT INTO ops_steps
         (run_id, seq, step_type, tool, args_json, output_json, approval_id, status, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(run_id)
    .bind(next_seq)
    .bind(step_type)
    .bind(tool)
    .bind(&args_json)
    .bind(&output_json)
    .bind(approval_id)
    .bind(status)
    .bind(now)
    .execute(db)
    .await?;

    Ok(OpsStep {
        id: res.last_insert_rowid(),
        run_id: run_id.to_string(),
        seq: next_seq,
        step_type: step_type.to_string(),
        tool: tool.map(str::to_string),
        args: args.cloned(),
        output: output.cloned(),
        approval_id: approval_id.map(str::to_string),
        status: status.to_string(),
        created_at: now,
    })
}

pub async fn list_steps(db: &SqlitePool, run_id: &str) -> AppResult<Vec<OpsStep>> {
    let rows = sqlx::query(
        "SELECT id, run_id, seq, step_type, tool, args_json, output_json, approval_id, status, created_at
         FROM ops_steps WHERE run_id = ? ORDER BY seq ASC",
    )
    .bind(run_id)
    .fetch_all(db)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let args_raw: Option<String> = r.get("args_json");
            let out_raw: Option<String> = r.get("output_json");
            OpsStep {
                id: r.get("id"),
                run_id: r.get("run_id"),
                seq: r.get("seq"),
                step_type: r.get("step_type"),
                tool: r.get("tool"),
                args: args_raw.and_then(|s| serde_json::from_str(&s).ok()),
                output: out_raw.and_then(|s| serde_json::from_str(&s).ok()),
                approval_id: r.get("approval_id"),
                status: r.get("status"),
                created_at: r.get("created_at"),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn runs_and_steps_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("runs.db"), 2)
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

        let run = insert_run(&pool, 1, "node_1", "check nginx", "v1", "mock-model")
            .await
            .unwrap();
        assert_eq!(run.status, "queued");
        assert_eq!(run.prompt_version, "v1");

        let s1 = append_step(
            &pool,
            &run.id,
            "tool_call",
            Some("service_status"),
            Some(&json!({"unit": "nginx.service"})),
            None,
            None,
            "ok",
        )
        .await
        .unwrap();
        assert_eq!(s1.seq, 1);

        let steps = list_steps(&pool, &run.id).await.unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].tool.as_deref(), Some("service_status"));
    }
}
