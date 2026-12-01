-- Additive migration A2: Hub-Agent core tables (nodes, node_keys,
-- enrollment_tokens, approvals, ops_audit) + DB-level state machine &
-- append-only triggers.

CREATE TABLE IF NOT EXISTS nodes (
    id              TEXT PRIMARY KEY,
    label           TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'enrolled' CHECK (status IN ('enrolled', 'revoked')),
    agent_version   TEXT NOT NULL DEFAULT '',
    supported_tools TEXT NOT NULL DEFAULT '[]',
    last_seen_at    INTEGER,
    created_at      INTEGER NOT NULL,
    revoked_at      INTEGER
);

CREATE TABLE IF NOT EXISTS node_keys (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id    TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    pubkey_b64 TEXT NOT NULL,
    active     INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    revoked_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_node_keys_node ON node_keys(node_id, active);

CREATE TABLE IF NOT EXISTS enrollment_tokens (
    id           TEXT PRIMARY KEY,
    token_hash   TEXT NOT NULL UNIQUE,
    label        TEXT NOT NULL,
    created_by   INTEGER NOT NULL REFERENCES users(id),
    expires_at   INTEGER NOT NULL,
    used_at      INTEGER,
    used_node_id TEXT,
    created_at   INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS approvals (
    id              TEXT PRIMARY KEY,
    run_id          TEXT,
    node_id         TEXT NOT NULL,
    tool            TEXT NOT NULL,
    tool_version    INTEGER NOT NULL,
    args_json       TEXT NOT NULL,
    action_hash     TEXT NOT NULL,
    risk_level      TEXT NOT NULL CHECK (risk_level IN ('low', 'high')),
    requested_by    INTEGER NOT NULL REFERENCES users(id),
    status          TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'denied', 'expired', 'consumed')),
    decided_by      INTEGER REFERENCES users(id),
    decision_reason TEXT,
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL,
    decided_at      INTEGER,
    consumed_at     INTEGER
);
CREATE INDEX IF NOT EXISTS idx_approvals_status ON approvals(status, expires_at);
CREATE INDEX IF NOT EXISTS idx_approvals_node ON approvals(node_id, status);

-- Enforce approval state machine transitions at the database level:
-- pending -> approved | denied | expired
-- approved -> consumed | expired
-- terminal states (denied, expired, consumed) cannot transition further.
CREATE TRIGGER IF NOT EXISTS trg_approvals_state_machine
BEFORE UPDATE OF status ON approvals
FOR EACH ROW
WHEN NOT (
    (OLD.status = 'pending' AND NEW.status IN ('approved', 'denied', 'expired'))
    OR (OLD.status = 'approved' AND NEW.status IN ('consumed', 'expired'))
    OR (OLD.status = NEW.status)
)
BEGIN
    SELECT RAISE(ABORT, 'invalid approval state transition');
END;

CREATE TABLE IF NOT EXISTS ops_audit (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    ts          INTEGER NOT NULL,
    user_id     INTEGER,
    run_id      TEXT,
    node_id     TEXT,
    tool        TEXT,
    action_hash TEXT,
    approval_id TEXT,
    event_type  TEXT NOT NULL,
    status      TEXT NOT NULL,
    summary     TEXT NOT NULL,
    prev_hash   TEXT NOT NULL,
    hash        TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ops_audit_ts ON ops_audit(ts DESC);
CREATE INDEX IF NOT EXISTS idx_ops_audit_node ON ops_audit(node_id, seq DESC);
CREATE INDEX IF NOT EXISTS idx_ops_audit_run ON ops_audit(run_id, seq ASC);

-- Enforce append-only ops_audit table at the database level.
CREATE TRIGGER IF NOT EXISTS trg_ops_audit_no_update
BEFORE UPDATE ON ops_audit
BEGIN
    SELECT RAISE(ABORT, 'ops_audit is append-only');
END;

CREATE TRIGGER IF NOT EXISTS trg_ops_audit_no_delete
BEFORE DELETE ON ops_audit
BEGIN
    SELECT RAISE(ABORT, 'ops_audit is append-only');
END;
