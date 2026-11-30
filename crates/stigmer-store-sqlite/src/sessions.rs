//! Browser sessions. Only secret hashes are stored, never secrets.
//!
//! Each write runs in an immediate transaction on the one shared connection, so a check and the
//! change it guards (a credential's existence and the insert, a live session and its revocation)
//! cannot interleave with another writer.

use rusqlite::{Connection, OptionalExtension, Row};
use stigmer_core::{SessionId, TokenId};
use stigmer_store::{Entity, SecurityEvent, Session, StoreError};

use crate::credentials::{log_in_tx, to_hash};
use crate::members::immediate;
use crate::{backend, not_found};

const SESSION_COLUMNS: &str = "SELECT id, secret_hash, credential_id, created_at_ms,
    expires_at_ms, last_seen_ms, revoked_at_ms FROM sessions";

/// Stores a session of an existing credential and writes its audit row.
pub(crate) fn create(
    conn: &mut Connection,
    session: &Session,
    audit: &SecurityEvent,
) -> Result<(), StoreError> {
    debug_assert_eq!(
        session.created_at_ms, audit.at_ms,
        "a session is created at its audit instant"
    );
    let tx = immediate(conn)?;
    let credential: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM credentials WHERE id = ?1",
            [session.credential_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(backend)?;
    if credential.is_none() {
        return Err(not_found(Entity::Credential, &session.credential_id));
    }
    tx.execute(
        "INSERT INTO sessions
             (id, secret_hash, credential_id, created_at_ms, expires_at_ms, last_seen_ms,
              revoked_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        (
            session.id.as_str(),
            &session.secret_hash[..],
            session.credential_id.as_str(),
            session.created_at_ms,
            session.expires_at_ms,
            session.last_seen_ms,
            session.revoked_at_ms,
        ),
    )
    .map_err(backend)?;
    log_in_tx(&tx, audit)?;
    tx.commit().map_err(backend)
}

/// The session `id`, or `None`.
pub(crate) fn find(conn: &Connection, id: &SessionId) -> Result<Option<Session>, StoreError> {
    let mut stmt = conn
        .prepare(&format!("{SESSION_COLUMNS} WHERE id = ?1"))
        .map_err(backend)?;
    let mut rows = stmt.query([id.as_str()]).map_err(backend)?;
    rows.next()
        .map_err(backend)?
        .map(session_from_row)
        .transpose()
}

/// Moves a session's last use forward to `now_ms`, never back. An unknown id changes nothing.
pub(crate) fn touch(conn: &Connection, id: &SessionId, now_ms: i64) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE sessions SET last_seen_ms = ?2 WHERE id = ?1 AND last_seen_ms < ?2",
        (id.as_str(), now_ms),
    )
    .map_err(backend)?;
    Ok(())
}

/// Revokes a live session at `audit.at_ms` and writes its audit row. True when this call revoked
/// it; a revoked or unknown session is `false` and gets no row.
pub(crate) fn revoke(
    conn: &mut Connection,
    id: &SessionId,
    audit: &SecurityEvent,
) -> Result<bool, StoreError> {
    let tx = immediate(conn)?;
    let changed = tx
        .execute(
            "UPDATE sessions SET revoked_at_ms = ?2 WHERE id = ?1 AND revoked_at_ms IS NULL",
            (id.as_str(), audit.at_ms),
        )
        .map_err(backend)?;
    if changed == 0 {
        return Ok(false);
    }
    log_in_tx(&tx, audit)?;
    tx.commit().map_err(backend)?;
    Ok(true)
}

/// Deletes the sessions that expired, or were revoked, before `before_ms`.
pub(crate) fn delete_expired(conn: &Connection, before_ms: i64) -> Result<u64, StoreError> {
    let deleted = conn
        .execute(
            "DELETE FROM sessions WHERE expires_at_ms < ?1 OR revoked_at_ms < ?1",
            [before_ms],
        )
        .map_err(backend)?;
    u64::try_from(deleted).map_err(backend)
}

/// Rebuilds a session from a `SESSION_COLUMNS` row, re-validating what was stored.
fn session_from_row(row: &Row<'_>) -> Result<Session, StoreError> {
    let id: String = row.get(0).map_err(backend)?;
    let credential: String = row.get(2).map_err(backend)?;
    Ok(Session {
        id: SessionId::new(&id).map_err(backend)?,
        secret_hash: to_hash(row.get(1).map_err(backend)?)?,
        credential_id: TokenId::new(&credential).map_err(backend)?,
        created_at_ms: row.get(3).map_err(backend)?,
        expires_at_ms: row.get(4).map_err(backend)?,
        last_seen_ms: row.get(5).map_err(backend)?,
        revoked_at_ms: row.get(6).map_err(backend)?,
    })
}
