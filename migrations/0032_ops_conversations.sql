-- Persistent per-user Ops Agent conversations and multi-node run scope.

CREATE TABLE IF NOT EXISTS ops_conversations (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    scope_mode TEXT NOT NULL DEFAULT 'all',
    scope_node_ids TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_ops_conversations_user_updated
    ON ops_conversations(user_id, updated_at DESC);

ALTER TABLE ops_runs ADD COLUMN conversation_id TEXT;
ALTER TABLE ops_runs ADD COLUMN scope_node_ids TEXT NOT NULL DEFAULT '[]';
ALTER TABLE ops_runs ADD COLUMN cost_usd REAL NOT NULL DEFAULT 0.0;
