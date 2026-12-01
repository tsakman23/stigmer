CREATE TABLE sessions (
    id text COLLATE "C" PRIMARY KEY,
    secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32),
    credential_id text COLLATE "C" NOT NULL REFERENCES credentials(id),
    created_at_ms bigint NOT NULL,
    expires_at_ms bigint NOT NULL,
    last_seen_ms bigint NOT NULL,
    revoked_at_ms bigint
);
CREATE INDEX sessions_credential ON sessions (credential_id);
CREATE INDEX sessions_expires ON sessions (expires_at_ms);
