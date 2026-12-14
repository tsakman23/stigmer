//! The append path: posting messages and checking the board's hash chain.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use stigmer_core::{
    event_hash, BoardId, ChannelPath, Cursor, Event, EventKind, HashInput, Label, Message,
    MessageId, NewMessage, Principal, PrincipalKind, Target, GENESIS_HASH,
};
use stigmer_store::{ChainReport, ConflictKind, Entity, Posted, StoreError};

use crate::boards::writable_head;
use crate::members;
use crate::threads::{insert_thread, record_reply};
use crate::{backend, not_found};

/// `messages.author_kind` of a post whose author is not a member of the board: a self-declared
/// local name, as every M0 post was (docs/design.md section 12, call 8; ADR 0007).
pub(crate) const LOCAL_AUTHOR_KIND: &str = "local";

/// `messages.author_kind` of a post whose author is a member of the board: posted with that
/// member's credential, or adopted from a local author (see ADR 0007).
pub(crate) const PRINCIPAL_AUTHOR_KIND: &str = "principal";

/// How a new post's author is stored: the two author columns of its `messages` row.
struct AuthorStorage {
    /// `messages.author_kind`: `principal` when the author is a member of the board, else
    /// `local` (ADR 0007).
    marker: &'static str,
    /// `messages.author_principal_kind`: the member's kind (ADR 0017), `None` for a non-member.
    principal_kind: Option<PrincipalKind>,
}

/// How a new post by `author` on `board` is stored, from the author's membership of the board.
fn author_storage(
    tx: &Connection,
    board: &BoardId,
    author: &Principal,
) -> Result<AuthorStorage, StoreError> {
    let kind: Option<String> = tx
        .query_row(
            "SELECT kind FROM principals WHERE board_id = ?1 AND name = ?2",
            (board.as_str(), author.as_str()),
            |row| row.get(0),
        )
        .optional()
        .map_err(backend)?;
    Ok(match kind {
        Some(raw) => AuthorStorage {
            marker: PRINCIPAL_AUTHOR_KIND,
            principal_kind: Some(members::parse_kind(&raw)?),
        },
        None => AuthorStorage {
            marker: LOCAL_AUTHOR_KIND,
            principal_kind: None,
        },
    })
}

/// The stored `messages.author_principal_kind`, re-validated.
pub(crate) fn stored_author_kind(raw: Option<String>) -> Result<Option<PrincipalKind>, StoreError> {
    raw.as_deref().map(members::parse_kind).transpose()
}

/// Stores `msg` and appends its event in one `BEGIN IMMEDIATE` transaction.
///
/// When `msg.idempotency_key` matches an earlier post by the same author on the same board, that
/// post is returned with `replayed: true` and nothing is written. The lookup runs in the same
/// write transaction as the insert, so two racing retries cannot both insert.
pub(crate) fn post(conn: &mut Connection, msg: NewMessage) -> Result<Posted, StoreError> {
    let id = MessageId::generate().map_err(backend)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;

    // First, so an archived board refuses even a retry and no sequence number is read.
    let (seq, hash) = writable_head(&tx, &msg.board)?;

    if let Some(key) = &msg.idempotency_key {
        if let Some(original) = find_keyed(&tx, &msg.board, &msg.author, key)? {
            return replay(&tx, original, &msg);
        }
    }
    let mut head = Head { seq, hash };
    let posted = append_message(&tx, &mut head, id, msg, stigmer_core::now_ms())?;
    tx.commit().map_err(backend)?;
    Ok(posted)
}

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
/// row and `head`) to it. The caller holds the write lock and has checked the board is writable.
pub(crate) fn append_event(
    tx: &Connection,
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
    let seq_sql = i64::try_from(seq).map_err(backend)?;
    tx.execute(
        "INSERT INTO events (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        (
            board.as_str(),
            seq_sql,
            new.kind.as_str(),
            new.actor.as_str(),
            new.message_id.as_str(),
            new.thread_id.as_str(),
            new.channel.as_str(),
            new.at_ms,
            &hash,
        ),
    )
    .map_err(backend)?;
    tx.execute(
        "UPDATE boards SET head_seq = ?1, head_hash = ?2 WHERE id = ?3",
        (seq_sql, &hash, board.as_str()),
    )
    .map_err(backend)?;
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

/// Stores `msg` as message `id` at `at_ms` inside `tx`, appends its `thread.created` or
/// `message.replied` event and keeps the thread summary in step. No idempotency check.
pub(crate) fn append_message(
    tx: &Connection,
    head: &mut Head,
    id: MessageId,
    msg: NewMessage,
    at_ms: i64,
) -> Result<Posted, StoreError> {
    let (kind, channel, thread_id) = match msg.target {
        Target::NewThread { channel } => (EventKind::ThreadCreated, channel, id.clone()),
        Target::Reply { thread } => {
            let channel = thread_root_channel(tx, &msg.board, &thread)?
                .ok_or_else(|| not_found(Entity::Thread, &thread))?;
            (EventKind::MessageReplied, channel, thread)
        }
    };
    let storage = author_storage(tx, &msg.board, &msg.author)?;

    tx.execute(
        "INSERT INTO messages
             (id, board_id, channel, thread_id, author, author_kind, author_principal_kind, text,
              at_ms, idempotency_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        (
            id.as_str(),
            msg.board.as_str(),
            channel.as_str(),
            thread_id.as_str(),
            msg.author.as_str(),
            storage.marker,
            storage.principal_kind.map(PrincipalKind::as_str),
            &msg.text,
            at_ms,
            &msg.idempotency_key,
        ),
    )
    .map_err(backend)?;
    for label in &msg.labels {
        tx.execute(
            "INSERT INTO labels (message_id, key, value) VALUES (?1, ?2, ?3)",
            (id.as_str(), &label.key, &label.value),
        )
        .map_err(backend)?;
    }
    let event = append_event(
        tx,
        &msg.board,
        head,
        &NewEvent {
            kind,
            actor: &msg.author,
            message_id: &id,
            thread_id: &thread_id,
            channel: &channel,
            at_ms,
        },
    )?;
    let seq_sql = i64::try_from(event.seq).map_err(backend)?;
    match kind {
        EventKind::ThreadCreated => insert_thread(
            tx, &msg.board, &thread_id, &channel, &msg.text, seq_sql, at_ms,
        )?,
        _ => record_reply(tx, &msg.board, &thread_id, seq_sql, at_ms)?,
    }
    let message = Message {
        id,
        board: msg.board,
        channel,
        thread_id,
        author: msg.author,
        author_kind: storage.principal_kind,
        text: msg.text,
        labels: msg.labels,
        at_ms,
        seq: event.seq,
    };
    Ok(Posted {
        message,
        event,
        replayed: false,
    })
}

/// The message `author` already posted on `board` under `key`, if any, with the sequence of the
/// event that recorded it.
///
/// The join to `events` relies on every message having exactly one event (its `thread.created`
/// or `message.replied` event); the `events_message` index on `(board_id, message_id)` is not
/// unique, so nothing in the schema enforces that. A future event kind that points at an
/// existing message must revisit this join: `query_row` would silently take the first matching row.
fn find_keyed(
    tx: &Transaction<'_>,
    board: &BoardId,
    author: &Principal,
    key: &str,
) -> Result<Option<Message>, StoreError> {
    let row: Option<(String, String, String, i64, i64, Option<String>)> = tx
        .query_row(
            "SELECT m.id, m.channel, m.thread_id, m.at_ms, e.seq, m.author_principal_kind
               FROM messages m
               JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                             AND e.kind IN ('thread.created', 'message.replied')
             WHERE m.board_id = ?1 AND m.author = ?2 AND m.idempotency_key = ?3",
            (board.as_str(), author.as_str(), key),
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(backend)?;
    let Some((id, channel, thread_id, at_ms, seq, principal_kind)) = row else {
        return Ok(None);
    };
    let text: String = tx
        .query_row("SELECT text FROM messages WHERE id = ?1", [&id], |row| {
            row.get(0)
        })
        .map_err(backend)?;
    let mut stmt = tx
        .prepare("SELECT key, value FROM labels WHERE message_id = ?1 ORDER BY rowid")
        .map_err(backend)?;
    let labels = stmt
        .query_map([&id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(backend)?
        .map(|pair| {
            let (k, v) = pair.map_err(backend)?;
            Label::new(&k, &v).map_err(backend)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(Message {
        id: MessageId::new(&id).map_err(backend)?,
        board: board.clone(),
        channel: ChannelPath::new(&channel).map_err(backend)?,
        thread_id: MessageId::new(&thread_id).map_err(backend)?,
        author: author.clone(),
        author_kind: stored_author_kind(principal_kind)?,
        text,
        labels,
        at_ms,
        seq: u64::try_from(seq).map_err(backend)?,
    }))
}

/// Answers a retry: returns the stored post if `request` asks for the same thing, else a conflict.
fn replay(
    tx: &Transaction<'_>,
    original: Message,
    request: &NewMessage,
) -> Result<Posted, StoreError> {
    let same_target = match &request.target {
        Target::NewThread { channel } => {
            original.thread_id == original.id && original.channel == *channel
        }
        Target::Reply { thread } => {
            original.thread_id == *thread && original.thread_id != original.id
        }
    };
    if !same_target || original.text != request.text || original.labels != request.labels {
        return Err(StoreError::Conflict(ConflictKind::IdempotencyKeyReused));
    }
    let mut stmt = tx
        .prepare(
            "SELECT seq, kind, actor, message_id, thread_id, channel, at_ms, hash
             FROM events WHERE board_id = ?1 AND message_id = ?2
               AND kind IN ('thread.created', 'message.replied')",
        )
        .map_err(backend)?;
    let mut rows = stmt
        .query((original.board.as_str(), original.id.as_str()))
        .map_err(backend)?;
    let event = match rows.next().map_err(backend)? {
        Some(row) => event_from_row(row)?,
        None => None,
    }
    .ok_or_else(|| StoreError::Backend(format!("message {} has no valid event", original.id)))?;
    Ok(Posted {
        message: original,
        event,
        replayed: true,
    })
}

/// Recomputes the board's chain from genesis, in seq order, and compares it with the board head.
pub(crate) fn verify_chain(
    conn: &mut Connection,
    board: &BoardId,
) -> Result<ChainReport, StoreError> {
    // One read transaction, so the head and the events come from the same snapshot.
    let tx = conn.transaction().map_err(backend)?;
    let (head_seq, head_hash) =
        board_head(&tx, board)?.ok_or_else(|| not_found(Entity::Board, board))?;

    let mut stmt = tx
        .prepare(
            "SELECT seq, kind, actor, message_id, thread_id, channel, at_ms, hash
             FROM events WHERE board_id = ?1 ORDER BY seq",
        )
        .map_err(backend)?;
    let mut rows = stmt.query([board.as_str()]).map_err(backend)?;

    let mut prev = GENESIS_HASH.to_owned();
    let mut last_seq = 0u64;
    while let Some(row) = rows.next().map_err(backend)? {
        let expected_seq = last_seq + 1;
        let report_bad = || ChainReport {
            valid: false,
            checked: expected_seq,
            first_bad_seq: Some(expected_seq),
        };
        let Some(event) = event_from_row(row)? else {
            return Ok(report_bad());
        };
        let recomputed = event_hash(&HashInput {
            prev: &prev,
            seq: event.seq,
            kind: event.kind,
            actor: &event.actor,
            message_id: &event.message_id,
            thread_id: &event.thread_id,
            channel: &event.channel,
            at_ms: event.at_ms,
        });
        if event.seq != expected_seq || event.hash != recomputed {
            return Ok(report_bad());
        }
        prev = recomputed;
        last_seq = event.seq;
    }

    let head_matches = head_seq == last_seq && head_hash == prev;
    Ok(ChainReport {
        valid: head_matches,
        checked: last_seq,
        // Events past the head, or a head past the last event: the first seq they disagree on.
        // When only the head hash is wrong every event checks out, so there is no bad seq.
        first_bad_seq: (head_seq != last_seq).then(|| head_seq.min(last_seq) + 1),
    })
}

/// Rebuilds an event from a stored row, re-validating every field.
/// Returns `None` when the row holds a value no valid event could have.
pub(crate) fn event_from_row(row: &rusqlite::Row<'_>) -> Result<Option<Event>, StoreError> {
    let seq: i64 = row.get(0).map_err(backend)?;
    let kind: String = row.get(1).map_err(backend)?;
    let actor: String = row.get(2).map_err(backend)?;
    let message_id: String = row.get(3).map_err(backend)?;
    let thread_id: String = row.get(4).map_err(backend)?;
    let channel: String = row.get(5).map_err(backend)?;
    let at_ms: i64 = row.get(6).map_err(backend)?;
    let hash: String = row.get(7).map_err(backend)?;

    let Ok(seq) = u64::try_from(seq) else {
        return Ok(None);
    };
    let (Some(kind), Ok(actor), Ok(message_id), Ok(thread_id), Ok(channel)) = (
        parse_event_kind(&kind),
        Principal::new(&actor),
        MessageId::new(&message_id),
        MessageId::new(&thread_id),
        ChannelPath::new(&channel),
    ) else {
        return Ok(None);
    };
    Ok(Some(Event {
        seq,
        cursor: Cursor::from_seq(seq),
        kind,
        actor,
        message_id,
        thread_id,
        channel,
        at_ms,
        hash,
    }))
}

fn parse_event_kind(raw: &str) -> Option<EventKind> {
    EventKind::from_name(raw)
}

/// The board's head `(seq, hash)`, or `None` if the board does not exist.
pub(crate) fn board_head(
    tx: &Transaction<'_>,
    board: &BoardId,
) -> Result<Option<(u64, String)>, StoreError> {
    let head: Option<(i64, String)> = tx
        .query_row(
            "SELECT head_seq, head_hash FROM boards WHERE id = ?1",
            [board.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(backend)?;
    head.map(|(seq, hash)| Ok((u64::try_from(seq).map_err(backend)?, hash)))
        .transpose()
}

/// The channel of thread root `thread` on `board`, or `None` if `thread` is not a root there.
fn thread_root_channel(
    tx: &Connection,
    board: &BoardId,
    thread: &MessageId,
) -> Result<Option<ChannelPath>, StoreError> {
    let channel: Option<String> = tx
        .query_row(
            "SELECT channel FROM messages WHERE id = ?1 AND board_id = ?2 AND thread_id = id",
            [thread.as_str(), board.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(backend)?;
    channel
        .map(|raw| ChannelPath::new(&raw).map_err(backend))
        .transpose()
}
