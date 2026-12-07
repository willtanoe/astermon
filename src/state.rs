//! Shared application state handed to every handler.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sqlx::SqlitePool;

use crate::{
    auth::rate_limit::RateLimiter,
    config::Config,
    db,
    error::{AppError, AppResult},
    events::EventBus,
    jobs::JobManager,
    secrets::Secrets,
};

/// Everything a request handler may need. Cheap to clone (all fields are `Arc`
/// or pool handles).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: SqlitePool,
    pub secrets: Arc<Secrets>,
    pub events: EventBus,
    pub jobs: Arc<JobManager>,
    pub monitor: Arc<crate::monitor::Monitor>,
    pub started_at: i64,
    pub login_ip_limiter: Arc<RateLimiter>,
    pub login_user_limiter: Arc<RateLimiter>,
    pub ops_run_limiter: Arc<RateLimiter>,
    pub ops_enroll_limiter: Arc<RateLimiter>,
    pub hub_keys: Arc<crate::ops::hub_keys::HubKeys>,
    pub node_registry: crate::ops::wss::NodeRegistry,
    pub run_tokens: crate::ops::mcp::RunTokenRegistry,
    pub approval_waiters: crate::ops::mcp::ApprovalWaiters,
    pub run_engine: crate::ops::run_engine::RunEngine,
    pub node_updates: crate::ops::node_updates::NodeUpdateCache,
}

impl AppState {
    /// Build the full state: directories, database, secrets, subsystems.
    pub async fn new(config: Config) -> AppResult<Self> {
        config
            .ensure_dirs()
            .map_err(|e| AppError::internal(format!("cannot create directories: {e}")))?;
        let db = db::init(&config).await?;
        let secrets = Secrets::load_or_create(&config.secret_path())
            .map_err(|e| AppError::internal(format!("cannot load server secrets: {e}")))?;
        let hub_keys = Arc::new(
            crate::ops::hub_keys::HubKeys::load_or_create(&config.ops_hub_key_path())
                .map_err(|e| AppError::internal(format!("cannot load ops hub key: {e}")))?,
        );
        let node_registry = crate::ops::wss::NodeRegistry::new();
        let run_tokens = crate::ops::mcp::RunTokenRegistry::new();
        let approval_waiters = crate::ops::mcp::ApprovalWaiters::new();
        let run_engine = crate::ops::run_engine::RunEngine::new();
        let events = EventBus::new();
        let jobs = JobManager::new(db.clone(), events.clone(), config.job_concurrency);
        jobs.recover_stale().await?;

        let monitor = crate::monitor::Monitor::new(&config)?;

        let config = Arc::new(config);
        // Background maintenance: retention + session cleanup + monitor sampling.
        spawn_maintenance(
            db.clone(),
            monitor.clone(),
            events.clone(),
            config.monitor_interval_secs,
        );
        let alert_engine = crate::ops::alerts::AlertEngine::new(
            db.clone(),
            events.clone(),
            config.alert_webhook_url.clone(),
        );
        crate::ops::alerts::install(alert_engine.clone());
        crate::ops::alerts::spawn_poller(
            alert_engine.clone(),
            hub_keys.clone(),
            node_registry.clone(),
        );
        crate::ops::audit::spawn_verifier(db.clone(), alert_engine);
        let secrets = Arc::new(secrets);

        let state = Self {
            config,
            db,
            secrets,
            events,
            jobs,
            monitor,
            started_at: now_ms(),
            login_ip_limiter: Arc::new(RateLimiter::new(10, Duration::from_secs(300))),
            login_user_limiter: Arc::new(RateLimiter::new(10, Duration::from_secs(900))),
            ops_run_limiter: Arc::new(RateLimiter::new(20, Duration::from_secs(300))),
            ops_enroll_limiter: Arc::new(RateLimiter::new(10, Duration::from_secs(300))),
            hub_keys,
            node_registry,
            run_tokens,
            approval_waiters,
            run_engine,
            node_updates: crate::ops::node_updates::NodeUpdateCache::new(),
        };
        state.run_engine.recover_stale(&state).await?;
        let _ = crate::ops::nodes::sync_local_node_label(&state.db).await;
        Ok(state)
    }

    pub fn version(&self) -> &'static str {
        crate::VERSION
    }

    pub fn data_dir(&self) -> &PathBuf {
        &self.config.data_dir
    }

    pub fn bind_addr(&self) -> String {
        self.config.bind.to_string()
    }

    /// Public, unauthenticated summary used by `/healthz` and `astermon-hub status`.
    pub fn health_summary(&self) -> serde_json::Value {
        serde_json::json!({
            "status": "ok",
            "version": crate::VERSION,
            "uptimeSecs": now_ms().saturating_sub(self.started_at) / 1000,
            "monitorFresh": self.monitor.is_fresh(),
        })
    }
}

/// Spawn the maintenance timer: monitor sampling, retention pruning, session
/// cleanup. The monitor sampler is process-wide, not per browser tab.
fn spawn_maintenance(
    db: SqlitePool,
    monitor: Arc<crate::monitor::Monitor>,
    events: EventBus,
    interval_secs: u64,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs.max(1)));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tick: u64 = 0;
        loop {
            ticker.tick().await;
            let snapshot = monitor.sample().await;
            events.publish("monitor", snapshot);
            tick = tick.wrapping_add(1);
            // Every ~5 minutes: prune sessions and old rows.
            if tick.is_multiple_of((300 / interval_secs.max(1)).max(1)) {
                if let Err(e) = crate::auth::session::cleanup(&db).await {
                    tracing::warn!(error = %e, "session cleanup failed");
                }
                let audit_days = db::get_setting(&db, "auditRetentionDays")
                    .await
                    .and_then(|v| v.parse::<i64>().ok())
                    .unwrap_or(90);
                if let Err(e) = db::prune_old_rows(&db, audit_days, 30).await {
                    tracing::warn!(error = %e, "retention pruning failed");
                }
            }
        }
    });
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
