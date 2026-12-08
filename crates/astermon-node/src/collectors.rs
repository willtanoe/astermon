//! Lightweight, 50ms-budget `/proc`-based telemetry collectors for `HeartbeatMetrics`.
//!
//! Uses an injectable proc/etc/run root so unit tests can exercise all parsers
//! and delta-rate calculations deterministically without touching host `/proc`.

use std::{
    collections::{HashMap, HashSet},
    ffi::CString,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use astermon_proto::protocol::{
    CpuBreakdown, FailedUnitMetric, HeartbeatMetrics, MountMetric, NetMetric, ServiceStateMetric,
};

pub const COLLECT_BUDGET: Duration = Duration::from_millis(50);

const PSEUDO_FS_TYPES: &[&str] = &[
    "efivarfs",
    "tmpfs",
    "devtmpfs",
    "proc",
    "sysfs",
    "cgroup",
    "cgroup2",
    "squashfs",
    "udev",
    "overlay",
    "autofs",
    "devpts",
    "fusectl",
    "hugetlbfs",
    "mqueue",
    "pstore",
    "rpc_pipefs",
    "securityfs",
    "tracefs",
    "debugfs",
    "configfs",
    "bpf",
    "ramfs",
    "nsfs",
    "binfmt_misc",
    "fuse.gvfsd-fuse",
    "fuse.portal",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatVfsInfo {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub total_inodes: u64,
    pub free_inodes: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct CpuSample {
    user: u64,
    nice: u64,
    system: u64,
    idle: u64,
    iowait: u64,
    irq: u64,
    softirq: u64,
    steal: u64,
}

impl CpuSample {
    fn total(self) -> u64 {
        self.user
            .saturating_add(self.nice)
            .saturating_add(self.system)
            .saturating_add(self.idle)
            .saturating_add(self.iowait)
            .saturating_add(self.irq)
            .saturating_add(self.softirq)
            .saturating_add(self.steal)
    }

    fn delta_breakdown(prev: Self, curr: Self) -> Option<(f32, CpuBreakdown)> {
        let total_d = curr.total().saturating_sub(prev.total());
        if total_d == 0 {
            return None;
        }
        let user_d = curr
            .user
            .saturating_add(curr.nice)
            .saturating_sub(prev.user.saturating_add(prev.nice));
        let sys_d = curr
            .system
            .saturating_add(curr.irq)
            .saturating_add(curr.softirq)
            .saturating_sub(
                prev.system
                    .saturating_add(prev.irq)
                    .saturating_add(prev.softirq),
            );
        let iowait_d = curr.iowait.saturating_sub(prev.iowait);
        let steal_d = curr.steal.saturating_sub(prev.steal);
        let idle_d = curr.idle.saturating_sub(prev.idle).saturating_add(iowait_d);

        let total_f = total_d as f64;
        let round1 = |v: f64| ((v * 10.0).round() / 10.0) as f32;
        let busy_pct = round1(((total_d.saturating_sub(idle_d) as f64) / total_f) * 100.0);
        let breakdown = CpuBreakdown {
            user: round1((user_d as f64 / total_f) * 100.0),
            system: round1((sys_d as f64 / total_f) * 100.0),
            iowait: round1((iowait_d as f64 / total_f) * 100.0),
            steal: round1((steal_d as f64 / total_f) * 100.0),
        };
        Some((busy_pct.clamp(0.0, 100.0), breakdown))
    }
}

pub struct CollectorState {
    proc_root: PathBuf,
    etc_root: PathBuf,
    run_root: PathBuf,
    sys_net_root: PathBuf,
    statvfs_fn: fn(&str) -> Option<StatVfsInfo>,
    allow_subprocesses: bool,
    prev_cpu: Option<(CpuSample, Vec<CpuSample>)>,
    prev_vmstat: Option<(u64, u64)>,
    prev_diskstats: Option<(u64, u64)>,
    prev_netdev: Option<HashMap<String, (u64, u64)>>,
    prev_at: Option<Instant>,
}

impl Default for CollectorState {
    fn default() -> Self {
        Self::new()
    }
}

impl CollectorState {
    pub fn new() -> Self {
        Self {
            proc_root: PathBuf::from("/proc"),
            etc_root: PathBuf::from("/etc"),
            run_root: PathBuf::from("/var/run"),
            sys_net_root: PathBuf::from("/sys/class/net"),
            statvfs_fn: real_statvfs,
            allow_subprocesses: true,
            prev_cpu: None,
            prev_vmstat: None,
            prev_diskstats: None,
            prev_netdev: None,
            prev_at: None,
        }
    }

    pub fn with_roots(
        proc_root: impl Into<PathBuf>,
        etc_root: impl Into<PathBuf>,
        run_root: impl Into<PathBuf>,
        sys_net_root: impl Into<PathBuf>,
        statvfs_fn: fn(&str) -> Option<StatVfsInfo>,
        allow_subprocesses: bool,
    ) -> Self {
        Self {
            proc_root: proc_root.into(),
            etc_root: etc_root.into(),
            run_root: run_root.into(),
            sys_net_root: sys_net_root.into(),
            statvfs_fn,
            allow_subprocesses,
            prev_cpu: None,
            prev_vmstat: None,
            prev_diskstats: None,
            prev_netdev: None,
            prev_at: None,
        }
    }

    pub fn collect_heartbeat_metrics(&mut self, watchlist_units: &[String]) -> HeartbeatMetrics {
        self.collect_heartbeat_metrics_at(watchlist_units, Instant::now())
    }

    pub fn collect_heartbeat_metrics_at(
        &mut self,
        watchlist_units: &[String],
        now: Instant,
    ) -> HeartbeatMetrics {
        let mut errors: HashMap<String, String> = HashMap::new();
        let elapsed_secs = self
            .prev_at
            .map(|prev| now.saturating_duration_since(prev).as_secs_f64())
            .filter(|&s| s > 0.0);

        let uptime_raw = std::fs::read_to_string(self.proc_root.join("uptime")).ok();
        let loadavg_raw = std::fs::read_to_string(self.proc_root.join("loadavg")).ok();
        let meminfo_raw = std::fs::read_to_string(self.proc_root.join("meminfo")).ok();
        let os_rel = std::fs::read_to_string(self.etc_root.join("os-release")).ok();
        let kernel_short = std::fs::read_to_string(self.proc_root.join("sys/kernel/osrelease"))
            .ok()
            .map(|s| truncate_str(s.trim(), 128))
            .filter(|s| !s.is_empty());

        let os_short = os_rel.as_deref().and_then(parse_os_release_pretty);
        let uptime_secs = uptime_raw
            .as_deref()
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse::<f64>().ok())
            .map(|v| v as u64);

        let loads: Vec<f64> = loadavg_raw
            .as_deref()
            .map(|s| {
                s.split_whitespace()
                    .take(3)
                    .filter_map(|x| x.parse::<f64>().ok())
                    .collect()
            })
            .unwrap_or_default();

        let cores = std::thread::available_parallelism()
            .ok()
            .map(|n| n.get() as u64);

        let mem = meminfo_raw.as_deref().map(parse_meminfo);
        let mem_total_kb = mem.and_then(|m| m.total_kb);
        let mem_available_kb = mem.and_then(|m| m.available_kb);
        let mem_cached_buffers_kb = mem.and_then(|m| m.cached_buffers_kb);
        let mem_used_percent = match (mem_total_kb, mem_available_kb) {
            (Some(t), Some(a)) if t > 0 => {
                let pct = ((t.saturating_sub(a) as f64) / (t as f64)) * 100.0;
                Some((pct * 10.0).round() / 10.0)
            }
            (Some(_), Some(_)) => Some(0.0),
            _ => None,
        };
        let swap_total_kb = mem.and_then(|m| m.swap_total_kb);
        let swap_used_kb = match (swap_total_kb, mem.and_then(|m| m.swap_free_kb)) {
            (Some(st), Some(sf)) => Some(st.saturating_sub(sf)),
            _ => None,
        };

        // /proc/stat -> cpu_percent, cpu_breakdown, cpu_per_core, boot_time_ts
        let (cpu_percent, cpu_breakdown, cpu_per_core, boot_time_ts) =
            match std::fs::read_to_string(self.proc_root.join("stat")) {
                Ok(raw) => {
                    let (agg, per_core, btime) = parse_proc_stat(&raw);
                    let (pct, bd, per) = if let (Some(curr_agg), Some((prev_agg, prev_cores))) =
                        (agg, self.prev_cpu.as_ref())
                    {
                        let (p, b) = CpuSample::delta_breakdown(*prev_agg, curr_agg)
                            .map(|(p, b)| (Some(p), Some(b)))
                            .unwrap_or((None, None));
                        let per: Vec<f32> = per_core
                            .iter()
                            .enumerate()
                            .filter_map(|(i, c)| {
                                prev_cores
                                    .get(i)
                                    .and_then(|pc| CpuSample::delta_breakdown(*pc, *c))
                                    .map(|(pct, _)| pct)
                            })
                            .collect();
                        let per_opt = if per.is_empty() { None } else { Some(per) };
                        (p, b, per_opt)
                    } else {
                        (None, None, None)
                    };
                    if let Some(curr_agg) = agg {
                        self.prev_cpu = Some((curr_agg, per_core));
                    }
                    (pct, bd, per, btime)
                }
                Err(e) => {
                    errors.insert("cpu".into(), format!("collect_failed: {e}"));
                    (None, None, None, None)
                }
            };

        // /proc/vmstat -> swap_in_bps, swap_out_bps
        let (swap_in_bps, swap_out_bps) =
            match std::fs::read_to_string(self.proc_root.join("vmstat")) {
                Ok(raw) => {
                    let curr = parse_vmstat_swap(&raw);
                    let rates = match (curr, self.prev_vmstat, elapsed_secs) {
                        (Some((ci, co)), Some((pi, po)), Some(dt)) => Some((
                            ((ci.saturating_sub(pi) * 4096) as f64 / dt).round() as u64,
                            ((co.saturating_sub(po) * 4096) as f64 / dt).round() as u64,
                        )),
                        _ => None,
                    };
                    if let Some(c) = curr {
                        self.prev_vmstat = Some(c);
                    }
                    (rates.map(|r| r.0), rates.map(|r| r.1))
                }
                Err(e) => {
                    errors.insert("swap_io".into(), format!("collect_failed: {e}"));
                    (None, None)
                }
            };

        // /proc/mounts -> filtered real mounts with inode%
        let mount_skip = std::fs::read_to_string(self.proc_root.join("self/mountinfo"))
            .map(|raw| parse_mountinfo_duplicates(&raw))
            .unwrap_or_default();
        let mounts = match std::fs::read_to_string(self.proc_root.join("mounts")) {
            Ok(raw) => Some(parse_real_mounts_skipping(
                &raw,
                self.statvfs_fn,
                &mount_skip,
            )),
            Err(e) => {
                errors.insert("mounts".into(), format!("collect_failed: {e}"));
                None
            }
        };

        // /proc/diskstats -> disk_read_bps, disk_write_bps
        let (disk_read_bps, disk_write_bps) =
            match std::fs::read_to_string(self.proc_root.join("diskstats")) {
                Ok(raw) => {
                    let curr = parse_diskstats(&raw);
                    let rates = match (self.prev_diskstats, elapsed_secs) {
                        (Some((pr, pw)), Some(dt)) => Some((
                            ((curr.0.saturating_sub(pr) * 512) as f64 / dt).round() as u64,
                            ((curr.1.saturating_sub(pw) * 512) as f64 / dt).round() as u64,
                        )),
                        _ => None,
                    };
                    self.prev_diskstats = Some(curr);
                    (rates.map(|r| r.0), rates.map(|r| r.1))
                }
                Err(e) => {
                    errors.insert("disk_io".into(), format!("collect_failed: {e}"));
                    (None, None)
                }
            };

        // /proc/net/dev -> net_interfaces
        let net_interfaces = match std::fs::read_to_string(self.proc_root.join("net/dev")) {
            Ok(raw) => {
                let parsed = parse_net_dev(&raw);
                let mut next_prev = HashMap::new();
                let mut out = Vec::new();
                for row in parsed {
                    next_prev.insert(row.name.clone(), (row.rx_bytes, row.tx_bytes));
                    let (rx_bps, tx_bps) = match (
                        self.prev_netdev.as_ref().and_then(|m| m.get(&row.name)),
                        elapsed_secs,
                    ) {
                        (Some(&(prx, ptx)), Some(dt)) => (
                            Some(((row.rx_bytes.saturating_sub(prx) as f64) / dt).round() as u64),
                            Some(((row.tx_bytes.saturating_sub(ptx) as f64) / dt).round() as u64),
                        ),
                        _ => (None, None),
                    };
                    let link_up = std::fs::read_to_string(
                        self.sys_net_root.join(&row.name).join("operstate"),
                    )
                    .ok()
                    .map(|s| s.trim().eq_ignore_ascii_case("up"));
                    out.push(NetMetric {
                        name: truncate_str(&row.name, 64),
                        rx_bps,
                        tx_bps,
                        rx_errors: Some(row.rx_errors),
                        tx_errors: Some(row.tx_errors),
                        rx_drops: Some(row.rx_drops),
                        tx_drops: Some(row.tx_drops),
                        link_up,
                    });
                }
                self.prev_netdev = Some(next_prev);
                Some(out)
            }
            Err(e) => {
                errors.insert("network".into(), format!("collect_failed: {e}"));
                None
            }
        };

        // /proc/<pid>/stat -> process_count, zombie_count
        let (process_count, zombie_count) = match count_processes(&self.proc_root) {
            Ok((p, z)) => (Some(p), Some(z)),
            Err(e) => {
                errors.insert("processes".into(), format!("collect_failed: {e}"));
                (None, None)
            }
        };

        // Hostname & primary IP & hygiene
        let hostname = std::fs::read_to_string(self.proc_root.join("sys/kernel/hostname"))
            .ok()
            .or_else(|| std::fs::read_to_string(self.etc_root.join("hostname")).ok())
            .map(|s| truncate_str(s.trim(), 128))
            .filter(|s| !s.is_empty());

        let primary_ip = detect_primary_ip();
        let reboot_required = Some(self.run_root.join("reboot-required").exists());
        let time_sync_status = Some(detect_time_sync_status(&self.run_root));

        // Subprocesses (failed_units, watchlist_services) strictly guarded by 50 ms budget
        let (failed_units, watchlist_services) =
            if self.allow_subprocesses && now.elapsed() < COLLECT_BUDGET {
                let failed = match collect_failed_units_plain() {
                    Ok(v) => Some(v),
                    Err(e) => {
                        errors.insert("failed_units".into(), format!("collect_failed: {e}"));
                        None
                    }
                };
                let watchlist = if !watchlist_units.is_empty() && now.elapsed() < COLLECT_BUDGET {
                    Some(collect_watchlist_services(watchlist_units))
                } else {
                    None
                };
                (failed, watchlist)
            } else {
                (None, None)
            };

        self.prev_at = Some(now);

        HeartbeatMetrics {
            os_short,
            kernel_short,
            arch: Some(std::env::consts::ARCH.to_string()),
            cores,
            uptime_secs,
            load1: loads.first().copied(),
            load5: loads.get(1).copied(),
            load15: loads.get(2).copied(),
            mem_total_kb,
            mem_used_percent,
            swap_total_kb,
            swap_used_kb,
            self_update_helper_ready: Some(crate::self_update::is_self_update_helper_ready()),
            cpu_percent,
            cpu_breakdown,
            cpu_per_core,
            mem_available_kb,
            mem_cached_buffers_kb,
            swap_in_bps,
            swap_out_bps,
            mounts,
            disk_read_bps,
            disk_write_bps,
            net_interfaces,
            boot_time_ts,
            process_count,
            zombie_count,
            failed_units,
            watchlist_services,
            reboot_required,
            time_sync_status,
            hostname,
            primary_ip,
            metric_errors: if errors.is_empty() {
                None
            } else {
                Some(errors)
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct MemInfoParsed {
    total_kb: Option<u64>,
    available_kb: Option<u64>,
    cached_buffers_kb: Option<u64>,
    swap_total_kb: Option<u64>,
    swap_free_kb: Option<u64>,
}

fn parse_meminfo(content: &str) -> MemInfoParsed {
    let mut total_kb = None;
    let mut free_kb = None;
    let mut available_kb = None;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    let mut sreclaim_kb = 0u64;
    let mut has_cache_fields = false;
    let mut swap_total_kb = None;
    let mut swap_free_kb = None;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let key = match parts.next() {
            Some(k) => k,
            None => continue,
        };
        let val = match parts.next().and_then(|v| v.parse::<u64>().ok()) {
            Some(v) => v,
            None => continue,
        };
        match key {
            "MemTotal:" => total_kb = Some(val),
            "MemFree:" => free_kb = Some(val),
            "MemAvailable:" => available_kb = Some(val),
            "Buffers:" => {
                buffers_kb = val;
                has_cache_fields = true;
            }
            "Cached:" => {
                cached_kb = val;
                has_cache_fields = true;
            }
            "SReclaimable:" => {
                sreclaim_kb = val;
                has_cache_fields = true;
            }
            "SwapTotal:" => swap_total_kb = Some(val),
            "SwapFree:" => swap_free_kb = Some(val),
            _ => {}
        }
    }

    if available_kb.is_none() {
        if let Some(free) = free_kb {
            available_kb = Some(
                free.saturating_add(buffers_kb)
                    .saturating_add(cached_kb)
                    .saturating_add(sreclaim_kb),
            );
        }
    }
    let cached_buffers_kb = if has_cache_fields {
        Some(
            buffers_kb
                .saturating_add(cached_kb)
                .saturating_add(sreclaim_kb),
        )
    } else {
        None
    };

    MemInfoParsed {
        total_kb,
        available_kb,
        cached_buffers_kb,
        swap_total_kb,
        swap_free_kb,
    }
}

fn parse_proc_stat(content: &str) -> (Option<CpuSample>, Vec<CpuSample>, Option<i64>) {
    let mut agg = None;
    let mut per_core = Vec::new();
    let mut btime = None;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let tag = match parts.next() {
            Some(t) => t,
            None => continue,
        };
        if tag == "cpu" {
            agg = parse_cpu_fields(&mut parts);
        } else if let Some(rest) = tag.strip_prefix("cpu") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Some(s) = parse_cpu_fields(&mut parts) {
                    per_core.push(s);
                }
            }
        } else if tag == "btime" {
            btime = parts.next().and_then(|v| v.parse::<i64>().ok());
        }
    }

    (agg, per_core, btime)
}

fn parse_cpu_fields<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<CpuSample> {
    let vals: Vec<u64> = parts
        .take(8)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    Some(CpuSample {
        user: vals[0],
        nice: vals[1],
        system: vals[2],
        idle: vals[3],
        iowait: vals.get(4).copied().unwrap_or(0),
        irq: vals.get(5).copied().unwrap_or(0),
        softirq: vals.get(6).copied().unwrap_or(0),
        steal: vals.get(7).copied().unwrap_or(0),
    })
}

fn parse_vmstat_swap(content: &str) -> Option<(u64, u64)> {
    let mut pswpin = None;
    let mut pswpout = None;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        match (
            parts.next(),
            parts.next().and_then(|v| v.parse::<u64>().ok()),
        ) {
            (Some("pswpin"), Some(v)) => pswpin = Some(v),
            (Some("pswpout"), Some(v)) => pswpout = Some(v),
            _ => {}
        }
    }
    match (pswpin, pswpout) {
        (Some(i), Some(o)) => Some((i, o)),
        _ => None,
    }
}

pub fn is_pseudo_fs(fs_type: &str) -> bool {
    let lower = fs_type.trim().to_ascii_lowercase();
    PSEUDO_FS_TYPES.contains(&lower.as_str()) || lower.starts_with("cgroup")
}

/// Mount points that duplicate a real device already mounted at its root.
///
/// systemd sandboxing (PrivateTmp, ReadWritePaths, ProtectHome) bind-mounts the
/// same major:minor at paths such as `/tmp` or `/var/lib/astermon-node` with a
/// non-"/" root inside the device. `/proc/mounts` shows these as separate
/// filesystems, so without this filter the same 25 GiB disk is reported four
/// times and the "worst" mount differs from screen to screen.
///
/// The rule is deliberately narrow so a genuinely separate filesystem is never
/// hidden: a mount is dropped only when its major:minor is also mounted
/// somewhere with root "/", and this particular mount's root is not "/".
/// Placeholder redirects under `/systemd/` are dropped even when no real mount
/// shares the device, because they never contain data.
pub fn parse_mountinfo_duplicates(mountinfo: &str) -> HashSet<String> {
    struct Entry {
        major_minor: String,
        root: String,
        mount: String,
    }
    let mut entries = Vec::new();
    for line in mountinfo.lines() {
        // Format: id parent major:minor root mountpoint options ... - fs source superopts
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 {
            continue;
        }
        entries.push(Entry {
            major_minor: fields[2].to_string(),
            root: unescape_mount_path(fields[3]),
            mount: unescape_mount_path(fields[4]),
        });
    }

    let mut root_devices: HashSet<&str> = HashSet::new();
    for entry in &entries {
        if entry.root == "/" {
            root_devices.insert(entry.major_minor.as_str());
        }
    }

    let mut drop = HashSet::new();
    for entry in &entries {
        let placeholder = entry.root.starts_with("/systemd/");
        let bind_of_root = entry.root != "/" && root_devices.contains(entry.major_minor.as_str());
        if placeholder || bind_of_root {
            drop.insert(entry.mount.clone());
        }
    }
    drop
}

fn unescape_mount_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

pub fn parse_real_mounts(
    proc_mounts: &str,
    statvfs_fn: fn(&str) -> Option<StatVfsInfo>,
) -> Vec<MountMetric> {
    parse_real_mounts_skipping(proc_mounts, statvfs_fn, &HashSet::new())
}

pub fn parse_real_mounts_skipping(
    proc_mounts: &str,
    statvfs_fn: fn(&str) -> Option<StatVfsInfo>,
    skip: &HashSet<String>,
) -> Vec<MountMetric> {
    let mut seen_mounts = HashSet::new();
    let mut out = Vec::new();
    for line in proc_mounts.lines() {
        let mut parts = line.split_whitespace();
        let _dev = match parts.next() {
            Some(d) => d,
            None => continue,
        };
        let mount_raw = match parts.next() {
            Some(m) => m,
            None => continue,
        };
        let fs_type = match parts.next() {
            Some(f) => f,
            None => continue,
        };
        if is_pseudo_fs(fs_type) {
            continue;
        }
        let mount = unescape_mount_path(mount_raw);
        if skip.contains(&mount) {
            continue;
        }
        if !seen_mounts.insert(mount.clone()) {
            continue;
        }
        let Some(info) = statvfs_fn(&mount) else {
            continue;
        };
        if info.total_bytes == 0 {
            continue;
        }
        let used_percent =
            (((info.used_bytes as f64 / info.total_bytes as f64) * 100.0) * 10.0).round() / 10.0;
        let inode_used_percent = if info.total_inodes > 0 {
            let used_inodes = info.total_inodes.saturating_sub(info.free_inodes);
            let pct =
                ((used_inodes as f64 / info.total_inodes as f64) * 100.0 * 10.0).round() / 10.0;
            Some(pct as f32)
        } else {
            None
        };
        out.push(MountMetric {
            mount: truncate_str(&mount, 256),
            fs_type: truncate_str(fs_type, 64),
            total_bytes: info.total_bytes,
            used_bytes: info.used_bytes,
            free_bytes: info.free_bytes,
            used_percent: used_percent as f32,
            inode_used_percent,
        });
    }
    out
}

pub fn real_statvfs(mount: &str) -> Option<StatVfsInfo> {
    let c_path = CString::new(mount).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut st) };
    if rc != 0 {
        return None;
    }
    let frsize = if st.f_frsize > 0 {
        st.f_frsize as u64
    } else {
        st.f_bsize as u64
    };
    let total_bytes = (st.f_blocks as u64).saturating_mul(frsize);
    let free_bytes = (st.f_bavail as u64).saturating_mul(frsize);
    let bfree_bytes = (st.f_bfree as u64).saturating_mul(frsize);
    let used_bytes = total_bytes.saturating_sub(bfree_bytes);
    Some(StatVfsInfo {
        total_bytes,
        used_bytes,
        free_bytes,
        total_inodes: st.f_files as u64,
        free_inodes: st.f_ffree as u64,
    })
}

fn is_whole_block_device(name: &str) -> bool {
    if name.starts_with("sd")
        || name.starts_with("vd")
        || name.starts_with("xvd")
        || name.starts_with("hd")
    {
        let suffix = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        return suffix.is_empty();
    }
    if let Some(rest) = name.strip_prefix("nvme") {
        // nvme0n1 is whole disk; nvme0n1p1 is a partition
        return rest.contains('n') && !rest.contains('p');
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn parse_diskstats(content: &str) -> (u64, u64) {
    let mut sectors_read = 0u64;
    let mut sectors_written = 0u64;
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 {
            continue;
        }
        if !is_whole_block_device(parts[2]) {
            continue;
        }
        if let (Ok(r), Ok(w)) = (parts[5].parse::<u64>(), parts[9].parse::<u64>()) {
            sectors_read = sectors_read.saturating_add(r);
            sectors_written = sectors_written.saturating_add(w);
        }
    }
    (sectors_read, sectors_written)
}

struct NetDevRow {
    name: String,
    rx_bytes: u64,
    rx_errors: u64,
    rx_drops: u64,
    tx_bytes: u64,
    tx_errors: u64,
    tx_drops: u64,
}

fn parse_net_dev(content: &str) -> Vec<NetDevRow> {
    let mut out = Vec::new();
    for line in content.lines().skip(2) {
        let Some((iface_raw, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface_raw.trim();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|s| s.parse::<u64>().ok())
            .collect();
        if cols.len() < 12 {
            continue;
        }
        out.push(NetDevRow {
            name: iface.to_string(),
            rx_bytes: cols[0],
            rx_errors: cols[2],
            rx_drops: cols[3],
            tx_bytes: cols[8],
            tx_errors: cols[10],
            tx_drops: cols[11],
        });
    }
    out
}

fn count_processes(proc_root: &Path) -> Result<(u32, u32), std::io::Error> {
    let mut total = 0u32;
    let mut zombies = 0u32;
    for entry in std::fs::read_dir(proc_root)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name_s) = name.to_str() else {
            continue;
        };
        if !name_s.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        total = total.saturating_add(1);
        if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) {
            if let Some(rparen) = stat.rfind(')') {
                if let Some(state_char) = stat[rparen + 1..].trim_start().chars().next() {
                    if state_char == 'Z' {
                        zombies = zombies.saturating_add(1);
                    }
                }
            }
        }
    }
    Ok((total, zombies))
}

fn parse_os_release_pretty(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| truncate_str(v.trim_matches('"').trim_matches('\''), 128))
        .filter(|s| !s.is_empty())
}

/// Parses plain `systemctl list-units --failed --no-legend --plain` output (never `--output=json`).
pub fn parse_failed_units_plain(output: &str) -> Vec<FailedUnitMetric> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let first = parts.next()?;
            let unit = if first == "●" || first == "*" {
                parts.next()?
            } else {
                first
            }
            .trim();
            if unit.is_empty() {
                None
            } else {
                Some(FailedUnitMetric {
                    name: truncate_str(unit, 128),
                    since_ts: None,
                })
            }
        })
        .collect()
}

fn collect_failed_units_plain() -> Result<Vec<FailedUnitMetric>, String> {
    let out = Command::new("systemctl")
        .args(["list-units", "--failed", "--no-legend", "--plain"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(truncate_str(stderr.trim(), 128));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    Ok(parse_failed_units_plain(&stdout))
}

fn collect_watchlist_services(units: &[String]) -> Vec<ServiceStateMetric> {
    let mut out = Vec::new();
    for unit in units.iter().take(32) {
        let Ok(res) = Command::new("systemctl")
            .args([
                "show",
                unit,
                "--property=ActiveState,SubState",
                "--no-pager",
            ])
            .output()
        else {
            continue;
        };
        if !res.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&res.stdout);
        let mut active_state = None;
        let mut sub_state = None;
        for line in stdout.lines() {
            if let Some(v) = line.strip_prefix("ActiveState=") {
                active_state = Some(truncate_str(v.trim(), 64));
            } else if let Some(v) = line.strip_prefix("SubState=") {
                sub_state = Some(truncate_str(v.trim(), 64));
            }
        }
        if let Some(active) = active_state {
            out.push(ServiceStateMetric {
                name: truncate_str(unit, 128),
                active_state: active,
                sub_state,
            });
        }
    }
    out
}

fn detect_time_sync_status(run_root: &Path) -> String {
    if run_root.join("systemd/timesync/synchronized").exists()
        || Path::new("/run/systemd/timesync/synchronized").exists()
    {
        return "synced".to_string();
    }
    "unknown".to_string()
}

fn detect_primary_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        None
    } else {
        Some(ip.to_string())
    }
}

fn truncate_str(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) && end > 0 {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "astermon-collectors-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mock_statvfs(mount: &str) -> Option<StatVfsInfo> {
        match mount {
            "/" => Some(StatVfsInfo {
                total_bytes: 100_000_000_000,
                used_bytes: 40_000_000_000,
                free_bytes: 60_000_000_000,
                total_inodes: 1_000_000,
                free_inodes: 800_000,
            }),
            "/var/log" => Some(StatVfsInfo {
                total_bytes: 10_000_000_000,
                used_bytes: 9_000_000_000,
                free_bytes: 1_000_000_000,
                total_inodes: 500_000,
                free_inodes: 50_000,
            }),
            _ => None,
        }
    }

    #[test]
    fn collector_parses_proc_root_and_computes_delta_rates() {
        let root = temp_dir("proc");
        let proc = root.join("proc");
        let etc = root.join("etc");
        let run = root.join("run");
        let sys_net = root.join("sys_net");
        fs::create_dir_all(proc.join("sys/kernel")).unwrap();
        fs::create_dir_all(proc.join("net")).unwrap();
        fs::create_dir_all(proc.join("123")).unwrap();
        fs::create_dir_all(proc.join("124")).unwrap();
        fs::create_dir_all(&etc).unwrap();
        fs::create_dir_all(run.join("systemd/timesync")).unwrap();
        fs::create_dir_all(sys_net.join("eth0")).unwrap();

        fs::write(proc.join("uptime"), "12345.67 999.0\n").unwrap();
        fs::write(proc.join("loadavg"), "0.50 0.40 0.30 1/120 124\n").unwrap();
        fs::write(
            proc.join("meminfo"),
            "MemTotal: 8000000 kB\nMemFree: 1000000 kB\nMemAvailable: 5000000 kB\nBuffers: 200000 kB\nCached: 800000 kB\nSwapTotal: 2000000 kB\nSwapFree: 1500000 kB\n",
        )
        .unwrap();
        fs::write(proc.join("sys/kernel/osrelease"), "6.12.0-test\n").unwrap();
        fs::write(proc.join("sys/kernel/hostname"), "web-01\n").unwrap();
        fs::write(etc.join("os-release"), "PRETTY_NAME=\"Test Linux 1.0\"\n").unwrap();
        fs::write(
            proc.join("stat"),
            "cpu  1000 0 200 8000 100 0 0 0\ncpu0 500 0 100 4000 50 0 0 0\ncpu1 500 0 100 4000 50 0 0 0\nbtime 1700000000\n",
        )
        .unwrap();
        fs::write(proc.join("vmstat"), "pswpin 100\npswpout 50\n").unwrap();
        fs::write(
            proc.join("mounts"),
            "proc /proc proc rw 0 0\ntmpfs /run tmpfs rw 0 0\nefivarfs /sys/firmware/efi/efivars efivarfs rw 0 0\n/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /var/log xfs rw 0 0\n",
        )
        .unwrap();
        fs::write(
            proc.join("diskstats"),
            "   8       0 sda 100 0 1000 0 50 0 2000 0 0 0 0\n   8       1 sda1 100 0 1000 0 50 0 2000 0 0 0 0\n",
        )
        .unwrap();
        fs::write(
            proc.join("net/dev"),
            "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  eth0: 10000 10 1 2 0 0 0 0 20000 20 0 3 0 0 0 0\n",
        )
        .unwrap();
        fs::write(sys_net.join("eth0/operstate"), "up\n").unwrap();
        fs::write(proc.join("123/stat"), "123 (init) S 0 1 1 0 -1 0\n").unwrap();
        fs::write(proc.join("124/stat"), "124 (defunct) Z 123 1 1 0 -1 0\n").unwrap();
        fs::write(
            run.join("reboot-required"),
            "*** System restart required ***\n",
        )
        .unwrap();
        fs::write(run.join("systemd/timesync/synchronized"), "").unwrap();

        let mut collector =
            CollectorState::with_roots(&proc, &etc, &run, &sys_net, mock_statvfs, false);
        let t0 = Instant::now();
        let m1 = collector.collect_heartbeat_metrics_at(&[], t0);
        // First sample: rate metrics are None (pending, never fake 0)
        assert!(m1.cpu_percent.is_none());
        assert!(m1.swap_in_bps.is_none());
        assert!(m1.disk_read_bps.is_none());
        assert_eq!(m1.mem_available_kb, Some(5_000_000));
        assert_eq!(m1.mem_cached_buffers_kb, Some(1_000_000));
        assert_eq!(m1.boot_time_ts, Some(1_700_000_000));
        assert_eq!(m1.process_count, Some(2));
        assert_eq!(m1.zombie_count, Some(1));
        assert_eq!(m1.reboot_required, Some(true));
        assert_eq!(m1.time_sync_status.as_deref(), Some("synced"));
        assert_eq!(m1.hostname.as_deref(), Some("web-01"));
        let mounts = m1.mounts.as_ref().unwrap();
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0].mount, "/");
        assert_eq!(mounts[1].mount, "/var/log");
        assert_eq!(mounts[1].inode_used_percent, Some(90.0));

        // Second sample 10s later
        fs::write(
            proc.join("stat"),
            "cpu  1200 0 300 8700 100 0 0 0\ncpu0 600 0 150 4350 50 0 0 0\ncpu1 600 0 150 4350 50 0 0 0\nbtime 1700000000\n",
        )
        .unwrap();
        fs::write(proc.join("vmstat"), "pswpin 110\npswpout 55\n").unwrap();
        fs::write(
            proc.join("diskstats"),
            "   8       0 sda 100 0 1200 0 50 0 2400 0 0 0 0\n",
        )
        .unwrap();
        fs::write(
            proc.join("net/dev"),
            "Inter-|\n face |\n  eth0: 20000 10 1 2 0 0 0 0 50000 20 0 3 0 0 0 0\n",
        )
        .unwrap();

        let t1 = t0 + Duration::from_secs(10);
        let m2 = collector.collect_heartbeat_metrics_at(&[], t1);
        assert_eq!(m2.cpu_percent, Some(30.0));
        assert_eq!(m2.cpu_per_core.as_deref(), Some(&[30.0, 30.0][..]));
        assert_eq!(m2.swap_in_bps, Some(4096));
        assert_eq!(m2.swap_out_bps, Some(2048));
        assert_eq!(m2.disk_read_bps, Some(10240));
        assert_eq!(m2.disk_write_bps, Some(20480));
        let nets = m2.net_interfaces.as_ref().unwrap();
        assert_eq!(nets.len(), 1);
        assert_eq!(nets[0].name, "eth0");
        assert_eq!(nets[0].rx_bps, Some(1000));
        assert_eq!(nets[0].tx_bps, Some(3000));
        assert_eq!(nets[0].link_up, Some(true));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_failed_units_plain_ignores_headers_and_extracts_unit_names() {
        let sample = "● nginx.service loaded failed failed A high performance web server\n  postfix.service loaded failed failed Postfix Mail Transport Agent\n";
        let units = parse_failed_units_plain(sample);
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].name, "nginx.service");
        assert_eq!(units[1].name, "postfix.service");
    }

    // systemd `PrivateTmp=true`: the node unit sees /tmp bind-mounted from a
    // private directory on the root device (253:0) while "/" is also 253:0.
    const MOUNTINFO_PRIVATE_TMP: &str = "\
36 25 253:0 / / rw,relatime - xfs /dev/mapper/root rw
37 25 253:0 /tmp/systemd-private-abc-astermon-node.service-P0EXgK/tmp /tmp rw,relatime - xfs /dev/mapper/root rw
38 25 253:0 /var/lib/astermon-node /var/lib/astermon-node rw,relatime - xfs /dev/mapper/root rw
39 25 253:0 /var/tmp/systemd-private-abc-astermon-node.service-gol7Dq/tmp /var/tmp rw,relatime - xfs /dev/mapper/root rw
40 25 0:28 /systemd/inaccessible/dir /home ro - tmpfs tmpfs ro
41 25 8:2 / /boot ro,relatime - xfs /dev/sda2 ro
";

    #[test]
    fn mountinfo_duplicates_drop_sandbox_binds_of_the_root_device() {
        let skip = parse_mountinfo_duplicates(MOUNTINFO_PRIVATE_TMP);
        assert!(skip.contains("/tmp"));
        assert!(skip.contains("/var/lib/astermon-node"));
        assert!(skip.contains("/var/tmp"));
        // The root device itself and real separate filesystems are kept.
        assert!(!skip.contains("/"));
        assert!(!skip.contains("/boot"));
    }

    #[test]
    fn mountinfo_duplicates_tolerate_missing_mountinfo() {
        // Old agents or restricted containers may not expose mountinfo; the
        // filter must then hide nothing.
        let skip = parse_mountinfo_duplicates("");
        assert!(skip.is_empty());
    }

    // The ReadWritePaths layout mounts a data directory from its own device
    // (8:33) while "/" is 253:0. That data directory is a real filesystem and
    // must never be hidden.
    const MOUNTINFO_READWRITE_PATHS: &str = "\
36 25 253:0 / / rw,relatime - xfs /dev/mapper/root rw
37 25 8:33 / /srv/astermon-data rw,relatime - xfs /dev/sdb1 rw
";

    #[test]
    fn mountinfo_duplicates_keep_real_separate_filesystems() {
        let skip = parse_mountinfo_duplicates(MOUNTINFO_READWRITE_PATHS);
        assert!(skip.is_empty());
    }

    fn mock_statvfs_shared(_mount: &str) -> Option<StatVfsInfo> {
        Some(StatVfsInfo {
            total_bytes: 44_700_000_000,
            used_bytes: 25_500_000_000,
            free_bytes: 19_200_000_000,
            total_inodes: 10_000_000,
            free_inodes: 9_000_000,
        })
    }

    #[test]
    fn parse_real_mounts_skipping_dedupes_sandbox_binds() {
        let mounts = "\
/dev/mapper/root / xfs rw 0 0
/dev/mapper/root /tmp xfs rw 0 0
/dev/mapper/root /var/lib/astermon-node xfs rw 0 0
/dev/mapper/root /var/tmp xfs rw 0 0
/dev/sda2 /boot xfs ro 0 0
";
        let skip = parse_mountinfo_duplicates(MOUNTINFO_PRIVATE_TMP);
        let parsed = parse_real_mounts_skipping(mounts, mock_statvfs_shared, &skip);
        let labels: Vec<&str> = parsed.iter().map(|m| m.mount.as_str()).collect();
        assert_eq!(labels, vec!["/", "/boot"]);
    }
}
