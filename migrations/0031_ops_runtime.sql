-- Stage B: Ops Agent runtime tables (ops_runs, ops_steps, push_subscriptions).

CREATE TABLE IF NOT EXISTS ops_runs (
    id             TEXT PRIMARY KEY,
    user_id        INTEGER NOT NULL REFERENCES users(id),
    node_id        TEXT NOT NULL REFERENCES nodes(id),
    prompt         TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    status         TEXT NOT NULL CHECK (status IN (
        'queued',
        'running',
        'waiting_approval',
        'completed',
        'failed',
        'cancelled',
        'timed_out'
    )),
    model          TEXT NOT NULL DEFAULT '',
    input_tokens   INTEGER NOT NULL DEFAULT 0,
    output_tokens  INTEGER NOT NULL DEFAULT 0,
    active_ms      INTEGER NOT NULL DEFAULT 0,
    paused_at      INTEGER,
    final_summary  TEXT,
    error          TEXT,
    created_at     INTEGER NOT NULL,
    started_at     INTEGER,
    finished_at    INTEGER
);
CREATE INDEX IF NOT EXISTS idx_ops_runs_user_created ON ops_runs(user_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_ops_runs_node_created ON ops_runs(node_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_ops_runs_status ON ops_runs(status);

CREATE TABLE IF NOT EXISTS ops_steps (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id      TEXT NOT NULL REFERENCES ops_runs(id) ON DELETE CASCADE,
    seq         INTEGER NOT NULL,
    step_type   TEXT NOT NULL CHECK (step_type IN (
        'thought',
        'tool_call',
        'tool_result',
        'approval_wait',
        'approval_resumed',
        'summary',
        'error'
    )),
    tool        TEXT,
    args_json   TEXT,
    output_json TEXT,
    approval_id TEXT,
    status      TEXT NOT NULL DEFAULT 'ok',
    created_at  INTEGER NOT NULL,
    UNIQUE(run_id, seq)
);
CREATE INDEX IF NOT EXISTS idx_ops_steps_run_seq ON ops_steps(run_id, seq ASC);

CREATE TABLE IF NOT EXISTS push_subscriptions (
    id         TEXT PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    endpoint   TEXT NOT NULL,
    p256dh     TEXT NOT NULL,
    auth       TEXT NOT NULL,
    user_agent TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    UNIQUE(user_id, endpoint)
);
CREATE INDEX IF NOT EXISTS idx_push_subs_user ON push_subscriptions(user_id);
