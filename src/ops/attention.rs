//! Fleet Attention Engine: hard-coded Release 1 threshold table (`UX.md` Section 4f).

use serde::{Deserialize, Serialize};

use crate::{
    auth::AuthUser,
    db::now_ms,
    error::AppResult,
    ops::{
        approvals,
        fleet_status::{self, FleetNodeSummary},
        rollups,
    },
    state::AppState,
};

/// Single source of truth for Release 1 attention thresholds (`UX.md` Section 4f).
pub struct AttentionThresholds;

impl AttentionThresholds {
    pub const DISK_WARN_PCT: f64 = 80.0;
    pub const DISK_CRIT_PCT: f64 = 90.0;
    pub const DISK_WARN_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
    pub const DISK_WARN_MIN_TOTAL_BYTES_FOR_FREE_FLOOR: u64 = 20 * 1024 * 1024 * 1024; // 20 GiB
    pub const INODE_WARN_PCT: f64 = 80.0;
    pub const INODE_CRIT_PCT: f64 = 90.0;
    pub const MEM_WARN_PCT: f64 = 85.0;
    pub const MEM_CRIT_PCT: f64 = 95.0;
    pub const SWAP_USED_WARN_PCT: f64 = 50.0;
    pub const SWAP_THRASH_CRIT_BPS: f64 = 1_048_576.0; // 1 MiB/s (5-min avg)
    pub const CPU_WARN_PCT: f64 = 85.0; // 5-min avg
    pub const CPU_CRIT_PCT: f64 = 95.0; // 5-min avg
    pub const LOAD_PER_CORE_WARN: f64 = 1.0;
    pub const LOAD_PER_CORE_CRIT: f64 = 2.0;
    pub const STALE_SECS: i64 = 45;
    pub const OFFLINE_SECS: i64 = 90;

    pub fn public() -> PublicThresholds {
        PublicThresholds {
            disk_warn_pct: Self::DISK_WARN_PCT,
            disk_crit_pct: Self::DISK_CRIT_PCT,
            disk_warn_min_free_bytes: Self::DISK_WARN_MIN_FREE_BYTES,
            disk_warn_min_total_bytes_for_free_floor:
                Self::DISK_WARN_MIN_TOTAL_BYTES_FOR_FREE_FLOOR,
            inode_warn_pct: Self::INODE_WARN_PCT,
            inode_crit_pct: Self::INODE_CRIT_PCT,
            mem_warn_pct: Self::MEM_WARN_PCT,
            mem_crit_pct: Self::MEM_CRIT_PCT,
            swap_used_warn_pct: Self::SWAP_USED_WARN_PCT,
            swap_thrash_crit_bps: Self::SWAP_THRASH_CRIT_BPS,
            cpu_warn_pct: Self::CPU_WARN_PCT,
            cpu_crit_pct: Self::CPU_CRIT_PCT,
            load_per_core_warn: Self::LOAD_PER_CORE_WARN,
            load_per_core_crit: Self::LOAD_PER_CORE_CRIT,
            stale_secs: Self::STALE_SECS,
            offline_secs: Self::OFFLINE_SECS,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicThresholds {
    pub disk_warn_pct: f64,
    pub disk_crit_pct: f64,
    pub disk_warn_min_free_bytes: u64,
    pub disk_warn_min_total_bytes_for_free_floor: u64,
    pub inode_warn_pct: f64,
    pub inode_crit_pct: f64,
    pub mem_warn_pct: f64,
    pub mem_crit_pct: f64,
    pub swap_used_warn_pct: f64,
    pub swap_thrash_crit_bps: f64,
    pub cpu_warn_pct: f64,
    pub cpu_crit_pct: f64,
    pub load_per_core_warn: f64,
    pub load_per_core_crit: f64,
    pub stale_secs: i64,
    pub offline_secs: i64,
}

fn is_free_floor_eligible(m: &fleet_status::MountSummary) -> bool {
    if m.mount == "/boot" || m.mount == "/boot/efi" {
        return false;
    }
    m.total_bytes
        .is_some_and(|total| total >= AttentionThresholds::DISK_WARN_MIN_TOTAL_BYTES_FOR_FREE_FLOOR)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetricGaugeStatus {
    Ok,
    Warning,
    Critical,
    Unknown,
    Stale,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MetricStatusEntry {
    pub status: MetricGaugeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NodeMetricStatuses {
    pub cpu: MetricStatusEntry,
    pub memory: MetricStatusEntry,
    pub swap: MetricStatusEntry,
    pub disk: MetricStatusEntry,
    pub load: MetricStatusEntry,
}

fn missing_entry(node: &FleetNodeSummary, key: &str) -> MetricStatusEntry {
    let reason = node
        .metric_errors
        .as_ref()
        .and_then(|m| m.get(key))
        .cloned()
        .unwrap_or_else(|| "agent_too_old".to_string());
    MetricStatusEntry {
        status: MetricGaugeStatus::Unknown,
        reason: Some(reason),
    }
}

/// Evaluate per-metric gauge statuses for a node using the single-source
/// `AttentionThresholds` and mount eligibility rules.
pub fn evaluate_node_metric_statuses(node: &FleetNodeSummary) -> NodeMetricStatuses {
    if node.status == "offline" {
        let offline = || MetricStatusEntry {
            status: MetricGaugeStatus::Offline,
            reason: Some("Node offline".to_string()),
        };
        return NodeMetricStatuses {
            cpu: offline(),
            memory: offline(),
            swap: offline(),
            disk: offline(),
            load: offline(),
        };
    }

    let is_stale = node.status == "stale";
    let stale_entry = || MetricStatusEntry {
        status: MetricGaugeStatus::Stale,
        reason: Some("Node heartbeat stale".to_string()),
    };
    let ok_entry = || MetricStatusEntry {
        status: MetricGaugeStatus::Ok,
        reason: None,
    };

    let cpu = match node.cpu_percent {
        None => missing_entry(node, "cpu"),
        Some(_) if is_stale => stale_entry(),
        Some(v) if v >= AttentionThresholds::CPU_CRIT_PCT => MetricStatusEntry {
            status: MetricGaugeStatus::Critical,
            reason: Some(format!("CPU >= {:.0}%", AttentionThresholds::CPU_CRIT_PCT)),
        },
        Some(v) if v >= AttentionThresholds::CPU_WARN_PCT => MetricStatusEntry {
            status: MetricGaugeStatus::Warning,
            reason: Some(format!("CPU >= {:.0}%", AttentionThresholds::CPU_WARN_PCT)),
        },
        Some(_) => ok_entry(),
    };

    let memory = match node.mem_used_percent {
        None => missing_entry(node, "memory"),
        Some(_) if is_stale => stale_entry(),
        Some(v) if v >= AttentionThresholds::MEM_CRIT_PCT => MetricStatusEntry {
            status: MetricGaugeStatus::Critical,
            reason: Some(format!(
                "Memory >= {:.0}%",
                AttentionThresholds::MEM_CRIT_PCT
            )),
        },
        Some(v) if v >= AttentionThresholds::MEM_WARN_PCT => MetricStatusEntry {
            status: MetricGaugeStatus::Warning,
            reason: Some(format!(
                "Memory >= {:.0}%",
                AttentionThresholds::MEM_WARN_PCT
            )),
        },
        Some(_) => ok_entry(),
    };

    let swap = match (node.swap_used_bytes, node.swap_total_bytes) {
        (None, _) | (_, None) => missing_entry(node, "swap"),
        (Some(_), Some(_)) if is_stale => stale_entry(),
        (Some(used), Some(total)) => {
            let io_bps = (node.swap_in_bps.unwrap_or(0) + node.swap_out_bps.unwrap_or(0)) as f64;
            if io_bps >= AttentionThresholds::SWAP_THRASH_CRIT_BPS {
                MetricStatusEntry {
                    status: MetricGaugeStatus::Critical,
                    reason: Some("Swap thrashing".to_string()),
                }
            } else if total > 0
                && (used as f64 / total as f64) * 100.0 >= AttentionThresholds::SWAP_USED_WARN_PCT
            {
                MetricStatusEntry {
                    status: MetricGaugeStatus::Warning,
                    reason: Some(format!(
                        "Swap >= {:.0}%",
                        AttentionThresholds::SWAP_USED_WARN_PCT
                    )),
                }
            } else {
                ok_entry()
            }
        }
    };

    let disk = if let Some(mounts) = node.mounts.as_ref().filter(|ms| !ms.is_empty()) {
        if is_stale {
            stale_entry()
        } else {
            let mut best: Option<MetricStatusEntry> = None;
            let mut rank = 0u8;
            for m in mounts {
                let pct = m.used_percent.unwrap_or(0.0);
                if pct >= AttentionThresholds::DISK_CRIT_PCT {
                    best = Some(MetricStatusEntry {
                        status: MetricGaugeStatus::Critical,
                        reason: Some(format!("{} at {:.0}%", m.mount, pct)),
                    });
                    break;
                }
                if pct >= AttentionThresholds::DISK_WARN_PCT && rank < 1 {
                    rank = 1;
                    best = Some(MetricStatusEntry {
                        status: MetricGaugeStatus::Warning,
                        reason: Some(format!("{} at {:.0}%", m.mount, pct)),
                    });
                } else if is_free_floor_eligible(m)
                    && m.free_bytes
                        .is_some_and(|free| free < AttentionThresholds::DISK_WARN_MIN_FREE_BYTES)
                    && rank < 1
                {
                    rank = 1;
                    best = Some(MetricStatusEntry {
                        status: MetricGaugeStatus::Warning,
                        reason: Some(format!("{} low free space", m.mount)),
                    });
                }
            }
            best.unwrap_or_else(ok_entry)
        }
    } else if let Some(pct) = node.max_disk_percent {
        if is_stale {
            stale_entry()
        } else if (pct as f64) >= AttentionThresholds::DISK_CRIT_PCT {
            MetricStatusEntry {
                status: MetricGaugeStatus::Critical,
                reason: Some(format!(
                    "Disk >= {:.0}%",
                    AttentionThresholds::DISK_CRIT_PCT
                )),
            }
        } else if (pct as f64) >= AttentionThresholds::DISK_WARN_PCT {
            MetricStatusEntry {
                status: MetricGaugeStatus::Warning,
                reason: Some(format!(
                    "Disk >= {:.0}%",
                    AttentionThresholds::DISK_WARN_PCT
                )),
            }
        } else {
            ok_entry()
        }
    } else {
        missing_entry(node, "disk")
    };

    let load = match (node.load1, node.cores) {
        (Some(l1), Some(cores)) if cores > 0 => {
            if is_stale {
                stale_entry()
            } else {
                let per_core = l1 / cores as f64;
                if per_core >= AttentionThresholds::LOAD_PER_CORE_CRIT {
                    MetricStatusEntry {
                        status: MetricGaugeStatus::Critical,
                        reason: Some(format!(
                            "Load {:.2}x >= {:.1}x",
                            per_core,
                            AttentionThresholds::LOAD_PER_CORE_CRIT
                        )),
                    }
                } else if per_core >= AttentionThresholds::LOAD_PER_CORE_WARN {
                    MetricStatusEntry {
                        status: MetricGaugeStatus::Warning,
                        reason: Some(format!(
                            "Load {:.2}x >= {:.1}x",
                            per_core,
                            AttentionThresholds::LOAD_PER_CORE_WARN
                        )),
                    }
                } else {
                    ok_entry()
                }
            }
        }
        _ => missing_entry(node, "load"),
    };

    NodeMetricStatuses {
        cpu,
        memory,
        swap,
        disk,
        load,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AttentionSeverity {
    Critical = 0,
    Warning = 1,
    Action = 2,
    Info = 3,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionItem {
    pub id: String,
    pub severity: AttentionSeverity,
    pub kind: String,
    pub node_id: String,
    pub node_label: String,
    pub title: String,
    pub detail: String,
    pub threshold: String,
    pub route: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionCounts {
    pub critical: usize,
    pub warning: usize,
    pub action: usize,
    pub info: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttentionSnapshot {
    pub generated_at: i64,
    pub counts: AttentionCounts,
    pub items: Vec<AttentionItem>,
}

#[derive(Debug, Clone, Default)]
pub struct NodeRollingAverages {
    pub cpu_5m: Option<f64>,
    pub swap_io_5m: Option<f64>,
}

pub fn evaluate_node_attention(
    n: &FleetNodeSummary,
    avg: &NodeRollingAverages,
    now: i64,
) -> Vec<AttentionItem> {
    let mut items = Vec::new();
    let age_secs = n
        .last_seen_at
        .map(|ts| now.saturating_sub(ts) / 1000)
        .unwrap_or(i64::MAX);

    // Heartbeat stale / offline
    if n.status == "offline" || age_secs > AttentionThresholds::OFFLINE_SECS {
        let age_str = if n.last_seen_at.is_some() {
            format!("{age_secs}s ago")
        } else {
            "never".to_string()
        };
        items.push(AttentionItem {
            id: format!("offline:{}", n.node_id),
            severity: AttentionSeverity::Critical,
            kind: "offline".into(),
            node_id: n.node_id.clone(),
            node_label: n.label.clone(),
            title: format!("{} - Node offline (last seen {age_str})", n.label),
            detail: n
                .worst_mount
                .as_ref()
                .map(|m| format!("Last known: {m} {}%", n.max_disk_percent.unwrap_or(0)))
                .unwrap_or_else(|| "No cached telemetry".into()),
            threshold: format!("Heartbeat > {}s", AttentionThresholds::OFFLINE_SECS),
            route: format!("#/nodes/{}/monitor", n.node_id),
            last_seen_at: n.last_seen_at,
        });
    } else if n.status == "stale" || age_secs > AttentionThresholds::STALE_SECS {
        items.push(AttentionItem {
            id: format!("stale:{}", n.node_id),
            severity: AttentionSeverity::Warning,
            kind: "stale".into(),
            node_id: n.node_id.clone(),
            node_label: n.label.clone(),
            title: format!("{} - Heartbeat stale ({age_secs}s ago)", n.label),
            detail: "Waiting for next node heartbeat".into(),
            threshold: format!("Heartbeat > {}s", AttentionThresholds::STALE_SECS),
            route: format!("#/nodes/{}/monitor", n.node_id),
            last_seen_at: n.last_seen_at,
        });
    }

    // Real mounts & inodes
    if let Some(mounts) = n.mounts.as_ref() {
        for m in mounts {
            if let Some(pct) = m.used_percent {
                let free_b = m.free_bytes.unwrap_or(u64::MAX);
                if pct >= AttentionThresholds::DISK_CRIT_PCT {
                    items.push(AttentionItem {
                        id: format!("disk:{}:{}", n.node_id, m.mount),
                        severity: AttentionSeverity::Critical,
                        kind: "disk".into(),
                        node_id: n.node_id.clone(),
                        node_label: n.label.clone(),
                        title: format!("{} - Disk {} at {:.0}%", n.label, m.mount, pct),
                        detail: format_free_gib(free_b),
                        threshold: format!(
                            "Threshold >= {:.0}%",
                            AttentionThresholds::DISK_CRIT_PCT
                        ),
                        route: format!("#/nodes/{}/monitor", n.node_id),
                        last_seen_at: n.last_seen_at,
                    });
                } else if pct >= AttentionThresholds::DISK_WARN_PCT
                    || (is_free_floor_eligible(m)
                        && free_b < AttentionThresholds::DISK_WARN_MIN_FREE_BYTES)
                {
                    let threshold_label = if pct >= AttentionThresholds::DISK_WARN_PCT {
                        format!("Threshold >= {:.0}%", AttentionThresholds::DISK_WARN_PCT)
                    } else {
                        format!(
                            "Threshold >= {:.0}% or < 2 GiB free (mounts >= 20 GiB)",
                            AttentionThresholds::DISK_WARN_PCT
                        )
                    };
                    items.push(AttentionItem {
                        id: format!("disk:{}:{}", n.node_id, m.mount),
                        severity: AttentionSeverity::Warning,
                        kind: "disk".into(),
                        node_id: n.node_id.clone(),
                        node_label: n.label.clone(),
                        title: format!("{} - Disk {} at {:.0}%", n.label, m.mount, pct),
                        detail: format_free_gib(free_b),
                        threshold: threshold_label,
                        route: format!("#/nodes/{}/monitor", n.node_id),
                        last_seen_at: n.last_seen_at,
                    });
                }
            }
            if let Some(ipct) = m.inode_used_percent {
                if ipct >= AttentionThresholds::INODE_CRIT_PCT {
                    items.push(AttentionItem {
                        id: format!("inode:{}:{}", n.node_id, m.mount),
                        severity: AttentionSeverity::Critical,
                        kind: "inode".into(),
                        node_id: n.node_id.clone(),
                        node_label: n.label.clone(),
                        title: format!("{} - Inodes on {} at {:.0}%", n.label, m.mount, ipct),
                        detail: "Filesystem inode capacity critical".into(),
                        threshold: format!(
                            "Threshold >= {:.0}%",
                            AttentionThresholds::INODE_CRIT_PCT
                        ),
                        route: format!("#/nodes/{}/monitor", n.node_id),
                        last_seen_at: n.last_seen_at,
                    });
                } else if ipct >= AttentionThresholds::INODE_WARN_PCT {
                    items.push(AttentionItem {
                        id: format!("inode:{}:{}", n.node_id, m.mount),
                        severity: AttentionSeverity::Warning,
                        kind: "inode".into(),
                        node_id: n.node_id.clone(),
                        node_label: n.label.clone(),
                        title: format!("{} - Inodes on {} at {:.0}%", n.label, m.mount, ipct),
                        detail: "Filesystem inode usage elevated".into(),
                        threshold: format!(
                            "Threshold >= {:.0}%",
                            AttentionThresholds::INODE_WARN_PCT
                        ),
                        route: format!("#/nodes/{}/monitor", n.node_id),
                        last_seen_at: n.last_seen_at,
                    });
                }
            }
        }
    }

    // Memory
    if let Some(mem_pct) = n.mem_used_percent {
        if mem_pct >= AttentionThresholds::MEM_CRIT_PCT {
            items.push(AttentionItem {
                id: format!("memory:{}", n.node_id),
                severity: AttentionSeverity::Critical,
                kind: "memory".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!("{} - Memory at {:.1}%", n.label, mem_pct),
                detail: "System memory critically high".into(),
                threshold: format!("Threshold >= {:.0}%", AttentionThresholds::MEM_CRIT_PCT),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        } else if mem_pct >= AttentionThresholds::MEM_WARN_PCT {
            items.push(AttentionItem {
                id: format!("memory:{}", n.node_id),
                severity: AttentionSeverity::Warning,
                kind: "memory".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!("{} - Memory at {:.1}%", n.label, mem_pct),
                detail: "System memory elevated".into(),
                threshold: format!("Threshold >= {:.0}%", AttentionThresholds::MEM_WARN_PCT),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        }
    }

    // Swap thrashing
    let swap_io_5m = avg
        .swap_io_5m
        .or_else(|| match (n.swap_in_bps, n.swap_out_bps) {
            (Some(i), Some(o)) => Some((i + o) as f64),
            _ => None,
        });
    if let Some(bps) = swap_io_5m {
        if bps >= AttentionThresholds::SWAP_THRASH_CRIT_BPS {
            items.push(AttentionItem {
                id: format!("swap_thrashing:{}", n.node_id),
                severity: AttentionSeverity::Critical,
                kind: "swap".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!(
                    "{} - Swap thrashing ({:.1} MiB/s)",
                    n.label,
                    bps / 1_048_576.0
                ),
                detail: "Sustained swap in/out activity".into(),
                threshold: "Swap in + out >= 1 MiB/s (5-min avg)".into(),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        }
    } else if let (Some(su), Some(st)) = (n.swap_used_bytes, n.swap_total_bytes) {
        if st > 0 {
            let swap_pct = (su as f64 / st as f64) * 100.0;
            if swap_pct >= AttentionThresholds::SWAP_USED_WARN_PCT {
                items.push(AttentionItem {
                    id: format!("swap_used:{}", n.node_id),
                    severity: AttentionSeverity::Warning,
                    kind: "swap".into(),
                    node_id: n.node_id.clone(),
                    node_label: n.label.clone(),
                    title: format!("{} - Swap used at {:.0}%", n.label, swap_pct),
                    detail: "Swap space usage >= 50%".into(),
                    threshold: format!(
                        "Threshold >= {:.0}%",
                        AttentionThresholds::SWAP_USED_WARN_PCT
                    ),
                    route: format!("#/nodes/{}/monitor", n.node_id),
                    last_seen_at: n.last_seen_at,
                });
            }
        }
    }

    // CPU total % (5-min avg)
    if let Some(cpu) = avg.cpu_5m {
        if cpu >= AttentionThresholds::CPU_CRIT_PCT {
            items.push(AttentionItem {
                id: format!("cpu:{}", n.node_id),
                severity: AttentionSeverity::Critical,
                kind: "cpu".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!("{} - CPU 5m avg at {:.1}%", n.label, cpu),
                detail: "Sustained CPU saturation".into(),
                threshold: format!(
                    "Threshold >= {:.0}% (5m avg)",
                    AttentionThresholds::CPU_CRIT_PCT
                ),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        } else if cpu >= AttentionThresholds::CPU_WARN_PCT {
            items.push(AttentionItem {
                id: format!("cpu:{}", n.node_id),
                severity: AttentionSeverity::Warning,
                kind: "cpu".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!("{} - CPU 5m avg at {:.1}%", n.label, cpu),
                detail: "Sustained high CPU usage".into(),
                threshold: format!(
                    "Threshold >= {:.0}% (5m avg)",
                    AttentionThresholds::CPU_WARN_PCT
                ),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        }
    }

    // Load per core
    if let (Some(l1), Some(cores)) = (n.load1, n.cores) {
        if cores > 0 {
            let lpc = l1 / (cores as f64);
            if lpc >= AttentionThresholds::LOAD_PER_CORE_CRIT {
                items.push(AttentionItem {
                    id: format!("load:{}", n.node_id),
                    severity: AttentionSeverity::Critical,
                    kind: "load".into(),
                    node_id: n.node_id.clone(),
                    node_label: n.label.clone(),
                    title: format!("{} - Load/core at {:.2}x", n.label, lpc),
                    detail: format!("load1={l1:.2} across {cores} cores"),
                    threshold: format!(
                        "Threshold >= {:.1}x",
                        AttentionThresholds::LOAD_PER_CORE_CRIT
                    ),
                    route: format!("#/nodes/{}/monitor", n.node_id),
                    last_seen_at: n.last_seen_at,
                });
            } else if lpc >= AttentionThresholds::LOAD_PER_CORE_WARN {
                items.push(AttentionItem {
                    id: format!("load:{}", n.node_id),
                    severity: AttentionSeverity::Warning,
                    kind: "load".into(),
                    node_id: n.node_id.clone(),
                    node_label: n.label.clone(),
                    title: format!("{} - Load/core at {:.2}x", n.label, lpc),
                    detail: format!("load1={l1:.2} across {cores} cores"),
                    threshold: format!(
                        "Threshold >= {:.1}x",
                        AttentionThresholds::LOAD_PER_CORE_WARN
                    ),
                    route: format!("#/nodes/{}/monitor", n.node_id),
                    last_seen_at: n.last_seen_at,
                });
            }
        }
    }

    // Watchlist service down (Critical)
    if let Some(watchlist) = n.watchlist_services.as_ref() {
        for svc in watchlist {
            if svc.active_state != "active" {
                items.push(AttentionItem {
                    id: format!("watchlist:{}:{}", n.node_id, svc.name),
                    severity: AttentionSeverity::Critical,
                    kind: "watchlist_service".into(),
                    node_id: n.node_id.clone(),
                    node_label: n.label.clone(),
                    title: format!(
                        "{} - Watchlist service {} is {}",
                        n.label, svc.name, svc.active_state
                    ),
                    detail: svc
                        .sub_state
                        .clone()
                        .unwrap_or_else(|| svc.active_state.clone()),
                    threshold: "Watchlist service down".into(),
                    route: format!("#/nodes/{}/monitor", n.node_id),
                    last_seen_at: n.last_seen_at,
                });
            }
        }
    }

    // Failed systemd units (Warning)
    if let Some(fc) = n.failed_service_count {
        if fc >= 1 {
            let names = n
                .failed_service_names
                .as_ref()
                .map(|v| v.join(", "))
                .unwrap_or_default();
            items.push(AttentionItem {
                id: format!("failed_units:{}", n.node_id),
                severity: AttentionSeverity::Warning,
                kind: "failed_units".into(),
                node_id: n.node_id.clone(),
                node_label: n.label.clone(),
                title: format!("{} - {fc} failed systemd unit(s)", n.label),
                detail: if names.is_empty() {
                    "Check failed systemd units".into()
                } else {
                    names
                },
                threshold: "Failed units >= 1".into(),
                route: format!("#/nodes/{}/monitor", n.node_id),
                last_seen_at: n.last_seen_at,
            });
        }
    }

    // Agent update available (Info)
    if n.update_available {
        items.push(AttentionItem {
            id: format!("update:{}", n.node_id),
            severity: AttentionSeverity::Info,
            kind: "node_update".into(),
            node_id: n.node_id.clone(),
            node_label: n.label.clone(),
            title: format!(
                "{} - Agent update available ({} -> {})",
                n.label,
                n.agent_version.as_deref().unwrap_or("unknown"),
                n.latest_version.as_deref().unwrap_or("latest")
            ),
            detail: format!(
                "Self-update helper: {}",
                match n.self_update_helper_ready {
                    Some(true) => "ready",
                    Some(false) => "not ready",
                    None => "unknown",
                }
            ),
            threshold: "Newer node release available".into(),
            route: format!("#/nodes/{}/monitor?tab=updates", n.node_id),
            last_seen_at: n.last_seen_at,
        });
    }

    items
}

pub async fn evaluate_attention_for_user(
    state: &AppState,
    user: &AuthUser,
) -> AppResult<AttentionSnapshot> {
    let summaries = fleet_status::fetch_fleet_summaries(state, user, false).await?;
    let now = now_ms();
    let mut items = Vec::new();

    for n in &summaries {
        let (cpu_5m, swap_io_5m) = rollups::recent_5m_averages(&state.db, &n.node_id, now)
            .await
            .unwrap_or((None, None));
        let avg = NodeRollingAverages { cpu_5m, swap_io_5m };
        items.extend(evaluate_node_attention(n, &avg, now));
    }

    if let Ok(pending) = approvals::list_approvals_for_user(&state.db, user, Some("pending")).await
    {
        for p in pending.into_iter().take(50) {
            items.push(AttentionItem {
                id: format!("approval:{}", p.id),
                severity: AttentionSeverity::Action,
                kind: "approval".into(),
                node_id: p.node_id.clone(),
                node_label: p.node_label.clone().unwrap_or_else(|| p.node_id.clone()),
                title: format!(
                    "{} - Pending approval: {} ({})",
                    p.node_label.as_deref().unwrap_or(&p.node_id),
                    p.tool,
                    p.risk_level
                ),
                detail: p.summary.clone().unwrap_or_default(),
                threshold: "Human admin approval required".into(),
                route: format!("#/approvals?node={}", p.node_id),
                last_seen_at: Some(p.created_at),
            });
        }
    }

    items.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.node_label.cmp(&b.node_label))
    });

    let mut counts = AttentionCounts::default();
    for item in &items {
        match item.severity {
            AttentionSeverity::Critical => counts.critical += 1,
            AttentionSeverity::Warning => counts.warning += 1,
            AttentionSeverity::Action => counts.action += 1,
            AttentionSeverity::Info => counts.info += 1,
        }
    }

    Ok(AttentionSnapshot {
        generated_at: now,
        counts,
        items,
    })
}

pub fn publish_attention_hint(state: &AppState, node_id: &str) {
    state.events.publish(
        "ops.attention",
        serde_json::json!({ "nodeId": node_id, "ts": now_ms() }),
    );
}

fn format_free_gib(free_bytes: u64) -> String {
    if free_bytes == u64::MAX {
        return "Free space unknown".into();
    }
    let gib = (free_bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:.1} GiB free")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::fleet_status::MountSummary;

    fn base_node() -> FleetNodeSummary {
        FleetNodeSummary {
            node_id: "node_1".into(),
            label: "web-01".into(),
            online: true,
            status: "online".into(),
            is_local: false,
            since_at: Some(1_000_000),
            agent_version: Some("0.12.0".into()),
            latest_version: Some("0.12.0".into()),
            update_available: false,
            allow_self_update: Some(true),
            self_update_helper_ready: Some(true),
            os_short: None,
            kernel_short: None,
            arch: None,
            cores: Some(4),
            uptime_secs: Some(100),
            cpu_percent: Some(10.0),
            cpu_breakdown: None,
            cpu_per_core: None,
            load1: Some(0.5),
            load5: None,
            load15: None,
            mem_used_percent: Some(30.0),
            mem_used_bytes: None,
            mem_total_bytes: None,
            mem_available_kb: None,
            mem_cached_buffers_kb: None,
            swap_used_bytes: None,
            swap_total_bytes: None,
            swap_in_bps: None,
            swap_out_bps: None,
            max_disk_percent: Some(40),
            worst_mount: Some("/".into()),
            worst_mount_free_bytes: Some(50 * 1024 * 1024 * 1024),
            mounts: Some(vec![MountSummary {
                mount: "/".into(),
                fs_type: Some("ext4".into()),
                used_percent: Some(40.0),
                used_bytes: Some(40_000),
                total_bytes: Some(100_000),
                free_bytes: Some(50 * 1024 * 1024 * 1024),
                inode_used_percent: Some(10.0),
            }]),
            disk_read_bps: None,
            disk_write_bps: None,
            net_interfaces: None,
            boot_time_ts: None,
            process_count: None,
            zombie_count: None,
            failed_service_count: Some(0),
            failed_service_names: None,
            watchlist_services: None,
            reboot_required: None,
            time_sync_status: None,
            hostname: None,
            primary_ip: None,
            metric_errors: None,
            metric_statuses: None,
            allowed_tools_count: None,
            supported_tools: Vec::new(),
            last_seen_at: Some(1_000_000),
            enrolled_at: 900_000,
            hub_fingerprint: None,
            cached_at: Some(1_000_000),
            mutate_enabled: None,
            history: Vec::new(),
        }
    }

    #[test]
    fn attention_thresholds_trigger_exact_severities() {
        let mut n = base_node();
        n.mounts = Some(vec![MountSummary {
            mount: "/".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(92.0),
            used_bytes: Some(92),
            total_bytes: Some(100),
            free_bytes: Some(500 * 1024 * 1024),
            inode_used_percent: Some(85.0),
        }]);
        n.load1 = Some(8.5); // 8.5 / 4 = 2.125x >= 2.0x -> Critical
        n.failed_service_count = Some(1);
        let avg = NodeRollingAverages {
            cpu_5m: Some(88.0),            // >= 85% -> Warning
            swap_io_5m: Some(2_000_000.0), // >= 1 MiB/s -> Critical
        };
        let items = evaluate_node_attention(&n, &avg, 1_060_000); // 60s -> stale Warning
        assert!(items
            .iter()
            .any(|i| i.kind == "disk" && i.severity == AttentionSeverity::Critical));
        assert!(items
            .iter()
            .any(|i| i.kind == "inode" && i.severity == AttentionSeverity::Warning));
        assert!(items
            .iter()
            .any(|i| i.kind == "load" && i.severity == AttentionSeverity::Critical));
        assert!(items
            .iter()
            .any(|i| i.kind == "cpu" && i.severity == AttentionSeverity::Warning));
        assert!(items
            .iter()
            .any(|i| i.kind == "swap" && i.severity == AttentionSeverity::Critical));
        assert!(items
            .iter()
            .any(|i| i.kind == "stale" && i.severity == AttentionSeverity::Warning));
        assert!(items
            .iter()
            .any(|i| i.kind == "failed_units" && i.severity == AttentionSeverity::Warning));
    }

    #[test]
    fn small_partitions_and_boot_ignore_absolute_free_floor_while_percent_still_applies() {
        let gib: u64 = 1024 * 1024 * 1024;
        let avg = NodeRollingAverages::default();

        // 1. Small partitions (/boot 36%, /boot/efi 4%, /mnt/tiny 50% with <2 GiB free) produce NO attention item
        let mut n = base_node();
        n.mounts = Some(vec![
            MountSummary {
                mount: "/boot".into(),
                fs_type: Some("ext4".into()),
                used_percent: Some(36.0),
                used_bytes: Some(540 * 1024 * 1024),
                total_bytes: Some(1500 * 1024 * 1024),
                free_bytes: Some(600 * 1024 * 1024),
                inode_used_percent: Some(5.0),
            },
            MountSummary {
                mount: "/boot/efi".into(),
                fs_type: Some("vfat".into()),
                used_percent: Some(4.0),
                used_bytes: Some(10 * 1024 * 1024),
                total_bytes: Some(256 * 1024 * 1024),
                free_bytes: Some(200 * 1024 * 1024),
                inode_used_percent: Some(1.0),
            },
            MountSummary {
                mount: "/mnt/tiny".into(),
                fs_type: Some("ext4".into()),
                used_percent: Some(50.0),
                used_bytes: Some(gib),
                total_bytes: Some(2 * gib),
                free_bytes: Some(gib),
                inode_used_percent: Some(10.0),
            },
        ]);
        let items = evaluate_node_attention(&n, &avg, 1_010_000);
        assert!(
            !items.iter().any(|i| i.kind == "disk"),
            "small partitions at low percent must not raise disk attention: {items:?}"
        );

        // 2. Large mount (>= 20 GiB) with < 2 GiB free still triggers Warning
        n.mounts = Some(vec![MountSummary {
            mount: "/".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(75.0),
            used_bytes: Some(48 * gib),
            total_bytes: Some(50 * gib),
            free_bytes: Some(1500 * 1024 * 1024),
            inode_used_percent: Some(20.0),
        }]);
        let items = evaluate_node_attention(&n, &avg, 1_010_000);
        assert!(items
            .iter()
            .any(|i| i.kind == "disk" && i.severity == AttentionSeverity::Warning));

        // 3. /boot at 85% still warns (percent rule always applies)
        n.mounts = Some(vec![MountSummary {
            mount: "/boot".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(85.0),
            used_bytes: Some(850 * 1024 * 1024),
            total_bytes: Some(gib),
            free_bytes: Some(150 * 1024 * 1024),
            inode_used_percent: Some(10.0),
        }]);
        let items = evaluate_node_attention(&n, &avg, 1_010_000);
        assert!(items
            .iter()
            .any(|i| i.kind == "disk" && i.severity == AttentionSeverity::Warning));

        // 4. /boot never triggers free-space floor even if total >= 20 GiB
        n.mounts = Some(vec![MountSummary {
            mount: "/boot".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(70.0),
            used_bytes: Some(24 * gib),
            total_bytes: Some(25 * gib),
            free_bytes: Some(500 * 1024 * 1024),
            inode_used_percent: Some(10.0),
        }]);
        let items = evaluate_node_attention(&n, &avg, 1_010_000);
        assert!(!items.iter().any(|i| i.kind == "disk"));
    }

    #[test]
    fn attention_contract_fixture_matches_backend() {
        let gib = 1024_u64 * 1024 * 1024;
        let avg = NodeRollingAverages::default();

        let mut ok_node = base_node();
        ok_node.cpu_percent = Some(25.0);
        ok_node.mem_used_percent = Some(40.0);
        ok_node.swap_used_bytes = Some(0);
        ok_node.swap_total_bytes = Some(2 * gib);
        ok_node.load1 = Some(1.0);
        ok_node.cores = Some(4);

        let mut boot_low_free = ok_node.clone();
        boot_low_free.mounts = Some(vec![MountSummary {
            mount: "/boot".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(36.0),
            used_bytes: Some(360 * 1024 * 1024),
            total_bytes: Some(gib),
            free_bytes: Some(640 * 1024 * 1024),
            inode_used_percent: Some(5.0),
        }]);

        let mut small_low_free = ok_node.clone();
        small_low_free.mounts = Some(vec![MountSummary {
            mount: "/mnt/tiny".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(50.0),
            used_bytes: Some(5 * gib),
            total_bytes: Some(10 * gib),
            free_bytes: Some(gib),
            inode_used_percent: Some(5.0),
        }]);

        let mut large_low_free = ok_node.clone();
        large_low_free.mounts = Some(vec![MountSummary {
            mount: "/".into(),
            fs_type: Some("ext4".into()),
            used_percent: Some(75.0),
            used_bytes: Some(48 * gib),
            total_bytes: Some(50 * gib),
            free_bytes: Some(gib),
            inode_used_percent: Some(5.0),
        }]);

        let mut stale_node = ok_node.clone();
        stale_node.status = "stale".into();

        let mut offline_node = ok_node.clone();
        offline_node.status = "offline".into();

        let mut unknown_node = ok_node.clone();
        unknown_node.cpu_percent = None;
        unknown_node.mem_used_percent = None;
        unknown_node.swap_used_bytes = None;
        unknown_node.swap_total_bytes = None;
        unknown_node.mounts = None;
        unknown_node.max_disk_percent = None;
        unknown_node.load1 = None;
        unknown_node.metric_errors = Some(std::collections::HashMap::from([
            ("cpu".into(), "agent_too_old".into()),
            ("memory".into(), "collect_failed".into()),
            ("swap".into(), "not_supported".into()),
            ("disk".into(), "pending".into()),
            ("load".into(), "agent_too_old".into()),
        ]));

        let cases = vec![
            serde_json::json!({
                "name": "ok_baseline",
                "metricStatuses": evaluate_node_metric_statuses(&ok_node),
                "diskAttentionCount": evaluate_node_attention(&ok_node, &avg, 1_010_000).iter().filter(|i| i.kind == "disk").count(),
            }),
            serde_json::json!({
                "name": "boot_mount_low_free",
                "metricStatuses": evaluate_node_metric_statuses(&boot_low_free),
                "diskAttentionCount": evaluate_node_attention(&boot_low_free, &avg, 1_010_000).iter().filter(|i| i.kind == "disk").count(),
            }),
            serde_json::json!({
                "name": "small_partition_under_20gib_low_free",
                "metricStatuses": evaluate_node_metric_statuses(&small_low_free),
                "diskAttentionCount": evaluate_node_attention(&small_low_free, &avg, 1_010_000).iter().filter(|i| i.kind == "disk").count(),
            }),
            serde_json::json!({
                "name": "large_partition_low_free",
                "metricStatuses": evaluate_node_metric_statuses(&large_low_free),
                "diskAttentionCount": evaluate_node_attention(&large_low_free, &avg, 1_010_000).iter().filter(|i| i.kind == "disk").count(),
            }),
            serde_json::json!({
                "name": "stale_node",
                "metricStatuses": evaluate_node_metric_statuses(&stale_node),
                "diskAttentionCount": 0,
            }),
            serde_json::json!({
                "name": "offline_node",
                "metricStatuses": evaluate_node_metric_statuses(&offline_node),
                "diskAttentionCount": 0,
            }),
            serde_json::json!({
                "name": "unknown_absent_metrics",
                "metricStatuses": evaluate_node_metric_statuses(&unknown_node),
                "diskAttentionCount": 0,
            }),
        ];

        let generated = serde_json::json!({
            "thresholds": AttentionThresholds::public(),
            "cases": cases,
        });

        let fixture_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("schemas/fixtures/attention_contract.json");
        if std::env::var_os("ASTERMON_UPDATE_FIXTURES").is_some() {
            let mut pretty = serde_json::to_string_pretty(&generated).unwrap();
            pretty.push('\n');
            std::fs::write(&fixture_path, pretty).unwrap();
        }
        let existing_raw = std::fs::read_to_string(&fixture_path)
            .expect("schemas/fixtures/attention_contract.json must exist; run with ASTERMON_UPDATE_FIXTURES=1 to generate");
        let existing: serde_json::Value = serde_json::from_str(&existing_raw).unwrap();
        assert_eq!(
            existing, generated,
            "schemas/fixtures/attention_contract.json is out of sync with backend AttentionThresholds / evaluate_node_metric_statuses"
        );
    }
}
