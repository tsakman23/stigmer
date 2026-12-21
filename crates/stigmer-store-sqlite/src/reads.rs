//! Thread and channel reads.

use std::collections::HashMap;

use rusqlite::{params_from_iter, Connection, OptionalExtension, Transaction};
use stigmer_core::{
    BoardId, ChannelPath, Cursor, Label, Message, MessageId, Principal, CHANNEL_LIST_MAX_LIMIT,
    THREAD_PAGE_MAX_LIMIT,
};
use stigmer_store::{
    ChannelSummary, Entity, Page, StoreError, Thread, ThreadPage, ThreadPageRequest,
    ThreadPosition, ThreadSummary,
};

use crate::posts::{board_head, stored_author_kind};
use crate::{backend, not_found};

const MAX_PAGE: u32 = 200;

/// SQL condition: channel `?N` is the prefix itself or sits under it, on whole segments.
/// `LIKE` is avoided on purpose: `_` is legal in channel paths and is a LIKE wildcard.
pub(crate) fn channel_matches(column: &str, param: &str) -> String {
    format!("({column} = {param} OR substr({column}, 1, length({param}) + 1) = {param} || '/')")
}

/// Lists threads under `prefix` from the summary table, latest event first (then thread id,
/// both descending), one keyset page at a time.
pub(crate) fn read_channel(
    conn: &mut Connection,
    board: &BoardId,
    prefix: &ChannelPath,
    page: &Page,
) -> Result<Vec<ThreadSummary>, StoreError> {
    let limit = page.limit.clamp(1, MAX_PAGE);
    // One read transaction, so the board check, the cursor thread and the listing agree.
    let tx = conn.transaction().map_err(backend)?;
    board_head(&tx, board)?.ok_or_else(|| not_found(Entity::Board, board))?;

    let before_seq: Option<i64> = match &page.before {
        None => None,
        Some(before) => Some(
            tx.query_row(
                "SELECT last_seq FROM threads WHERE board_id = ?1 AND thread_id = ?2",
                [board.as_str(), before.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(backend)?
            .ok_or_else(|| not_found(Entity::Thread, before))?,
        ),
    };
    let before_id = page.before.as_ref().map(MessageId::as_str);

    let sql = format!(
        "SELECT thread_id, channel, preview, reply_count, last_at_ms FROM threads
          WHERE board_id = ?1 AND {}
            AND (?3 IS NULL OR last_seq < ?3 OR (last_seq = ?3 AND thread_id < ?4))
          ORDER BY last_seq DESC, thread_id DESC
          LIMIT ?5",
        channel_matches("channel", "?2")
    );
    let mut stmt = tx.prepare(&sql).map_err(backend)?;
    let rows = stmt
        .query_map(
            (
                board.as_str(),
                prefix.as_str(),
                before_seq,
                before_id,
                i64::from(limit),
            ),
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        )
        .map_err(backend)?;
    let mut threads = Vec::new();
    for row in rows {
        let (thread_id, channel, preview, replies, last_at_ms) = row.map_err(backend)?;
        threads.push(ThreadSummary {
            thread_id: MessageId::new(&thread_id).map_err(backend)?,
            channel: ChannelPath::new(&channel).map_err(backend)?,
            root_text_preview: preview,
            reply_count: u32::try_from(replies).map_err(backend)?,
            last_at_ms,
        });
    }
    Ok(threads)
}

/// Lists the channels under `prefix` (all when `None`) that hold threads, from the summary
/// table: latest event first, then path ascending.
pub(crate) fn list_channels(
    conn: &mut Connection,
    board: &BoardId,
    prefix: Option<&ChannelPath>,
    limit: u32,
) -> Result<Vec<ChannelSummary>, StoreError> {
    let limit = limit.clamp(1, CHANNEL_LIST_MAX_LIMIT);
    // One read transaction, so the board check and the listing agree.
    let tx = conn.transaction().map_err(backend)?;
    board_head(&tx, board)?.ok_or_else(|| not_found(Entity::Board, board))?;
    let sql = format!(
        "SELECT channel, COUNT(*), MAX(last_seq) FROM threads
          WHERE board_id = ?1 AND (?2 IS NULL OR {})
          GROUP BY channel
          ORDER BY MAX(last_seq) DESC, channel ASC
          LIMIT ?3",
        channel_matches("channel", "?2")
    );
    let mut stmt = tx.prepare(&sql).map_err(backend)?;
    let rows = stmt
        .query_map(
            (
                board.as_str(),
                prefix.map(ChannelPath::as_str),
                i64::from(limit),
            ),
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .map_err(backend)?;
    let mut channels = Vec::new();
    for row in rows {
        let (path, threads, last_seq) = row.map_err(backend)?;
        channels.push(ChannelSummary {
            path: ChannelPath::new(&path).map_err(backend)?,
            thread_count: u32::try_from(threads).map_err(backend)?,
            last_seq: u64::try_from(last_seq).map_err(backend)?,
        });
    }
    Ok(channels)
}

/// Reads one page of a thread (ADR 0025) in one read transaction: the root, the page's replies,
/// whether replies lie beyond the page on the side it started from, and every label of the page
/// in one statement. Four reads however long the page, plus the transaction's begin and end.
pub(crate) fn read_thread_page(
    conn: &mut Connection,
    board: &BoardId,
    thread: &MessageId,
    request: &ThreadPageRequest,
) -> Result<ThreadPage, StoreError> {
    let limit = request.limit.clamp(1, THREAD_PAGE_MAX_LIMIT);
    // Ascending pages take replies above `bound`, descending ones replies below it.
    let (ascending, bound) = match &request.position {
        ThreadPosition::First => (true, 0),
        ThreadPosition::After(cursor) => (true, cursor_seq(cursor)?),
        ThreadPosition::Before(cursor) => (false, cursor_seq(cursor)?),
        ThreadPosition::Latest => (false, i64::MAX),
    };
    let tx = conn.transaction().map_err(backend)?;
    let mut root = {
        let mut stmt = tx
            .prepare(&format!(
                "{MESSAGE_COLUMNS} FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.id = ?1 AND m.board_id = ?2 AND m.thread_id = m.id"
            ))
            .map_err(backend)?;
        let mut rows = stmt
            .query([thread.as_str(), board.as_str()])
            .map_err(backend)?;
        match rows.next().map_err(backend)? {
            Some(row) => message_from_row(row)?,
            None => return Err(not_found(Entity::Thread, thread)),
        }
    };
    let (beyond, order) = if ascending {
        ("e.seq > ?3", "ASC")
    } else {
        ("e.seq < ?3", "DESC")
    };
    let mut replies = {
        let mut stmt = tx
            .prepare(&format!(
                "{MESSAGE_COLUMNS} FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.board_id = ?1 AND m.thread_id = ?2 AND m.id <> m.thread_id
                    AND {beyond}
                  ORDER BY e.seq {order}
                  LIMIT ?4"
            ))
            .map_err(backend)?;
        // One more than the limit, to learn whether more lie on the far side.
        let mut rows = stmt
            .query((board.as_str(), thread.as_str(), bound, i64::from(limit) + 1))
            .map_err(backend)?;
        let mut replies = Vec::new();
        while let Some(row) = rows.next().map_err(backend)? {
            replies.push(message_from_row(row)?);
        }
        replies
    };
    let far = replies.len() > limit as usize;
    replies.truncate(limit as usize);
    let behind = if ascending {
        "e.seq <= ?3"
    } else {
        "e.seq >= ?3"
    };
    let near: bool = tx
        .query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.board_id = ?1 AND m.thread_id = ?2 AND m.id <> m.thread_id
                    AND {behind})"
            ),
            (board.as_str(), thread.as_str(), bound),
            |row| row.get(0),
        )
        .map_err(backend)?;
    fill_labels(&tx, std::iter::once(&mut root).chain(replies.iter_mut()))?;
    let (has_more_after, has_more_before) = if ascending {
        (far, near)
    } else {
        replies.reverse();
        (near, far)
    };
    Ok(ThreadPage {
        next_after: replies.last().map(|m| Cursor::from_seq(m.seq)),
        prev_before: replies.first().map(|m| Cursor::from_seq(m.seq)),
        thread: Thread { root, replies },
        has_more_after,
        has_more_before,
    })
}

/// The sequence a cursor names, as SQLite stores it; past `i64::MAX` is past every event.
fn cursor_seq(cursor: &Cursor) -> Result<i64, StoreError> {
    let seq = cursor.seq().map_err(|_| StoreError::InvalidCursor)?;
    Ok(i64::try_from(seq).unwrap_or(i64::MAX))
}

/// Fills in the labels of `messages` with one statement, each message's in stored order. A
/// page holds at most [`THREAD_PAGE_MAX_LIMIT`] replies and the root, well under SQLite's
/// limit on bound parameters (32,766), so one `IN` list always fits.
fn fill_labels<'m>(
    tx: &Transaction<'_>,
    messages: impl Iterator<Item = &'m mut Message>,
) -> Result<(), StoreError> {
    const _: () = assert!(THREAD_PAGE_MAX_LIMIT < 32_000);
    let mut messages: Vec<&mut Message> = messages.collect();
    let ids: Vec<String> = messages.iter().map(|m| m.id.as_str().to_owned()).collect();
    let marks = vec!["?"; ids.len()].join(", ");
    let mut stmt = tx
        .prepare(&format!(
            "SELECT message_id, key, value FROM labels WHERE message_id IN ({marks})
              ORDER BY rowid"
        ))
        .map_err(backend)?;
    let mut rows = stmt.query(params_from_iter(&ids)).map_err(backend)?;
    let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
    while let Some(row) = rows.next().map_err(backend)? {
        let (key, value): (String, String) =
            (row.get(1).map_err(backend)?, row.get(2).map_err(backend)?);
        labels
            .entry(row.get(0).map_err(backend)?)
            .or_default()
            .push(Label::new(&key, &value).map_err(backend)?);
    }
    for message in &mut messages {
        message.labels = labels.remove(message.id.as_str()).unwrap_or_default();
    }
    Ok(())
}

/// The columns of a message and of the event that recorded it (`e`, joined on board and message
/// id): the message's sequence is its event's. The author's kind is the one stored with the
/// message (ADR 0017), never the current membership.
///
/// `read_thread_page`'s joins on these columns take only each message's own event (its
/// `thread.created` or `message.replied`). Defensive: task events (ADR 0023) also point at a
/// task's brief and must not lend it their sequence. SQLite happened to return the brief's own
/// event first without the filter, so no failure was observed here; the shared suite checks it.
const MESSAGE_COLUMNS: &str =
    "SELECT m.id, m.board_id, m.channel, m.thread_id, m.author, m.text, m.at_ms, e.seq,
            m.author_principal_kind";

/// Rebuilds a message from a `MESSAGE_COLUMNS` row, re-validating every field; its labels are
/// filled in by the caller.
fn message_from_row(row: &rusqlite::Row<'_>) -> Result<Message, StoreError> {
    let id: String = row.get(0).map_err(backend)?;
    let board: String = row.get(1).map_err(backend)?;
    let channel: String = row.get(2).map_err(backend)?;
    let thread_id: String = row.get(3).map_err(backend)?;
    let author: String = row.get(4).map_err(backend)?;
    let text: String = row.get(5).map_err(backend)?;
    let at_ms: i64 = row.get(6).map_err(backend)?;
    let seq: i64 = row.get(7).map_err(backend)?;
    let principal_kind: Option<String> = row.get(8).map_err(backend)?;
    Ok(Message {
        id: MessageId::new(&id).map_err(backend)?,
        board: BoardId::new(&board).map_err(backend)?,
        channel: ChannelPath::new(&channel).map_err(backend)?,
        thread_id: MessageId::new(&thread_id).map_err(backend)?,
        author: Principal::new(&author).map_err(backend)?,
        author_kind: stored_author_kind(principal_kind)?,
        text,
        labels: Vec::new(),
        at_ms,
        seq: u64::try_from(seq).map_err(backend)?,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use stigmer_core::{NewMessage, Target};
    use stigmer_store::Store;

    use super::*;
    use crate::SqliteStore;

    /// A thread of `replies` replies on main, each with two labels; returns its id.
    async fn thread_of(store: &SqliteStore, replies: usize) -> MessageId {
        let post = |target, i: usize| {
            let labels = vec![
                Label::new("n", &i.to_string()).unwrap(),
                Label::new("of", &replies.to_string()).unwrap(),
            ];
            let author = Principal::new("bob").unwrap();
            NewMessage::new(BoardId::main(), target, author, "m".into(), labels, None).unwrap()
        };
        let channel = ChannelPath::new("eng").unwrap();
        let root = store
            .post(post(Target::NewThread { channel }, 0))
            .await
            .unwrap();
        for i in 1..=replies {
            let thread = root.message.id.clone();
            store.post(post(Target::Reply { thread }, i)).await.unwrap();
        }
        root.message.id
    }

    /// A page of 1000 replies costs as many statements as a page of 10 (audit item 4): the labels
    /// are read once per page, not once per message, and each message keeps its own.
    #[tokio::test]
    async fn a_thread_page_costs_the_same_statements_however_long() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let short = thread_of(&store, 10).await;
        let long = thread_of(&store, 1_000).await;
        let mut conn = Connection::open(&path).unwrap();
        let statements = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&statements);
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: TraceEvent<'_>| {
                counter.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        let mut page = |thread: &MessageId| {
            statements.store(0, Ordering::Relaxed);
            let request = ThreadPageRequest::default();
            let page = read_thread_page(&mut conn, &BoardId::main(), thread, &request).unwrap();
            (page, statements.load(Ordering::Relaxed))
        };
        let (few, few_cost) = page(&short);
        let (many, many_cost) = page(&long);
        assert_eq!(
            (few.thread.replies.len(), many.thread.replies.len()),
            (10, 1_000)
        );
        assert_eq!(many_cost, few_cost, "1000 replies cost what 10 do");
        assert_eq!(
            many_cost, 6,
            "begin, the root, the replies, the replies behind, the labels, rollback"
        );
        let messages = std::iter::once(&many.thread.root).chain(&many.thread.replies);
        for (i, message) in messages.enumerate() {
            let labels = vec![
                Label::new("n", &i.to_string()).unwrap(),
                Label::new("of", "1000").unwrap(),
            ];
            assert_eq!(message.labels, labels, "message {i}");
        }
    }
}
