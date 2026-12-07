-- 1-minute downsampled node telemetry rollups (default 7-day retention, configurable 1..=30 days).
CREATE TABLE IF NOT EXISTS node_metric_rollups (
    node_id         TEXT    NOT NULL,
    bucket_ts       INTEGER NOT NULL,
    sample_count    INTEGER NOT NULL DEFAULT 1,
    cpu_avg         REAL,
    cpu_max         REAL,
    load1_avg       REAL,
    load1_max       REAL,
    mem_used_avg    REAL,
    mem_used_max    REAL,
    swap_io_avg     REAL,
    swap_io_max     REAL,
    disk_worst_avg  REAL,
    disk_worst_max  REAL,
    net_rx_avg      REAL,
    net_tx_avg      REAL,
    PRIMARY KEY (node_id, bucket_ts)
);

CREATE INDEX IF NOT EXISTS idx_node_metric_rollups_bucket
    ON node_metric_rollups(bucket_ts);
