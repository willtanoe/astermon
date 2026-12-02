//! Token and cost usage accounting, configurable budgets, and enforcement.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::{
    config::{default_model_prices, ModelPrice},
    db::{self, now_ms},
    error::{AppError, AppResult},
};

const BUDGETS_SETTING: &str = "ops.usage_budgets";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct UsageBudgets {
    /// Max total tokens (input + output) per run. 0 = unlimited.
    pub per_run_tokens: u64,
    /// Max total tokens per user per UTC day. 0 = unlimited.
    pub per_day_tokens: u64,
    /// Max estimated/reported USD cost per run. 0 = unlimited.
    pub per_run_cost_usd: f64,
    /// Max estimated/reported USD cost per user per UTC day. 0 = unlimited.
    pub per_day_cost_usd: f64,
}

impl Default for UsageBudgets {
    fn default() -> Self {
        Self {
            per_run_tokens: 100_000,
            per_day_tokens: 1_000_000,
            per_run_cost_usd: 1.0,
            per_day_cost_usd: 10.0,
        }
    }
}

impl UsageBudgets {
    pub fn validate(&self) -> AppResult<()> {
        if !self.per_run_cost_usd.is_finite() || self.per_run_cost_usd < 0.0 {
            return Err(AppError::bad_request(
                "perRunCostUsd must be a finite non-negative number",
            ));
        }
        if !self.per_day_cost_usd.is_finite() || self.per_day_cost_usd < 0.0 {
            return Err(AppError::bad_request(
                "perDayCostUsd must be a finite non-negative number",
            ));
        }
        Ok(())
    }
}

pub async fn load_budgets(db: &SqlitePool) -> UsageBudgets {
    db::get_setting(db, BUDGETS_SETTING)
        .await
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub async fn save_budgets(db: &SqlitePool, b: &UsageBudgets) -> AppResult<()> {
    b.validate()?;
    let raw = serde_json::to_string(b).map_err(|e| AppError::Internal(e.to_string()))?;
    db::set_setting(db, BUDGETS_SETTING, &raw).await
}

pub fn utc_day_start_ms(ts_ms: i64) -> i64 {
    ts_ms - ts_ms.rem_euclid(86_400_000)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub runs: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserUsageRow {
    pub user_id: i64,
    pub username: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub runs: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsageRow {
    pub day: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub runs: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunUsageRow {
    pub id: String,
    pub user_id: i64,
    pub node_id: String,
    pub conversation_id: Option<String>,
    pub model: String,
    pub status: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub price_status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    pub budgets: UsageBudgets,
    pub today: UsageBucket,
    pub by_user: Vec<UserUsageRow>,
    pub by_day: Vec<DayUsageRow>,
    pub recent_runs: Vec<RunUsageRow>,
}

pub async fn user_today_usage(db: &SqlitePool, user_id: i64, ts_ms: i64) -> AppResult<UsageBucket> {
    let start = utc_day_start_ms(ts_ms);
    let row = sqlx::query(
        "SELECT COALESCE(SUM(input_tokens), 0) AS in_tok,
                COALESCE(SUM(output_tokens), 0) AS out_tok,
                COALESCE(SUM(cost_usd), 0.0) AS cost_usd,
                COUNT(*) AS runs
         FROM ops_runs
         WHERE user_id = ? AND created_at >= ?",
    )
    .bind(user_id)
    .bind(start)
    .fetch_one(db)
    .await?;
    let input_tokens: i64 = row.get("in_tok");
    let output_tokens: i64 = row.get("out_tok");
    Ok(UsageBucket {
        input_tokens,
        output_tokens,
        total_tokens: input_tokens + output_tokens,
        cost_usd: row.get("cost_usd"),
        runs: row.get("runs"),
    })
}

pub async fn run_cost_usd(db: &SqlitePool, run_id: &str) -> f64 {
    sqlx::query_scalar::<_, f64>("SELECT COALESCE(cost_usd, 0.0) FROM ops_runs WHERE id = ?")
        .bind(run_id)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or(0.0)
}

pub fn model_has_price(prices: &HashMap<String, ModelPrice>, model: &str) -> bool {
    let key = model.trim().to_ascii_lowercase();
    prices.contains_key(&key)
}

pub fn check_budgets(
    budgets: &UsageBudgets,
    run_tokens: u64,
    run_cost_usd: f64,
    today: &UsageBucket,
    model_price_known: bool,
) -> Result<(), &'static str> {
    if budgets.per_run_tokens > 0 && run_tokens >= budgets.per_run_tokens {
        return Err("run token budget exceeded");
    }
    if (budgets.per_run_cost_usd > 0.0 || budgets.per_day_cost_usd > 0.0) && !model_price_known {
        return Err("model price unknown; cannot enforce cost budget");
    }
    if budgets.per_run_cost_usd > 0.0 && run_cost_usd >= budgets.per_run_cost_usd {
        return Err("run cost budget exceeded");
    }
    if budgets.per_day_tokens > 0 && (today.total_tokens.max(0) as u64) >= budgets.per_day_tokens {
        return Err("daily token budget exceeded");
    }
    if budgets.per_day_cost_usd > 0.0 && today.cost_usd >= budgets.per_day_cost_usd {
        return Err("daily cost budget exceeded");
    }
    Ok(())
}

/// Calculates USD cost from an explicit upstream cost or the configured per-model price table.
/// Returns `None` ("price unknown") when the model is absent from the price table.
pub fn calculate_cost_usd(
    prices: &HashMap<String, ModelPrice>,
    model: &str,
    prompt_tok: u64,
    comp_tok: u64,
    explicit_cost: Option<f64>,
) -> Option<f64> {
    if let Some(c) = explicit_cost {
        if c.is_finite() && c >= 0.0 {
            return Some(c);
        }
    }
    let key = model.trim().to_ascii_lowercase();
    let price = prices.get(&key)?;
    Some(
        (prompt_tok as f64 / 1_000_000.0) * price.input_per_million
            + (comp_tok as f64 / 1_000_000.0) * price.output_per_million,
    )
}

pub async fn query_usage_report(
    db: &SqlitePool,
    user_id: i64,
    is_admin: bool,
) -> AppResult<UsageReport> {
    let budgets = load_budgets(db).await;
    let today = user_today_usage(db, user_id, now_ms()).await?;

    let user_rows = if is_admin {
        sqlx::query(
            "SELECT r.user_id, COALESCE(u.username, 'unknown') AS username,
                    COALESCE(SUM(r.input_tokens), 0) AS in_tok,
                    COALESCE(SUM(r.output_tokens), 0) AS out_tok,
                    COALESCE(SUM(r.cost_usd), 0.0) AS cost_usd,
                    COUNT(*) AS runs
             FROM ops_runs r
             LEFT JOIN users u ON u.id = r.user_id
             GROUP BY r.user_id
             ORDER BY (in_tok + out_tok) DESC
             LIMIT 50",
        )
        .fetch_all(db)
        .await?
    } else {
        sqlx::query(
            "SELECT r.user_id, COALESCE(u.username, 'unknown') AS username,
                    COALESCE(SUM(r.input_tokens), 0) AS in_tok,
                    COALESCE(SUM(r.output_tokens), 0) AS out_tok,
                    COALESCE(SUM(r.cost_usd), 0.0) AS cost_usd,
                    COUNT(*) AS runs
             FROM ops_runs r
             LEFT JOIN users u ON u.id = r.user_id
             WHERE r.user_id = ?
             GROUP BY r.user_id",
        )
        .bind(user_id)
        .fetch_all(db)
        .await?
    };

    let by_user = user_rows
        .iter()
        .map(|r| {
            let i: i64 = r.get("in_tok");
            let o: i64 = r.get("out_tok");
            UserUsageRow {
                user_id: r.get("user_id"),
                username: r.get("username"),
                input_tokens: i,
                output_tokens: o,
                total_tokens: i + o,
                cost_usd: r.get("cost_usd"),
                runs: r.get("runs"),
            }
        })
        .collect();

    let since = now_ms() - 14 * 86_400_000;
    let day_rows = if is_admin {
        sqlx::query(
            "SELECT strftime('%Y-%m-%d', created_at / 1000, 'unixepoch') AS day,
                    COALESCE(SUM(input_tokens), 0) AS in_tok,
                    COALESCE(SUM(output_tokens), 0) AS out_tok,
                    COALESCE(SUM(cost_usd), 0.0) AS cost_usd,
                    COUNT(*) AS runs
             FROM ops_runs
             WHERE created_at >= ?
             GROUP BY day
             ORDER BY day DESC",
        )
        .bind(since)
        .fetch_all(db)
        .await?
    } else {
        sqlx::query(
            "SELECT strftime('%Y-%m-%d', created_at / 1000, 'unixepoch') AS day,
                    COALESCE(SUM(input_tokens), 0) AS in_tok,
                    COALESCE(SUM(output_tokens), 0) AS out_tok,
                    COALESCE(SUM(cost_usd), 0.0) AS cost_usd,
                    COUNT(*) AS runs
             FROM ops_runs
             WHERE user_id = ? AND created_at >= ?
             GROUP BY day
             ORDER BY day DESC",
        )
        .bind(user_id)
        .bind(since)
        .fetch_all(db)
        .await?
    };

    let by_day = day_rows
        .iter()
        .map(|r| {
            let i: i64 = r.get("in_tok");
            let o: i64 = r.get("out_tok");
            DayUsageRow {
                day: r.get("day"),
                input_tokens: i,
                output_tokens: o,
                total_tokens: i + o,
                cost_usd: r.get("cost_usd"),
                runs: r.get("runs"),
            }
        })
        .collect();

    let run_rows = if is_admin {
        sqlx::query(
            "SELECT id, user_id, node_id, conversation_id, model, status,
                    input_tokens, output_tokens, cost_usd, created_at
             FROM ops_runs
             ORDER BY created_at DESC LIMIT 20",
        )
        .fetch_all(db)
        .await?
    } else {
        sqlx::query(
            "SELECT id, user_id, node_id, conversation_id, model, status,
                    input_tokens, output_tokens, cost_usd, created_at
             FROM ops_runs
             WHERE user_id = ?
             ORDER BY created_at DESC LIMIT 20",
        )
        .bind(user_id)
        .fetch_all(db)
        .await?
    };

    let recent_runs = run_rows
        .iter()
        .map(|r| {
            let i: i64 = r.get("input_tokens");
            let o: i64 = r.get("output_tokens");
            let model: String = r.get("model");
            let cost_usd: f64 = r.get("cost_usd");
            let price_status = if model_has_price(&default_model_prices(), &model) || cost_usd > 0.0
            {
                "known".to_string()
            } else {
                "price unknown".to_string()
            };
            RunUsageRow {
                id: r.get("id"),
                user_id: r.get("user_id"),
                node_id: r.get("node_id"),
                conversation_id: r.get("conversation_id"),
                model,
                status: r.get("status"),
                input_tokens: i,
                output_tokens: o,
                total_tokens: i + o,
                cost_usd,
                price_status,
                created_at: r.get("created_at"),
            }
        })
        .collect();

    Ok(UsageReport {
        budgets,
        today,
        by_user,
        by_day,
        recent_runs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_enforce_run_and_daily_caps_and_reject_unknown_price() {
        let b = UsageBudgets {
            per_run_tokens: 1000,
            per_day_tokens: 5000,
            per_run_cost_usd: 0.50,
            per_day_cost_usd: 2.00,
        };
        let ok_today = UsageBucket {
            total_tokens: 1200,
            cost_usd: 0.40,
            ..Default::default()
        };
        assert!(check_budgets(&b, 500, 0.10, &ok_today, true).is_ok());
        assert_eq!(
            check_budgets(&b, 500, 0.10, &ok_today, false),
            Err("model price unknown; cannot enforce cost budget")
        );
        assert_eq!(
            check_budgets(&b, 1000, 0.10, &ok_today, true),
            Err("run token budget exceeded")
        );
        assert_eq!(
            check_budgets(&b, 500, 0.50, &ok_today, true),
            Err("run cost budget exceeded")
        );
        let full_day_tok = UsageBucket {
            total_tokens: 5000,
            cost_usd: 0.40,
            ..Default::default()
        };
        assert_eq!(
            check_budgets(&b, 500, 0.10, &full_day_tok, true),
            Err("daily token budget exceeded")
        );
        let full_day_cost = UsageBucket {
            total_tokens: 1000,
            cost_usd: 2.00,
            ..Default::default()
        };
        assert_eq!(
            check_budgets(&b, 500, 0.10, &full_day_cost, true),
            Err("daily cost budget exceeded")
        );
        let tok_only = UsageBudgets {
            per_run_cost_usd: 0.0,
            per_day_cost_usd: 0.0,
            ..b
        };
        assert!(check_budgets(&tok_only, 500, 0.0, &ok_today, false).is_ok());
    }

    #[test]
    fn price_table_calculates_gateway_cost_and_returns_none_when_unknown() {
        let prices = default_model_prices();
        assert_eq!(
            calculate_cost_usd(&prices, "deepseek-chat", 1000, 1000, Some(0.123)),
            Some(0.123)
        );
        assert_eq!(
            calculate_cost_usd(&prices, "opencode/glm-5.3-flash-free", 10_000, 5_000, None),
            Some(0.0)
        );
        let flash = calculate_cost_usd(&prices, "deepseek-v4.1-flash", 1_000_000, 1_000_000, None)
            .expect("deepseek-v4.1-flash has default price");
        assert!((flash - 0.42).abs() < 1e-6);
        assert_eq!(
            calculate_cost_usd(&prices, "unpriced-custom-model", 10_000, 10_000, None),
            None
        );
    }
}
