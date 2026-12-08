CREATE TABLE IF NOT EXISTS hub_release_cache (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    latest_version TEXT,
    release_url TEXT,
    last_successful_check_at INTEGER,
    last_attempt_at INTEGER,
    last_error TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    next_allowed_at INTEGER
);
