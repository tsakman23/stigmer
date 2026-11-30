CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    secret_hash BLOB NOT NULL CHECK (length(secret_hash) = 32),
    credential_id TEXT NOT NULL REFERENCES credentials(id),
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL,
    last_seen_ms INTEGER NOT NULL,
    revoked_at_ms INTEGER
);
CREATE INDEX sessions_credential ON sessions (credential_id);
CREATE INDEX sessions_expires ON sessions (expires_at_ms);
