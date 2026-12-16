CREATE TABLE tasks (
    id TEXT PRIMARY KEY REFERENCES messages(id),
    board_id TEXT NOT NULL REFERENCES boards(id),
    channel TEXT NOT NULL,
    created_seq INTEGER NOT NULL,
    state TEXT NOT NULL
        CHECK (state IN ('waiting', 'ready', 'claimed', 'blocked', 'done', 'failed', 'cancelled')),
    block_reason TEXT CHECK (block_reason IN
        ('needs_input', 'awaiting_approval', 'expired_too_often', 'dependency_failed')),
    creator TEXT NOT NULL,
    creator_kind TEXT NOT NULL CHECK (creator_kind IN ('human', 'agent', 'bridge')),
    assignee TEXT,
    claimed_by TEXT,
    claim_epoch INTEGER NOT NULL,
    lease_expires_at_ms INTEGER,
    expiries INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX tasks_created ON tasks (board_id, created_seq);
CREATE INDEX tasks_state ON tasks (board_id, state, created_seq);
CREATE INDEX tasks_lease ON tasks (lease_expires_at_ms) WHERE lease_expires_at_ms IS NOT NULL;
CREATE TABLE task_deps (
    task_id TEXT NOT NULL REFERENCES tasks(id),
    position INTEGER NOT NULL,
    depends_on TEXT NOT NULL REFERENCES tasks(id),
    PRIMARY KEY (task_id, position)
);
CREATE INDEX task_deps_depends_on ON task_deps (depends_on);
CREATE TABLE task_batches (
    board_id TEXT NOT NULL REFERENCES boards(id),
    creator TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    task_ids TEXT NOT NULL,
    PRIMARY KEY (board_id, creator, idempotency_key)
);
