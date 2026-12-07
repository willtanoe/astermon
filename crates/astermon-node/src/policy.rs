//! Fail-closed local node policy (`policy.toml`).

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
};

use astermon_proto::envelope::tool_spec;
use serde::Deserialize;
use thiserror::Error;

pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const HARD_MAX_OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("failed to read policy file {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("invalid policy TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("unknown tool in allowed_tools: {0}")]
    UnknownTool(String),
    #[error("invalid IP/CIDR in protected_ips: {0}")]
    InvalidProtectedIp(String),
    #[error("allowed_config_paths entries must be absolute paths: {0}")]
    RelativeConfigPath(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    #[serde(default)]
    allowed_tools: Vec<String>,
    #[serde(default)]
    allowed_units: Vec<String>,
    #[serde(default)]
    status_services: Vec<String>,
    #[serde(default)]
    allowed_config_paths: Vec<String>,
    #[serde(default)]
    protected_ips: Vec<String>,
    #[serde(default)]
    max_output_bytes: Option<usize>,
    #[serde(default)]
    sudo_systemctl: bool,
    #[serde(default)]
    sudo_firewall: bool,
    #[serde(default)]
    allow_self_update: bool,
}

#[derive(Debug, Clone)]
pub enum ProtectedNet {
    Ip(IpAddr),
    Ipv4Cidr { net: u32, mask: u32 },
}

impl ProtectedNet {
    pub fn parse(raw: &str) -> Result<Self, PolicyError> {
        let s = raw.trim();
        if let Some((ip_s, prefix_s)) = s.split_once('/') {
            let ip: Ipv4Addr = ip_s
                .parse()
                .map_err(|_| PolicyError::InvalidProtectedIp(s.to_string()))?;
            let prefix: u32 = prefix_s
                .parse()
                .map_err(|_| PolicyError::InvalidProtectedIp(s.to_string()))?;
            if prefix > 32 {
                return Err(PolicyError::InvalidProtectedIp(s.to_string()));
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            Ok(Self::Ipv4Cidr {
                net: u32::from(ip) & mask,
                mask,
            })
        } else {
            let ip: IpAddr = s
                .parse()
                .map_err(|_| PolicyError::InvalidProtectedIp(s.to_string()))?;
            Ok(Self::Ip(ip))
        }
    }

    pub fn matches_target(&self, target: &str) -> bool {
        if let Some((t_ip_s, t_prefix_s)) = target.split_once('/') {
            let Ok(t_ip) = t_ip_s.parse::<Ipv4Addr>() else {
                return false;
            };
            let Ok(t_prefix) = t_prefix_s.parse::<u32>() else {
                return false;
            };
            if t_prefix > 32 {
                return false;
            }
            let t_mask = if t_prefix == 0 {
                0
            } else {
                u32::MAX << (32 - t_prefix)
            };
            let t_net = u32::from(t_ip) & t_mask;
            match self {
                Self::Ip(IpAddr::V4(p)) => (u32::from(*p) & t_mask) == t_net,
                Self::Ip(IpAddr::V6(_)) => false,
                Self::Ipv4Cidr { net, mask } => {
                    let common = t_mask & *mask;
                    (t_net & common) == (*net & common)
                }
            }
        } else {
            let Ok(t_ip) = target.parse::<IpAddr>() else {
                return false;
            };
            match self {
                Self::Ip(p) => *p == t_ip,
                Self::Ipv4Cidr { net, mask } => match t_ip {
                    IpAddr::V4(v4) => (u32::from(v4) & *mask) == *net,
                    IpAddr::V6(_) => false,
                },
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    allowed_tools: HashSet<String>,
    allowed_units: HashSet<String>,
    status_services: HashSet<String>,
    allowed_config_paths: Vec<PathBuf>,
    protected_nets: Vec<ProtectedNet>,
    max_output_bytes: usize,
    pub sudo_systemctl: bool,
    pub sudo_firewall: bool,
    pub allow_self_update: bool,
}

impl Policy {
    pub fn deny_all() -> Self {
        Self {
            allowed_tools: HashSet::new(),
            allowed_units: HashSet::new(),
            status_services: HashSet::new(),
            allowed_config_paths: Vec::new(),
            protected_nets: Vec::new(),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            sudo_systemctl: false,
            sudo_firewall: false,
            allow_self_update: false,
        }
    }

    pub fn load(path: &Path) -> Result<Self, PolicyError> {
        let raw = std::fs::read_to_string(path).map_err(|source| PolicyError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_toml_str(&raw)
    }

    pub fn from_toml_str(raw: &str) -> Result<Self, PolicyError> {
        let parsed: PolicyFile = toml::from_str(raw)?;
        let mut allowed_tools = HashSet::new();
        for tool in parsed.allowed_tools {
            if tool_spec(&tool).is_none() {
                return Err(PolicyError::UnknownTool(tool));
            }
            allowed_tools.insert(tool);
        }

        let mut allowed_units = HashSet::new();
        for u in parsed.allowed_units {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                allowed_units.insert(trimmed.to_string());
                if !trimmed.contains('.') {
                    allowed_units.insert(format!("{trimmed}.service"));
                }
            }
        }

        let mut status_services = HashSet::new();
        for u in parsed.status_services {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                status_services.insert(trimmed.to_string());
                if !trimmed.contains('.') {
                    status_services.insert(format!("{trimmed}.service"));
                }
            }
        }

        let mut allowed_config_paths = Vec::new();
        for p in parsed.allowed_config_paths {
            let pb = PathBuf::from(&p);
            if !pb.is_absolute() {
                return Err(PolicyError::RelativeConfigPath(p));
            }
            allowed_config_paths.push(pb);
        }

        let mut protected_nets = Vec::new();
        for ip in parsed.protected_ips {
            protected_nets.push(ProtectedNet::parse(&ip)?);
        }

        let max_output_bytes = parsed
            .max_output_bytes
            .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
            .clamp(1024, HARD_MAX_OUTPUT_BYTES);

        Ok(Self {
            allowed_tools,
            allowed_units,
            status_services,
            allowed_config_paths,
            protected_nets,
            max_output_bytes,
            sudo_systemctl: parsed.sudo_systemctl,
            sudo_firewall: parsed.sudo_firewall,
            allow_self_update: parsed.allow_self_update,
        })
    }

    pub fn allowed_tools_list(&self) -> Vec<String> {
        let mut out: Vec<String> = self.allowed_tools.iter().cloned().collect();
        out.sort();
        out
    }

    pub fn is_status_service(&self, unit: &str) -> bool {
        self.status_services.contains(unit)
    }

    pub fn status_services_list(&self) -> Vec<String> {
        let mut out: Vec<String> = self.status_services.iter().cloned().collect();
        out.sort();
        out
    }

    pub fn allows_tool(&self, tool: &str) -> bool {
        if tool == "node.self_update" {
            return self.allow_self_update;
        }
        tool_spec(tool).is_some() && self.allowed_tools.contains(tool)
    }

    pub fn allows_mutate_unit(&self, unit: &str) -> bool {
        if is_protected_hub_unit(unit) {
            return false;
        }
        if self.allowed_units.contains(unit) {
            return true;
        }
        if !unit.contains('.') && self.allowed_units.contains(&format!("{unit}.service")) {
            return true;
        }
        if let Some(stem) = unit.strip_suffix(".service") {
            if self.allowed_units.contains(stem) {
                return true;
            }
        }
        false
    }

    pub fn allows_config_path(&self, canonical_path: &Path) -> bool {
        if self.allowed_config_paths.is_empty() {
            return false;
        }
        self.allowed_config_paths.iter().any(|allowed| {
            let resolved_allowed =
                std::fs::canonicalize(allowed).unwrap_or_else(|_| allowed.clone());
            canonical_path == resolved_allowed || canonical_path.starts_with(&resolved_allowed)
        })
    }

    pub fn is_protected_target(&self, target: &str, dynamic_protected: &[IpAddr]) -> bool {
        if self
            .protected_nets
            .iter()
            .any(|net| net.matches_target(target))
        {
            return true;
        }
        dynamic_protected
            .iter()
            .any(|ip| ProtectedNet::Ip(*ip).matches_target(target))
    }

    pub fn max_output_bytes(&self) -> usize {
        self.max_output_bytes
    }
}

/// Returns `true` if `unit` targets any protected Astermon control-plane unit
/// (`astermon-hub`, `astermon-node`, `astermon-opencode-sidecar`, `astermon-hub-backup`,
/// plus legacy `astermon` and `astermon-backup` names for defense-in-depth),
/// normalizing paths, case, `@` template suffixes, and unit type suffixes.
pub fn is_protected_hub_unit(unit: &str) -> bool {
    let trimmed = unit.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains('/')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_whitespace())
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    let no_ext = base
        .strip_suffix(".service")
        .or_else(|| base.strip_suffix(".socket"))
        .or_else(|| base.strip_suffix(".timer"))
        .or_else(|| base.strip_suffix(".target"))
        .or_else(|| base.strip_suffix(".slice"))
        .or_else(|| base.strip_suffix(".scope"))
        .unwrap_or(base);
    let stem = no_ext.split('@').next().unwrap_or(no_ext);
    matches!(
        stem,
        "astermon"
            | "astermon-backup"
            | "astermon-hub"
            | "astermon-node"
            | "astermon-opencode-sidecar"
            | "astermon-hub-backup"
    )
}
