//! Appending one event to a board's hash chain inside a write transaction.

use stigmer_core::{
    event_hash, BoardId, ChannelPath, Cursor, Event, EventKind, HashInput, MessageId, Principal,
};
use stigmer_store::StoreError;
use tokio_postgres::Transaction;

use crate::error::{backend, db};
use crate::hash;

/// The board head as a write transaction moves it.
pub(crate) struct Head {
    pub(crate) seq: u64,
    pub(crate) hash: String,
}

/// An event to append: everything but its place in the chain.
pub(crate) struct NewEvent<'a> {
    pub(crate) kind: EventKind,
    pub(crate) actor: &'a Principal,
    pub(crate) message_id: &'a MessageId,
    pub(crate) thread_id: &'a MessageId,
    pub(crate) channel: &'a ChannelPath,
    pub(crate) at_ms: i64,
}

/// Appends `new` to `board`'s chain after `head` inside `tx`, and moves the board head (the
/// row and `head`) to it. The caller holds the board's row lock and has checked the board is
/// writable.
pub(crate) async fn append_event(
    tx: &Transaction<'_>,
    board: &BoardId,
    head: &mut Head,
    new: &NewEvent<'_>,
) -> Result<Event, StoreError> {
    let seq = head
        .seq
        .checked_add(1)
        .ok_or_else(|| StoreError::Backend("event sequence overflow".into()))?;
    let hash = event_hash(&HashInput {
        prev: &head.hash,
        seq,
        kind: new.kind,
        actor: new.actor,
        message_id: new.message_id,
        thread_id: new.thread_id,
        channel: new.channel,
        at_ms: new.at_ms,
    });
    let hash_bytes = hash::to_bytes(&hash)?;
    let seq_sql = i64::try_from(seq).map_err(backend)?;
    tx.execute(
        "INSERT INTO events (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &board.as_str(),
            &seq_sql,
            &new.kind.as_str(),
            &new.actor.as_str(),
            &new.message_id.as_str(),
            &new.thread_id.as_str(),
            &new.channel.as_str(),
            &new.at_ms,
            &hash_bytes,
        ],
    )
    .await
    .map_err(db)?;
    tx.execute(
        "UPDATE boards SET head_seq = $1, head_hash = $2 WHERE id = $3",
        &[&seq_sql, &hash_bytes, &board.as_str()],
    )
    .await
    .map_err(db)?;
    head.seq = seq;
    head.hash.clone_from(&hash);
    Ok(Event {
        seq,
        cursor: Cursor::from_seq(seq),
        kind: new.kind,
        actor: new.actor.clone(),
        message_id: new.message_id.clone(),
        thread_id: new.thread_id.clone(),
        channel: new.channel.clone(),
        at_ms: new.at_ms,
        hash,
    })
}
