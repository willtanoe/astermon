//! Runtime auth hardening settings (`sessionIdleTimeoutMins`,
//! `maxSessionsPerUser`, `loginLockoutThreshold`, `ipAllowlist`) with
//! anti-lockout validation.

use std::{net::IpAddr, str::FromStr};

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::{
    db,
    error::{AppError, AppResult},
};

const SECURITY_SETTING: &str = "auth.security_settings";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct SecuritySettings {
    /// Idle session timeout in minutes (0 = disabled, uses session_ttl_hours).
    pub session_idle_timeout_mins: i64,
    /// Maximum concurrent active sessions per user (0 = unlimited).
    pub max_sessions_per_user: i64,
    /// Failed login attempts before temporary 15-minute lockout (1..=50).
    pub login_lockout_threshold: i64,
    /// Optional CIDR allowlist (e.g. "10.0.0.0/8", "127.0.0.1/32"). Empty = allow all.
    pub ip_allowlist: Vec<String>,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            session_idle_timeout_mins: 0,
            max_sessions_per_user: 0,
            login_lockout_threshold: 5,
            ip_allowlist: Vec::new(),
        }
    }
}

impl SecuritySettings {
    pub fn validate(&mut self, current_client_ip: Option<IpAddr>) -> AppResult<()> {
        if !(0..=43_200).contains(&self.session_idle_timeout_mins) {
            return Err(AppError::bad_request(
                "sessionIdleTimeoutMins must be between 0 and 43200",
            ));
        }
        if !(0..=100).contains(&self.max_sessions_per_user) {
            return Err(AppError::bad_request(
                "maxSessionsPerUser must be between 0 and 100",
            ));
        }
        if !(1..=50).contains(&self.login_lockout_threshold) {
            return Err(AppError::bad_request(
                "loginLockoutThreshold must be between 1 and 50",
            ));
        }

        let mut normalized = Vec::new();
        for raw in &self.ip_allowlist {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let net = parse_cidr_or_ip(trimmed)
                .map_err(|e| AppError::bad_request(format!("invalid CIDR '{trimmed}': {e}")))?;
            normalized.push(net.to_string());
        }
        self.ip_allowlist = normalized;

        if let Some(ip) = current_client_ip {
            if !self.ip_allowlist.is_empty() && !ip_allowed(ip, &self.ip_allowlist) {
                return Err(AppError::bad_request(format!(
                    "IP allowlist would lock out your current IP ({ip}); include it before saving"
                )));
            }
        }
        Ok(())
    }
}

pub fn parse_cidr_or_ip(raw: &str) -> Result<IpNet, String> {
    if let Ok(net) = IpNet::from_str(raw) {
        return Ok(net);
    }
    if let Ok(ip) = IpAddr::from_str(raw) {
        return Ok(IpNet::from(ip));
    }
    Err("expected IPv4/IPv6 address or CIDR (e.g. 10.0.0.0/24)".into())
}

pub fn ip_allowed(ip: IpAddr, allowlist: &[String]) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    allowlist.iter().any(|entry| {
        parse_cidr_or_ip(entry)
            .map(|net| net.contains(&ip))
            .unwrap_or(false)
    })
}

pub async fn load(db: &SqlitePool) -> SecuritySettings {
    db::get_setting(db, SECURITY_SETTING)
        .await
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub async fn save(
    db: &SqlitePool,
    mut settings: SecuritySettings,
    current_client_ip: Option<IpAddr>,
) -> AppResult<SecuritySettings> {
    settings.validate(current_client_ip)?;
    let raw = serde_json::to_string(&settings).map_err(|e| AppError::internal(e.to_string()))?;
    db::set_setting(db, SECURITY_SETTING, &raw).await?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anti_lockout_rejects_allowlist_excluding_current_ip() {
        let mut s = SecuritySettings {
            ip_allowlist: vec!["10.252.244.0/24".into()],
            ..Default::default()
        };
        let outside: IpAddr = "192.168.1.50".parse().unwrap();
        assert!(s.validate(Some(outside)).is_err());

        let inside: IpAddr = "10.252.244.42".parse().unwrap();
        assert!(s.validate(Some(inside)).is_ok());
    }

    #[test]
    fn cidr_or_single_ip_matching() {
        assert!(ip_allowed("192.168.1.1".parse().unwrap(), &[]));
        let list = vec!["127.0.0.1".into(), "10.252.0.0/16".into()];
        assert!(ip_allowed("127.0.0.1".parse().unwrap(), &list));
        assert!(ip_allowed("10.252.244.42".parse().unwrap(), &list));
        assert!(!ip_allowed("8.8.8.8".parse().unwrap(), &list));
    }
}
