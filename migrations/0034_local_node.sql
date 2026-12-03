-- Local node flag, default read-only mutation gate, nullable created_by on system-provisioned local enrollment tokens,
-- and migration of legacy hub-colocated-node label.
ALTER TABLE nodes ADD COLUMN is_local INTEGER NOT NULL DEFAULT 0;
ALTER TABLE nodes ADD COLUMN local_mutate_enabled INTEGER NOT NULL DEFAULT 0;

CREATE TABLE enrollment_tokens_new (
    id           TEXT PRIMARY KEY,
    token_hash   TEXT NOT NULL UNIQUE,
    label        TEXT NOT NULL,
    created_by   INTEGER REFERENCES users(id),
    expires_at   INTEGER NOT NULL,
    used_at      INTEGER,
    used_node_id TEXT,
    created_at   INTEGER NOT NULL,
    is_local     INTEGER NOT NULL DEFAULT 0
);

INSERT INTO enrollment_tokens_new (id, token_hash, label, created_by, expires_at, used_at, used_node_id, created_at, is_local)
SELECT id, token_hash, label, created_by, expires_at, used_at, used_node_id, created_at, 0
FROM enrollment_tokens;

DROP TABLE enrollment_tokens;
ALTER TABLE enrollment_tokens_new RENAME TO enrollment_tokens;

UPDATE nodes
SET is_local = 1,
    label = 'This server'
WHERE label = 'hub-colocated-node';
