CREATE TABLE tasks (
    id text COLLATE "C" PRIMARY KEY REFERENCES messages(id),
    board_id text COLLATE "C" NOT NULL REFERENCES boards(id),
    channel text COLLATE "C" NOT NULL,
    created_seq bigint NOT NULL,
    state text COLLATE "C" NOT NULL
        CHECK (state IN ('waiting', 'ready', 'claimed', 'blocked', 'done', 'failed', 'cancelled')),
    block_reason text COLLATE "C" CHECK (block_reason IN
        ('needs_input', 'awaiting_approval', 'expired_too_often', 'dependency_failed')),
    creator text COLLATE "C" NOT NULL,
    creator_kind text COLLATE "C" NOT NULL CHECK (creator_kind IN ('human', 'agent', 'bridge')),
    assignee text COLLATE "C",
    claimed_by text COLLATE "C",
    claim_epoch bigint NOT NULL,
    lease_expires_at_ms bigint,
    expiries bigint NOT NULL,
    revision bigint NOT NULL,
    created_at_ms bigint NOT NULL,
    updated_at_ms bigint NOT NULL
);
CREATE UNIQUE INDEX tasks_created ON tasks (board_id, created_seq);
CREATE INDEX tasks_state ON tasks (board_id, state, created_seq);
CREATE INDEX tasks_lease ON tasks (lease_expires_at_ms) WHERE lease_expires_at_ms IS NOT NULL;
CREATE TABLE task_deps (
    task_id text COLLATE "C" NOT NULL REFERENCES tasks(id),
    position integer NOT NULL,
    depends_on text COLLATE "C" NOT NULL REFERENCES tasks(id),
    PRIMARY KEY (task_id, position)
);
CREATE INDEX task_deps_depends_on ON task_deps (depends_on);
CREATE TABLE task_batches (
    board_id text COLLATE "C" NOT NULL REFERENCES boards(id),
    creator text COLLATE "C" NOT NULL,
    idempotency_key text COLLATE "C" NOT NULL,
    fingerprint text COLLATE "C" NOT NULL,
    task_ids text COLLATE "C" NOT NULL,
    PRIMARY KEY (board_id, creator, idempotency_key)
);
