//! 1-minute SQLite telemetry rollups (`node_metric_rollups`) and history queries.

use std::{
    ffi::CString,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use serde::Serialize;
use sqlx::{Row, SqlitePool};

use crate::ops::fleet_status::NodeMetricSample;

pub const BUCKET_MS: i64 = 60_000;
pub const MIN_FREE_DISK_BYTES: u64 = 500 * 1024 * 1024;
pub const MAX_HISTORY_POINTS: usize = 500;

static ROLLUPS_PAUSED: AtomicBool = AtomicBool::new(false);

pub fn rollups_paused() -> bool {
    ROLLUPS_PAUSED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Default)]
pub struct RollupInput {
    pub cpu_percent: Option<f64>,
    pub load1: Option<f64>,
    pub mem_used_percent: Option<f64>,
    pub swap_io_bps: Option<f64>,
    pub disk_worst_percent: Option<f64>,
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub ts: i64,
    pub cpu_percent: Option<f64>,
    pub cpu_max: Option<f64>,
    pub load1: Option<f64>,
    pub load1_max: Option<f64>,
    pub mem_used_percent: Option<f64>,
    pub mem_used_max: Option<f64>,
    pub swap_io_bps: Option<f64>,
    pub disk_worst_percent: Option<f64>,
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResponse {
    pub node_id: String,
    pub range: String,
    pub points: Vec<HistoryPoint>,
}

pub fn free_disk_bytes(path: &Path) -> Option<u64> {
    let target = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(Path::new("/"))
    };
    let c_path = CString::new(target.to_string_lossy().as_bytes()).ok()?;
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
    Some((st.f_bavail as u64).saturating_mul(frsize))
}

pub fn should_pause_rollup_writes(data_dir: &Path) -> bool {
    let paused = free_disk_bytes(data_dir)
        .map(|free| free < MIN_FREE_DISK_BYTES)
        .unwrap_or(false);
    ROLLUPS_PAUSED.store(paused, Ordering::Relaxed);
    paused
}

pub fn bucket_start_ms(ts_ms: i64) -> i64 {
    ts_ms.div_euclid(BUCKET_MS) * BUCKET_MS
}

pub async fn record_rollup_sample_with_free_check(
    db: &SqlitePool,
    free_bytes_opt: Option<u64>,
    node_id: &str,
    ts_ms: i64,
    input: &RollupInput,
) -> Result<bool, sqlx::Error> {
    let paused = free_bytes_opt
        .map(|b| b < MIN_FREE_DISK_BYTES)
        .unwrap_or(false);
    ROLLUPS_PAUSED.store(paused, Ordering::Relaxed);
    if paused {
        return Ok(false);
    }

    let bucket_ts = bucket_start_ms(ts_ms);
    sqlx::query(
        r#"
        INSERT INTO node_metric_rollups (
            node_id, bucket_ts, sample_count,
            cpu_avg, cpu_max,
            load1_avg, load1_max,
            mem_used_avg, mem_used_max,
            swap_io_avg, swap_io_max,
            disk_worst_avg, disk_worst_max,
            net_rx_avg, net_tx_avg
        ) VALUES (?1, ?2, 1, ?3, ?3, ?4, ?4, ?5, ?5, ?6, ?6, ?7, ?7, ?8, ?9)
        ON CONFLICT(node_id, bucket_ts) DO UPDATE SET
            cpu_avg = CASE
                WHEN excluded.cpu_avg IS NULL THEN node_metric_rollups.cpu_avg
                WHEN node_metric_rollups.cpu_avg IS NULL THEN excluded.cpu_avg
                ELSE (node_metric_rollups.cpu_avg * node_metric_rollups.sample_count + excluded.cpu_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            cpu_max = CASE
                WHEN excluded.cpu_max IS NULL THEN node_metric_rollups.cpu_max
                WHEN node_metric_rollups.cpu_max IS NULL THEN excluded.cpu_max
                ELSE MAX(node_metric_rollups.cpu_max, excluded.cpu_max)
            END,
            load1_avg = CASE
                WHEN excluded.load1_avg IS NULL THEN node_metric_rollups.load1_avg
                WHEN node_metric_rollups.load1_avg IS NULL THEN excluded.load1_avg
                ELSE (node_metric_rollups.load1_avg * node_metric_rollups.sample_count + excluded.load1_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            load1_max = CASE
                WHEN excluded.load1_max IS NULL THEN node_metric_rollups.load1_max
                WHEN node_metric_rollups.load1_max IS NULL THEN excluded.load1_max
                ELSE MAX(node_metric_rollups.load1_max, excluded.load1_max)
            END,
            mem_used_avg = CASE
                WHEN excluded.mem_used_avg IS NULL THEN node_metric_rollups.mem_used_avg
                WHEN node_metric_rollups.mem_used_avg IS NULL THEN excluded.mem_used_avg
                ELSE (node_metric_rollups.mem_used_avg * node_metric_rollups.sample_count + excluded.mem_used_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            mem_used_max = CASE
                WHEN excluded.mem_used_max IS NULL THEN node_metric_rollups.mem_used_max
                WHEN node_metric_rollups.mem_used_max IS NULL THEN excluded.mem_used_max
                ELSE MAX(node_metric_rollups.mem_used_max, excluded.mem_used_max)
            END,
            swap_io_avg = CASE
                WHEN excluded.swap_io_avg IS NULL THEN node_metric_rollups.swap_io_avg
                WHEN node_metric_rollups.swap_io_avg IS NULL THEN excluded.swap_io_avg
                ELSE (node_metric_rollups.swap_io_avg * node_metric_rollups.sample_count + excluded.swap_io_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            swap_io_max = CASE
                WHEN excluded.swap_io_max IS NULL THEN node_metric_rollups.swap_io_max
                WHEN node_metric_rollups.swap_io_max IS NULL THEN excluded.swap_io_max
                ELSE MAX(node_metric_rollups.swap_io_max, excluded.swap_io_max)
            END,
            disk_worst_avg = CASE
                WHEN excluded.disk_worst_avg IS NULL THEN node_metric_rollups.disk_worst_avg
                WHEN node_metric_rollups.disk_worst_avg IS NULL THEN excluded.disk_worst_avg
                ELSE (node_metric_rollups.disk_worst_avg * node_metric_rollups.sample_count + excluded.disk_worst_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            disk_worst_max = CASE
                WHEN excluded.disk_worst_max IS NULL THEN node_metric_rollups.disk_worst_max
                WHEN node_metric_rollups.disk_worst_max IS NULL THEN excluded.disk_worst_max
                ELSE MAX(node_metric_rollups.disk_worst_max, excluded.disk_worst_max)
            END,
            net_rx_avg = CASE
                WHEN excluded.net_rx_avg IS NULL THEN node_metric_rollups.net_rx_avg
                WHEN node_metric_rollups.net_rx_avg IS NULL THEN excluded.net_rx_avg
                ELSE (node_metric_rollups.net_rx_avg * node_metric_rollups.sample_count + excluded.net_rx_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            net_tx_avg = CASE
                WHEN excluded.net_tx_avg IS NULL THEN node_metric_rollups.net_tx_avg
                WHEN node_metric_rollups.net_tx_avg IS NULL THEN excluded.net_tx_avg
                ELSE (node_metric_rollups.net_tx_avg * node_metric_rollups.sample_count + excluded.net_tx_avg)
                     / (node_metric_rollups.sample_count + 1)
            END,
            sample_count = node_metric_rollups.sample_count + 1
        "#,
    )
    .bind(node_id)
    .bind(bucket_ts)
    .bind(input.cpu_percent)
    .bind(input.load1)
    .bind(input.mem_used_percent)
    .bind(input.swap_io_bps)
    .bind(input.disk_worst_percent)
    .bind(input.net_rx_bps)
    .bind(input.net_tx_bps)
    .execute(db)
    .await?;

    Ok(true)
}

pub async fn prune_old_rollups(
    db: &SqlitePool,
    now_ms: i64,
    retention_days: u32,
) -> Result<u64, sqlx::Error> {
    let days = retention_days.clamp(1, 30) as i64;
    let cutoff = now_ms - days * 86_400_000;
    let res = sqlx::query("DELETE FROM node_metric_rollups WHERE bucket_ts < ?1")
        .bind(cutoff)
        .execute(db)
        .await?;
    Ok(res.rows_affected())
}

pub fn range_duration_ms(range: &str) -> Option<i64> {
    match range {
        "15m" => Some(15 * 60_000),
        "1h" => Some(60 * 60_000),
        "6h" => Some(6 * 60 * 60_000),
        "24h" => Some(24 * 60 * 60_000),
        "7d" => Some(7 * 24 * 60 * 60_000),
        _ => None,
    }
}

pub async fn query_node_history(
    db: &SqlitePool,
    node_id: &str,
    range: &str,
    now_ms: i64,
    ring_samples: &[NodeMetricSample],
) -> Result<HistoryResponse, sqlx::Error> {
    let norm_range = if range_duration_ms(range).is_some() {
        range
    } else {
        "1h"
    };
    let span = range_duration_ms(norm_range).unwrap_or(60 * 60_000);
    let since = now_ms.saturating_sub(span);

    if norm_range == "15m" {
        let mut pts: Vec<HistoryPoint> = ring_samples
            .iter()
            .filter(|s| s.ts >= since)
            .map(|s| HistoryPoint {
                ts: s.ts,
                cpu_percent: s.cpu_percent,
                cpu_max: s.cpu_percent,
                load1: s.load1,
                load1_max: s.load1,
                mem_used_percent: s.mem_used_percent,
                mem_used_max: s.mem_used_percent,
                swap_io_bps: None,
                disk_worst_percent: None,
                net_rx_bps: None,
                net_tx_bps: None,
            })
            .collect();
        downsample_in_place(&mut pts, MAX_HISTORY_POINTS);
        return Ok(HistoryResponse {
            node_id: node_id.to_string(),
            range: norm_range.to_string(),
            points: pts,
        });
    }

    let rows = sqlx::query(
        r#"
        SELECT bucket_ts, cpu_avg, cpu_max, load1_avg, load1_max,
               mem_used_avg, mem_used_max, swap_io_avg, disk_worst_avg,
               net_rx_avg, net_tx_avg
        FROM node_metric_rollups
        WHERE node_id = ?1 AND bucket_ts >= ?2
        ORDER BY bucket_ts ASC
        "#,
    )
    .bind(node_id)
    .bind(since)
    .fetch_all(db)
    .await?;

    let mut pts: Vec<HistoryPoint> = rows
        .into_iter()
        .map(|r| HistoryPoint {
            ts: r.get("bucket_ts"),
            cpu_percent: r.get("cpu_avg"),
            cpu_max: r.get("cpu_max"),
            load1: r.get("load1_avg"),
            load1_max: r.get("load1_max"),
            mem_used_percent: r.get("mem_used_avg"),
            mem_used_max: r.get("mem_used_max"),
            swap_io_bps: r.get("swap_io_avg"),
            disk_worst_percent: r.get("disk_worst_avg"),
            net_rx_bps: r.get("net_rx_avg"),
            net_tx_bps: r.get("net_tx_avg"),
        })
        .collect();
    downsample_in_place(&mut pts, MAX_HISTORY_POINTS);

    Ok(HistoryResponse {
        node_id: node_id.to_string(),
        range: norm_range.to_string(),
        points: pts,
    })
}

/// Recent 5-minute averages from `node_metric_rollups` for sustained threshold checks.
pub async fn recent_5m_averages(
    db: &SqlitePool,
    node_id: &str,
    now_ms: i64,
) -> Result<(Option<f64>, Option<f64>), sqlx::Error> {
    let since = now_ms.saturating_sub(5 * 60_000);
    let row = sqlx::query(
        r#"
        SELECT AVG(cpu_avg) AS cpu_5m, AVG(swap_io_avg) AS swap_io_5m
        FROM node_metric_rollups
        WHERE node_id = ?1 AND bucket_ts >= ?2
        "#,
    )
    .bind(node_id)
    .bind(since)
    .fetch_one(db)
    .await?;
    Ok((row.get("cpu_5m"), row.get("swap_io_5m")))
}

fn downsample_in_place(pts: &mut Vec<HistoryPoint>, max_points: usize) {
    if pts.len() <= max_points || max_points == 0 {
        return;
    }
    let step = (pts.len() as f64) / (max_points as f64);
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let idx = ((i as f64) * step).floor() as usize;
        if let Some(p) = pts.get(idx) {
            out.push(p.clone());
        }
    }
    *pts = out;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connect;

    #[tokio::test]
    async fn rollups_upsert_prune_pause_and_cap_500_points() {
        let dir =
            std::env::temp_dir().join(format!("astermon-rollups-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = connect(&dir.join("test.db"), 2).await.unwrap();

        let base_ts = 1_700_000_040_000i64;
        // Pause writes below 500 MiB free disk
        let wrote_paused = record_rollup_sample_with_free_check(
            &db,
            Some(MIN_FREE_DISK_BYTES - 1),
            "node_1",
            base_ts,
            &RollupInput {
                cpu_percent: Some(50.0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(!wrote_paused);
        assert!(rollups_paused());

        // Two samples in the same 1m bucket average and track max
        assert!(record_rollup_sample_with_free_check(
            &db,
            Some(MIN_FREE_DISK_BYTES + 1024),
            "node_1",
            base_ts,
            &RollupInput {
                cpu_percent: Some(20.0),
                load1: Some(1.0),
                mem_used_percent: Some(40.0),
                ..Default::default()
            },
        )
        .await
        .unwrap());
        assert!(record_rollup_sample_with_free_check(
            &db,
            Some(MIN_FREE_DISK_BYTES + 1024),
            "node_1",
            base_ts + 15_000,
            &RollupInput {
                cpu_percent: Some(40.0),
                load1: Some(2.0),
                mem_used_percent: Some(50.0),
                ..Default::default()
            },
        )
        .await
        .unwrap());

        let hist = query_node_history(&db, "node_1", "1h", base_ts + 30_000, &[])
            .await
            .unwrap();
        assert_eq!(hist.points.len(), 1);
        assert!((hist.points[0].cpu_percent.unwrap() - 30.0).abs() < 0.01);
        assert!((hist.points[0].cpu_max.unwrap() - 40.0).abs() < 0.01);

        // Insert 600 buckets across 7d and verify query caps at <= 500 points
        let now = base_ts + 600 * BUCKET_MS;
        for i in 1..=600 {
            record_rollup_sample_with_free_check(
                &db,
                Some(MIN_FREE_DISK_BYTES + 1024),
                "node_2",
                base_ts + (i as i64) * BUCKET_MS,
                &RollupInput {
                    cpu_percent: Some(10.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
        let hist2 = query_node_history(&db, "node_2", "7d", now, &[])
            .await
            .unwrap();
        assert!(hist2.points.len() <= MAX_HISTORY_POINTS);
        assert_eq!(hist2.points.len(), MAX_HISTORY_POINTS);

        // Prune older than 1 day
        let pruned = prune_old_rollups(&db, now + 2 * 86_400_000, 1)
            .await
            .unwrap();
        assert!(pruned >= 600);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
