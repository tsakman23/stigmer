//! Browser sessions. Only secret hashes are stored, as 32-byte `bytea` (the column checks the
//! length), never secrets.
//!
//! Every write touches one session row and no board row, so none takes the board lock. Starting
//! a session reads its credential with `FOR KEY SHARE` (what the foreign key takes anyway), so
//! it does not wait on a credential being touched or revoked. Revoking is one conditional
//! `UPDATE`: of two racing revocations the second waits on the row lock, then finds the session
//! revoked and changes nothing, so exactly one of them reports `true` and writes the row.

use deadpool_postgres::Pool;
use stigmer_core::{SessionId, TokenId};
use stigmer_store::{Entity, SecurityEvent, Session, StoreError};
use tokio_postgres::Row;

use crate::audit::log_in_tx;
use crate::error::{backend, db, not_found};
use crate::identity_credentials::to_hash;
use crate::pool;

const SESSION_COLUMNS: &str = "SELECT id, secret_hash, credential_id, created_at_ms,
    expires_at_ms, last_seen_ms, revoked_at_ms FROM sessions";

/// Stores a session of an existing credential and writes its audit row.
pub(crate) async fn create(
    pool: &Pool,
    session: &Session,
    audit: &SecurityEvent,
) -> Result<(), StoreError> {
    debug_assert_eq!(
        session.created_at_ms, audit.at_ms,
        "a session is created at its audit instant"
    );
    let mut client = pool::client(pool).await?;
    let tx = client.transaction().await.map_err(db)?;
    let credential = tx
        .query_opt(
            "SELECT 1 FROM credentials WHERE id = $1 FOR KEY SHARE",
            &[&session.credential_id.as_str()],
        )
        .await
        .map_err(db)?;
    if credential.is_none() {
        return Err(not_found(Entity::Credential, &session.credential_id));
    }
    tx.execute(
        "INSERT INTO sessions
             (id, secret_hash, credential_id, created_at_ms, expires_at_ms, last_seen_ms,
              revoked_at_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        &[
            &session.id.as_str(),
            &&session.secret_hash[..],
            &session.credential_id.as_str(),
            &session.created_at_ms,
            &session.expires_at_ms,
            &session.last_seen_ms,
            &session.revoked_at_ms,
        ],
    )
    .await
    .map_err(db)?;
    log_in_tx(&tx, audit).await?;
    tx.commit().await.map_err(db)
}

/// The session `id`, or `None`.
pub(crate) async fn find(pool: &Pool, id: &SessionId) -> Result<Option<Session>, StoreError> {
    let client = pool::client(pool).await?;
    let row = client
        .query_opt(&format!("{SESSION_COLUMNS} WHERE id = $1"), &[&id.as_str()])
        .await
        .map_err(db)?;
    row.as_ref().map(session_from_row).transpose()
}

/// Moves a session's last use forward to `now_ms`, never back. An unknown id changes nothing.
pub(crate) async fn touch(pool: &Pool, id: &SessionId, now_ms: i64) -> Result<(), StoreError> {
    let client = pool::client(pool).await?;
    client
        .execute(
            "UPDATE sessions SET last_seen_ms = $2 WHERE id = $1 AND last_seen_ms < $2",
            &[&id.as_str(), &now_ms],
        )
        .await
        .map_err(db)?;
    Ok(())
}

/// Revokes a live session at `audit.at_ms` and writes its audit row. True when this call revoked
/// it; a revoked or unknown session is `false` and gets no row.
pub(crate) async fn revoke(
    pool: &Pool,
    id: &SessionId,
    audit: &SecurityEvent,
) -> Result<bool, StoreError> {
    let mut client = pool::client(pool).await?;
    let tx = client.transaction().await.map_err(db)?;
    let changed = tx
        .execute(
            "UPDATE sessions SET revoked_at_ms = $2 WHERE id = $1 AND revoked_at_ms IS NULL",
            &[&id.as_str(), &audit.at_ms],
        )
        .await
        .map_err(db)?;
    if changed == 0 {
        tx.rollback().await.map_err(db)?;
        return Ok(false);
    }
    log_in_tx(&tx, audit).await?;
    tx.commit().await.map_err(db)?;
    Ok(true)
}

/// Deletes the sessions that expired, or were revoked, before `before_ms`.
pub(crate) async fn delete_expired(pool: &Pool, before_ms: i64) -> Result<u64, StoreError> {
    let client = pool::client(pool).await?;
    client
        .execute(
            "DELETE FROM sessions WHERE expires_at_ms < $1 OR revoked_at_ms < $1",
            &[&before_ms],
        )
        .await
        .map_err(db)
}

/// Rebuilds a session from a `SESSION_COLUMNS` row, re-validating what was stored.
fn session_from_row(row: &Row) -> Result<Session, StoreError> {
    let id: &str = row.try_get(0).map_err(db)?;
    let credential: &str = row.try_get(2).map_err(db)?;
    Ok(Session {
        id: SessionId::new(id).map_err(backend)?,
        secret_hash: to_hash(row.try_get(1).map_err(db)?)?,
        credential_id: TokenId::new(credential).map_err(backend)?,
        created_at_ms: row.try_get(3).map_err(db)?,
        expires_at_ms: row.try_get(4).map_err(db)?,
        last_seen_ms: row.try_get(5).map_err(db)?,
        revoked_at_ms: row.try_get(6).map_err(db)?,
    })
}
