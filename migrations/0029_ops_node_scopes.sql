-- Additive migration A1: per-node RBAC scopes for ops permissions.
CREATE TABLE IF NOT EXISTS node_scopes (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    subject_type TEXT NOT NULL CHECK (subject_type IN ('user', 'group')),
    subject_id   INTEGER NOT NULL,
    node_id      TEXT NOT NULL,
    permission   TEXT NOT NULL CHECK (permission IN ('ops.run', 'ops.approve', 'ops.audit.read', 'ops.nodes.manage')),
    effect       TEXT NOT NULL CHECK (effect IN ('allow', 'deny')),
    created_at   INTEGER NOT NULL,
    UNIQUE(subject_type, subject_id, node_id, permission)
);

CREATE INDEX IF NOT EXISTS idx_node_scopes_subject ON node_scopes(subject_type, subject_id);
CREATE INDEX IF NOT EXISTS idx_node_scopes_node ON node_scopes(node_id, permission);
