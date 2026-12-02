-- Proactive node alerts (disk, memory, failed units, load, offline) with history and acknowledge.

CREATE TABLE IF NOT EXISTS ops_alerts (
    id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    severity TEXT NOT NULL DEFAULT 'warning',
    bucket INTEGER NOT NULL DEFAULT 1,
    value REAL NOT NULL DEFAULT 0,
    threshold REAL NOT NULL DEFAULT 0,
    message TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    last_notified_at INTEGER NOT NULL,
    resolved_at INTEGER,
    acked_by INTEGER,
    acked_at INTEGER
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_ops_alerts_open_unique
    ON ops_alerts(node_id, kind) WHERE status = 'open';
CREATE INDEX IF NOT EXISTS idx_ops_alerts_created ON ops_alerts(created_at DESC);
