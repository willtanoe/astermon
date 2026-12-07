//! Configuration loading.
//!
//! Precedence (lowest to highest): built-in defaults -> TOML config file ->
//! `ASTERMON_*` environment variables -> explicit CLI flags (applied by the caller).
//!
//! Example `/etc/astermon-hub/astermon-hub.toml`:
//!
//! ```toml
//! bind = "127.0.0.1:8720"
//! public_url = "https://astermon.example.com"
//! data_dir = "/var/lib/astermon-hub"
//! trusted_proxies = ["127.0.0.1/32", "::1/128"]
//! session_ttl_hours = 168
//! monitor_interval_secs = 5
//! ```

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    str::FromStr,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

/// Documented default per-1M-token USD prices for known models.
/// Models absent from this table report "price unknown" and are blocked when a cost budget is active.
///
/// Sources (checked 2026-12-02):
/// - `deepseek-chat`: DeepSeek API pricing (`https://api-docs.deepseek.com/quick_start/pricing`,
///   cache-miss input $0.27/1M, output $1.10/1M).
/// - `deepseek-reasoner`: DeepSeek API pricing (`https://api-docs.deepseek.com/quick_start/pricing`,
///   cache-miss input $0.55/1M, output $2.19/1M).
/// - `deepseek-v4.1-flash`: estimate, verify against your gateway (gateway-specific model ID;
///   no separate public pricing sheet entry as of 2026-12-02).
/// - `opencode/glm-5.3-flash-free`: OpenCode v1.19.6 bundled free-tier model ($0.00/1M as of 2026-12-02).
pub fn default_model_prices() -> HashMap<String, ModelPrice> {
    HashMap::from([
        (
            "deepseek-v4.1-flash".to_string(),
            ModelPrice {
                input_per_million: 0.14,
                output_per_million: 0.28,
            },
        ),
        (
            "deepseek-chat".to_string(),
            ModelPrice {
                input_per_million: 0.27,
                output_per_million: 1.10,
            },
        ),
        (
            "deepseek-reasoner".to_string(),
            ModelPrice {
                input_per_million: 0.55,
                output_per_million: 2.19,
            },
        ),
        (
            "opencode/glm-5.3-flash-free".to_string(),
            ModelPrice {
                input_per_million: 0.0,
                output_per_million: 0.0,
            },
        ),
    ])
}

use ipnet::IpNet;
use serde::{Deserialize, Serialize};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/astermon-hub/astermon-hub.toml";
pub const DEFAULT_DATA_DIR: &str = "/var/lib/astermon-hub";
pub const DEFAULT_BIND: &str = "127.0.0.1:8720";
pub const DEFAULT_SESSION_TTL_HOURS: i64 = 168;
pub const DEFAULT_MONITOR_INTERVAL_SECS: u64 = 5;
pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = 8;
pub const DEFAULT_JOB_CONCURRENCY: usize = 2;
pub const DEFAULT_METRICS_RETENTION_DAYS: u32 = 7;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read config file {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config file {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

/// Optional section of the TOML config file. All fields are optional so that
/// configuration files stay forward/backward compatible across releases.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub bind: Option<String>,
    pub public_url: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub trusted_proxies: Option<Vec<String>>,
    pub session_ttl_hours: Option<i64>,
    pub monitor_interval_secs: Option<u64>,
    pub log_level: Option<String>,
    pub db_max_connections: Option<u32>,
    pub secure_cookies: Option<bool>,
    pub job_concurrency: Option<usize>,
    /// Require an operator-provided setup token to create the first admin via
    /// the web UI (`astermon-hub setup-token` prints one). CLI creation always works.
    pub setup_token_required: Option<bool>,
    /// Keep this false unless Astermon is behind a reverse proxy you control.
    pub trust_forwarded_headers: Option<bool>,
    /// Optional ops approval hardening flags (both default false for single-approver one-click).
    pub require_reauth_for_high_risk: Option<bool>,
    pub require_second_approver_for_high_risk: Option<bool>,
    pub alert_webhook_url: Option<String>,
    pub llm_env_path: Option<PathBuf>,
    pub model_prices: Option<HashMap<String, ModelPrice>>,
    /// Node release update channel: `"stable"` (default) or `"rc"`.
    pub update_channel: Option<String>,
    pub update_repo: Option<String>,
    pub update_api_base: Option<String>,
    pub release_check_enabled: Option<bool>,
    pub metrics_retention_days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateChannel {
    #[default]
    Stable,
    Rc,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Rc => "rc",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" | "" => Ok(Self::Stable),
            "rc" => Ok(Self::Rc),
            other => Err(ConfigError::Invalid(format!(
                "invalid update_channel '{other}': expected 'stable' or 'rc'"
            ))),
        }
    }
}

/// Fully resolved configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub public_url: Option<String>,
    pub data_dir: PathBuf,
    pub trusted_proxies: Vec<IpNet>,
    pub session_ttl_hours: i64,
    pub monitor_interval_secs: u64,
    pub log_level: String,
    pub db_max_connections: u32,
    pub secure_cookies: bool,
    pub job_concurrency: usize,
    pub setup_token_required: bool,
    pub trust_forwarded_headers: bool,
    pub require_reauth_for_high_risk: bool,
    pub require_second_approver_for_high_risk: bool,
    pub alert_webhook_url: Option<String>,
    pub llm_env_path: PathBuf,
    pub model_prices: HashMap<String, ModelPrice>,
    pub update_channel: UpdateChannel,
    pub update_repo: String,
    pub update_api_base: String,
    pub release_check_enabled: bool,
    pub metrics_retention_days: u32,
    /// Config file that was actually loaded, if any.
    pub loaded_from: Option<PathBuf>,
}

impl Config {
    /// Resolve configuration from the default locations and environment.
    pub fn load(explicit_path: Option<&Path>) -> Result<Self, ConfigError> {
        let path = Self::resolve_path(explicit_path);
        let file = match &path {
            Some(p) => {
                let text = std::fs::read_to_string(p).map_err(|source| ConfigError::Read {
                    path: p.clone(),
                    source,
                })?;
                let parsed: FileConfig =
                    toml::from_str(&text).map_err(|source| ConfigError::Parse {
                        path: p.clone(),
                        source,
                    })?;
                Some(parsed)
            }
            None => None,
        };
        Self::from_parts(path, file.unwrap_or_default(), |k| std::env::var(k).ok())
    }

    fn resolve_path(explicit: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = explicit {
            return Some(p.to_path_buf());
        }
        if let Some(p) = non_empty_env("ASTERMON_CONFIG") {
            return Some(PathBuf::from(p));
        }
        let default = PathBuf::from(DEFAULT_CONFIG_PATH);
        if default.exists() {
            Some(default)
        } else {
            None
        }
    }

    /// Build a config from a parsed file + an environment lookup.
    /// `env` is injectable for tests.
    pub fn from_parts(
        loaded_from: Option<PathBuf>,
        file: FileConfig,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let get_str = |file_field: Option<String>, env_key: &str| -> Option<String> {
            non_empty_env_in(&env, env_key).or(file_field)
        };
        let get_parsed = |file_field: Option<String>,
                          env_key: &str,
                          what: &str|
         -> Result<Option<String>, ConfigError> {
            let raw = get_str(file_field, env_key);
            if let Some(v) = &raw {
                if v.trim().is_empty() {
                    return Err(ConfigError::Invalid(format!("{env_key} cannot be empty")));
                }
                let _ = what;
            }
            Ok(raw)
        };

        let bind_raw = get_parsed(file.bind, "ASTERMON_BIND", "socket address")?
            .unwrap_or_else(|| DEFAULT_BIND.to_string());
        let bind = SocketAddr::from_str(&bind_raw)
            .map_err(|e| ConfigError::Invalid(format!("invalid bind address {bind_raw:?}: {e}")))?;

        let public_url = get_str(file.public_url, "ASTERMON_PUBLIC_URL")
            .map(|u| u.trim_end_matches('/').to_string());
        if let Some(url) = &public_url {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err(ConfigError::Invalid(format!(
                    "public_url must start with http:// or https://, got {url:?}"
                )));
            }
        }

        let data_dir = get_str(
            file.data_dir.map(|p| p.display().to_string()),
            "ASTERMON_DATA_DIR",
        )
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));

        let trusted_raw = get_str(
            file.trusted_proxies.map(|v| v.join(",")),
            "ASTERMON_TRUSTED_PROXIES",
        );
        let mut trusted_proxies = Vec::new();
        if let Some(raw) = trusted_raw {
            for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let net = IpNet::from_str(part).map_err(|e| {
                    ConfigError::Invalid(format!("invalid trusted proxy CIDR {part:?}: {e}"))
                })?;
                trusted_proxies.push(net);
            }
        }

        let session_ttl_hours =
            parse_env_num(&env, "ASTERMON_SESSION_TTL_HOURS", file.session_ttl_hours)?
                .unwrap_or(DEFAULT_SESSION_TTL_HOURS);
        if !(1..=24 * 365).contains(&session_ttl_hours) {
            return Err(ConfigError::Invalid(
                "session_ttl_hours must be between 1 and 8760".into(),
            ));
        }

        let monitor_interval_secs = parse_env_num(
            &env,
            "ASTERMON_MONITOR_INTERVAL_SECS",
            file.monitor_interval_secs,
        )?
        .unwrap_or(DEFAULT_MONITOR_INTERVAL_SECS);
        if !(1..=300).contains(&monitor_interval_secs) {
            return Err(ConfigError::Invalid(
                "monitor_interval_secs must be between 1 and 300".into(),
            ));
        }

        let log_level =
            get_str(file.log_level, "ASTERMON_LOG_LEVEL").unwrap_or_else(|| "info".into());

        let db_max_connections =
            parse_env_num(&env, "ASTERMON_DB_MAX_CONNECTIONS", file.db_max_connections)?
                .unwrap_or(DEFAULT_DB_MAX_CONNECTIONS);
        if !(1..=64).contains(&db_max_connections) {
            return Err(ConfigError::Invalid(
                "db_max_connections must be between 1 and 64".into(),
            ));
        }

        let secure_cookies = parse_env_bool(&env, "ASTERMON_SECURE_COOKIES", file.secure_cookies)?
            .unwrap_or_else(|| {
                public_url
                    .as_deref()
                    .is_some_and(|u| u.starts_with("https://"))
            });

        let job_concurrency =
            parse_env_num(&env, "ASTERMON_JOB_CONCURRENCY", file.job_concurrency)?
                .unwrap_or(DEFAULT_JOB_CONCURRENCY);
        if !(1..=8).contains(&job_concurrency) {
            return Err(ConfigError::Invalid(
                "job_concurrency must be between 1 and 8".into(),
            ));
        }

        // Safe default: the first-run web setup requires an operator-generated
        // token unless an operator explicitly opts out. This prevents the first
        // visitor of a public deployment from taking over the installation.
        let setup_token_required = parse_env_bool(
            &env,
            "ASTERMON_SETUP_TOKEN_REQUIRED",
            file.setup_token_required,
        )?
        .unwrap_or(true);

        let trust_forwarded_headers = parse_env_bool(
            &env,
            "ASTERMON_TRUST_FORWARDED_HEADERS",
            file.trust_forwarded_headers,
        )?
        .unwrap_or(!trusted_proxies.is_empty());

        let require_reauth_for_high_risk = parse_env_bool(
            &env,
            "ASTERMON_REQUIRE_REAUTH_FOR_HIGH_RISK",
            file.require_reauth_for_high_risk,
        )?
        .unwrap_or(false);

        let require_second_approver_for_high_risk = parse_env_bool(
            &env,
            "ASTERMON_REQUIRE_SECOND_APPROVER_FOR_HIGH_RISK",
            file.require_second_approver_for_high_risk,
        )?
        .unwrap_or(false);

        let alert_webhook_url = env("ASTERMON_ALERT_WEBHOOK_URL")
            .or(file.alert_webhook_url)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let llm_env_path = env("ASTERMON_LLM_ENV_PATH")
            .map(PathBuf::from)
            .or(file.llm_env_path)
            .unwrap_or_else(|| PathBuf::from("/etc/astermon-hub/llm.env"));

        let mut model_prices = default_model_prices();
        if let Some(file_prices) = file.model_prices {
            for (k, v) in file_prices {
                model_prices.insert(k.trim().to_ascii_lowercase(), v);
            }
        }
        if let Some(raw_json) = env("ASTERMON_MODEL_PRICES_JSON") {
            let parsed: HashMap<String, ModelPrice> =
                serde_json::from_str(&raw_json).map_err(|e| {
                    ConfigError::Invalid(format!("invalid ASTERMON_MODEL_PRICES_JSON: {e}"))
                })?;
            for (k, v) in parsed {
                model_prices.insert(k.trim().to_ascii_lowercase(), v);
            }
        }

        let update_channel_raw = get_str(file.update_channel, "ASTERMON_UPDATE_CHANNEL")
            .unwrap_or_else(|| "stable".into());
        let update_channel = UpdateChannel::parse(&update_channel_raw)?;
        let update_repo = get_str(file.update_repo, "ASTERMON_UPDATE_REPO")
            .unwrap_or_else(|| "willtanoe/astermon".into());
        let update_api_base = get_str(file.update_api_base, "ASTERMON_UPDATE_API_BASE")
            .unwrap_or_else(|| "https://api.github.com".into());
        let release_check_enabled = parse_env_bool(
            &env,
            "ASTERMON_RELEASE_CHECK_ENABLED",
            file.release_check_enabled,
        )?
        .unwrap_or(true);
        let metrics_retention_days = parse_env_num(
            &env,
            "ASTERMON_METRICS_RETENTION_DAYS",
            file.metrics_retention_days,
        )?
        .unwrap_or(DEFAULT_METRICS_RETENTION_DAYS)
        .clamp(1, 30);

        if data_dir.as_os_str().is_empty() {
            return Err(ConfigError::Invalid("data_dir must not be empty".into()));
        }

        Ok(Self {
            bind,
            public_url,
            data_dir,
            trusted_proxies,
            session_ttl_hours,
            monitor_interval_secs,
            log_level,
            db_max_connections,
            secure_cookies,
            job_concurrency,
            setup_token_required,
            trust_forwarded_headers,
            require_reauth_for_high_risk,
            require_second_approver_for_high_risk,
            alert_webhook_url,
            llm_env_path,
            model_prices,
            update_channel,
            update_repo,
            update_api_base,
            release_check_enabled,
            metrics_retention_days,
            loaded_from,
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("astermon-hub.db")
    }
    pub fn backup_dir(&self) -> PathBuf {
        self.data_dir.join("backups")
    }
    pub fn apps_dir(&self) -> PathBuf {
        self.data_dir.join("apps")
    }
    pub fn secret_path(&self) -> PathBuf {
        self.data_dir.join("secret.key")
    }
    pub fn ops_hub_key_path(&self) -> PathBuf {
        self.data_dir.join("ops_hub.key")
    }
    pub fn node_updates_dir(&self) -> PathBuf {
        self.data_dir.join("node-updates")
    }

    /// Create all directories with restrictive permissions where possible.
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        for dir in [
            self.data_dir.clone(),
            self.backup_dir(),
            self.apps_dir(),
            self.node_updates_dir(),
        ] {
            std::fs::create_dir_all(&dir)?;
        }
        let _ = std::fs::set_permissions(&self.data_dir, std::fs::Permissions::from_mode(0o750));
        Ok(())
    }
}

impl FileConfig {
    /// Parse a TOML config file body.
    pub fn from_toml_str(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    non_empty_env_in(&|k| std::env::var(k).ok(), key)
}

fn non_empty_env_in(env: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    env(key).filter(|v| !v.trim().is_empty())
}

fn parse_env_num<T>(
    env: &impl Fn(&str) -> Option<String>,
    key: &str,
    file_value: Option<T>,
) -> Result<Option<T>, ConfigError>
where
    T: FromStr + Copy,
    T::Err: std::fmt::Display,
{
    if let Some(raw) = env(key).filter(|v| !v.trim().is_empty()) {
        return raw
            .trim()
            .parse::<T>()
            .map(Some)
            .map_err(|e| ConfigError::Invalid(format!("invalid {key}={raw:?}: {e}")));
    }
    Ok(file_value)
}

fn parse_env_bool(
    env: &impl Fn(&str) -> Option<String>,
    key: &str,
    file_value: Option<bool>,
) -> Result<Option<bool>, ConfigError> {
    if let Some(raw) = env(key).filter(|v| !v.trim().is_empty()) {
        let normalized = raw.trim().to_ascii_lowercase();
        let val = match normalized.as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            other => {
                return Err(ConfigError::Invalid(format!(
                    "invalid {key}={other:?}: expected true/false"
                )))
            }
        };
        return Ok(Some(val));
    }
    Ok(file_value)
}

/// Basic sanity checks used by `astermon-hub doctor`.
pub fn warnings(cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    if cfg.public_url.is_none() {
        out.push(
            "public_url is not set; secure cookies will be disabled unless explicitly enabled"
                .into(),
        );
    }
    if cfg.bind.ip().is_unspecified() && cfg.trusted_proxies.is_empty() {
        out.push(
            "bind address is reachable from the network but no trusted proxies are configured; \
             make sure a firewall restricts access"
                .into(),
        );
    }
    if !cfg.secure_cookies && cfg.public_url.as_deref() == Some("https://") {
        out.push("secure_cookies is disabled while public_url is HTTPS".into());
    }
    out
}

/// Serialize a config to TOML; used by the installer/doctor to render examples.
pub fn to_toml_example(cfg: &Config) -> String {
    #[derive(Serialize)]
    struct Example<'a> {
        bind: String,
        public_url: Option<&'a str>,
        data_dir: String,
        trusted_proxies: Vec<String>,
        session_ttl_hours: i64,
        monitor_interval_secs: u64,
        log_level: &'a str,
        db_max_connections: u32,
        secure_cookies: bool,
        job_concurrency: usize,
        setup_token_required: bool,
        trust_forwarded_headers: bool,
    }
    let ex = Example {
        bind: cfg.bind.to_string(),
        public_url: cfg.public_url.as_deref(),
        data_dir: cfg.data_dir.display().to_string(),
        trusted_proxies: cfg.trusted_proxies.iter().map(|n| n.to_string()).collect(),
        session_ttl_hours: cfg.session_ttl_hours,
        monitor_interval_secs: cfg.monitor_interval_secs,
        log_level: &cfg.log_level,
        db_max_connections: cfg.db_max_connections,
        secure_cookies: cfg.secure_cookies,
        job_concurrency: cfg.job_concurrency,
        setup_token_required: cfg.setup_token_required,
        trust_forwarded_headers: cfg.trust_forwarded_headers,
    };
    let body = toml::to_string_pretty(&ex).unwrap_or_default();
    format!(
        "# Astermon configuration — see https://github.com/willtanoe/astermon/blob/main/docs/CONFIGURATION.md\n{body}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn defaults_are_valid() {
        let cfg = Config::from_parts(None, FileConfig::default(), no_env).unwrap();
        assert_eq!(cfg.bind, "127.0.0.1:8720".parse().unwrap());
        assert_eq!(cfg.data_dir, PathBuf::from(DEFAULT_DATA_DIR));
        assert!(!cfg.secure_cookies);
    }

    #[test]
    fn env_overrides_file() {
        let file = FileConfig::from_toml_str(
            r#"
            bind = "127.0.0.1:9000"
            log_level = "warn"
            "#,
        )
        .unwrap();
        let env = |k: &str| match k {
            "ASTERMON_BIND" => Some("0.0.0.0:8721".into()),
            _ => None,
        };
        let cfg = Config::from_parts(None, file, env).unwrap();
        assert_eq!(cfg.bind, "0.0.0.0:8721".parse().unwrap());
        assert_eq!(cfg.log_level, "warn");
    }

    #[test]
    fn ensure_dirs_keeps_the_traverse_bit_for_the_package_shell_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::from_parts(
            None,
            FileConfig {
                data_dir: Some(dir.path().join("data")),
                ..Default::default()
            },
            no_env,
        )
        .unwrap();
        cfg.ensure_dirs().unwrap();
        let mode = std::fs::metadata(dir.path().join("data"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o750);
    }

    #[test]
    fn setup_token_required_by_default() {
        let cfg = Config::from_parts(None, FileConfig::default(), no_env).unwrap();
        assert!(cfg.setup_token_required);
        let env = |k: &str| match k {
            "ASTERMON_SETUP_TOKEN_REQUIRED" => Some("false".into()),
            _ => None,
        };
        let cfg = Config::from_parts(None, FileConfig::default(), env).unwrap();
        assert!(!cfg.setup_token_required);
    }

    #[test]
    fn secure_cookies_auto_for_https() {
        let env = |k: &str| match k {
            "ASTERMON_PUBLIC_URL" => Some("https://astermon.example.com".into()),
            _ => None,
        };
        let cfg = Config::from_parts(None, FileConfig::default(), env).unwrap();
        assert!(cfg.secure_cookies);
        assert_eq!(
            cfg.public_url.as_deref(),
            Some("https://astermon.example.com")
        );
    }

    #[test]
    fn rejects_bad_cidr() {
        let env = |k: &str| match k {
            "ASTERMON_TRUSTED_PROXIES" => Some("not-a-cidr".into()),
            _ => None,
        };
        assert!(Config::from_parts(None, FileConfig::default(), env).is_err());
    }

    #[test]
    fn rejects_out_of_range_interval() {
        let env = |k: &str| match k {
            "ASTERMON_MONITOR_INTERVAL_SECS" => Some("0".into()),
            _ => None,
        };
        assert!(Config::from_parts(None, FileConfig::default(), env).is_err());
    }

    #[test]
    fn toml_roundtrip_example_parses() {
        let cfg = Config::from_parts(None, FileConfig::default(), no_env).unwrap();
        let text = to_toml_example(&cfg);
        let parsed: FileConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed.bind.as_deref(), Some(DEFAULT_BIND));
    }
}
