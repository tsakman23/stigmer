//! Thread and channel reads, each in one read-only snapshot.

use std::collections::HashMap;

use deadpool_postgres::{Object, Pool, Transaction};
use stigmer_core::{
    BoardId, ChannelPath, Cursor, Label, Message, MessageId, Principal, CHANNEL_LIST_MAX_LIMIT,
    THREAD_PAGE_MAX_LIMIT,
};
use stigmer_store::{
    ChannelSummary, Entity, Page, StoreError, Thread, ThreadPage, ThreadPageRequest,
    ThreadPosition, ThreadSummary,
};
use tokio_postgres::{IsolationLevel, Row};

use crate::error::{backend, db, not_found};
use crate::pool;
use crate::posts::stored_author_kind;
use crate::task_rows::counted;

const MAX_PAGE: u32 = 200;

/// SQL condition: channel `$N` is the prefix itself or sits under it, on whole segments.
/// `LIKE` is avoided on purpose: `_` is legal in channel paths and is a LIKE wildcard.
pub(crate) fn channel_matches(column: &str, param: &str) -> String {
    format!("({column} = {param} OR starts_with({column}, {param} || '/'))")
}

/// A read-only transaction that sees one snapshot for all its statements.
pub(crate) async fn snapshot(client: &mut Object) -> Result<Transaction<'_>, StoreError> {
    client
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .await
        .map_err(db)
}

/// `NotFound` with `Entity::Board` unless board `board` exists.
pub(crate) async fn require_board(
    tx: &tokio_postgres::Transaction<'_>,
    board: &BoardId,
) -> Result<(), StoreError> {
    tx.query_opt("SELECT 1 FROM boards WHERE id = $1", &[&board.as_str()])
        .await
        .map_err(db)?
        .map(drop)
        .ok_or_else(|| not_found(Entity::Board, board))
}

/// Lists threads under `prefix` from the summary table, latest event first (then thread id,
/// both descending), one keyset page at a time.
pub(crate) async fn read_channel(
    pool: &Pool,
    board: &BoardId,
    prefix: &ChannelPath,
    page: &Page,
) -> Result<Vec<ThreadSummary>, StoreError> {
    let limit = i64::from(page.limit.clamp(1, MAX_PAGE));
    let mut client = pool::client(pool).await?;
    // One snapshot, so the board check, the cursor thread and the listing agree.
    let tx = snapshot(&mut client).await?;
    require_board(&tx, board).await?;

    let before_seq: Option<i64> = match &page.before {
        None => None,
        Some(before) => Some(
            tx.query_opt(
                "SELECT last_seq FROM threads WHERE board_id = $1 AND thread_id = $2",
                &[&board.as_str(), &before.as_str()],
            )
            .await
            .map_err(db)?
            .ok_or_else(|| not_found(Entity::Thread, before))?
            .try_get(0)
            .map_err(db)?,
        ),
    };
    let before_id = page.before.as_ref().map(MessageId::as_str);

    let sql = format!(
        "SELECT thread_id, channel, preview, reply_count, last_at_ms FROM threads
          WHERE board_id = $1 AND {}
            AND ($3::bigint IS NULL OR last_seq < $3 OR (last_seq = $3 AND thread_id < $4))
          ORDER BY last_seq DESC, thread_id DESC
          LIMIT $5",
        channel_matches("channel", "$2")
    );
    let rows = tx
        .query(
            &sql,
            &[
                &board.as_str(),
                &prefix.as_str(),
                &before_seq,
                &before_id,
                &limit,
            ],
        )
        .await
        .map_err(db)?;
    let threads = rows.iter().map(summary_from_row).collect();
    tx.commit().await.map_err(db)?;
    threads
}

/// Lists the channels under `prefix` (all when `None`) that hold threads, from the summary
/// table: latest event first, then path ascending.
pub(crate) async fn list_channels(
    pool: &Pool,
    board: &BoardId,
    prefix: Option<&ChannelPath>,
    limit: u32,
) -> Result<Vec<ChannelSummary>, StoreError> {
    let limit = i64::from(limit.clamp(1, CHANNEL_LIST_MAX_LIMIT));
    let mut client = pool::client(pool).await?;
    // One snapshot, so the board check and the listing agree.
    let tx = snapshot(&mut client).await?;
    require_board(&tx, board).await?;
    let sql = format!(
        "SELECT channel, COUNT(*), MAX(last_seq) FROM threads
          WHERE board_id = $1 AND ($2::text IS NULL OR {})
          GROUP BY channel
          ORDER BY MAX(last_seq) DESC, channel ASC
          LIMIT $3",
        channel_matches("channel", "$2")
    );
    let rows = tx
        .query(
            &sql,
            &[&board.as_str(), &prefix.map(ChannelPath::as_str), &limit],
        )
        .await
        .map_err(db)?;
    let channels = rows.iter().map(channel_from_row).collect();
    tx.commit().await.map_err(db)?;
    channels
}

fn channel_from_row(row: &Row) -> Result<ChannelSummary, StoreError> {
    let path: &str = row.try_get(0).map_err(db)?;
    let threads: i64 = row.try_get(1).map_err(db)?;
    let last_seq: i64 = row.try_get(2).map_err(db)?;
    Ok(ChannelSummary {
        path: ChannelPath::new(path).map_err(backend)?,
        thread_count: u32::try_from(threads).map_err(backend)?,
        last_seq: u64::try_from(last_seq).map_err(backend)?,
    })
}

fn summary_from_row(row: &Row) -> Result<ThreadSummary, StoreError> {
    let thread_id: &str = row.try_get(0).map_err(db)?;
    let channel: &str = row.try_get(1).map_err(db)?;
    let replies: i64 = row.try_get(3).map_err(db)?;
    Ok(ThreadSummary {
        thread_id: MessageId::new(thread_id).map_err(backend)?,
        channel: ChannelPath::new(channel).map_err(backend)?,
        root_text_preview: row.try_get(2).map_err(db)?,
        reply_count: u32::try_from(replies).map_err(backend)?,
        last_at_ms: row.try_get(4).map_err(db)?,
    })
}

/// The columns of a message and of the event that recorded it (`e`, joined on board and message
/// id): the message's sequence is its event's. The author's kind is the one stored with the
/// message (ADR 0017), never the current membership.
///
/// `read_thread_page`'s joins on these columns take only each message's own event (its
/// `thread.created` or `message.replied`): task events (ADR 0023) also point at a task's brief,
/// and without the filter the root read (`query_opt`) would fail on a second matching row.
const MESSAGE_COLUMNS: &str =
    "SELECT m.id, m.board_id, m.channel, m.thread_id, m.author, m.text, m.at_ms, e.seq,
            m.author_principal_kind";

/// Reads one page of a thread (ADR 0025) in one short snapshot: the root, the page's replies,
/// whether replies lie beyond the page on the side it started from, and every label of the page
/// in one statement. Four reads, in one snapshot, however long the page; anything but a thread root on `board` (an
/// unknown id, a reply, an unknown board) is `NotFound` with `Entity::Thread`.
pub(crate) async fn read_thread_page(
    pool: &Pool,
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
    let mut client = pool::client(pool).await?;
    let tx = snapshot(&mut client).await?;
    counted();
    let root = tx
        .query_opt(
            &format!(
                "{MESSAGE_COLUMNS} FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.id = $1 AND m.board_id = $2 AND m.thread_id = m.id"
            ),
            &[&thread.as_str(), &board.as_str()],
        )
        .await
        .map_err(db)?
        .ok_or_else(|| not_found(Entity::Thread, thread))?;
    let mut root = message_from_row(&root)?;
    let (beyond, order, behind) = if ascending {
        ("e.seq > $3", "ASC", "e.seq <= $3")
    } else {
        ("e.seq < $3", "DESC", "e.seq >= $3")
    };
    // One more than the limit, to learn whether more lie on the far side.
    counted();
    let rows = tx
        .query(
            &format!(
                "{MESSAGE_COLUMNS} FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.board_id = $1 AND m.thread_id = $2 AND m.id <> m.thread_id
                    AND {beyond}
                  ORDER BY e.seq {order}
                  LIMIT $4"
            ),
            &[
                &board.as_str(),
                &thread.as_str(),
                &bound,
                &(i64::from(limit) + 1),
            ],
        )
        .await
        .map_err(db)?;
    let mut replies = rows
        .iter()
        .map(message_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    let far = replies.len() > limit as usize;
    replies.truncate(limit as usize);
    counted();
    let near: bool = tx
        .query_one(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM messages m
                   JOIN events e ON e.board_id = m.board_id AND e.message_id = m.id
                                 AND e.kind IN ('thread.created', 'message.replied')
                  WHERE m.board_id = $1 AND m.thread_id = $2 AND m.id <> m.thread_id
                    AND {behind})"
            ),
            &[&board.as_str(), &thread.as_str(), &bound],
        )
        .await
        .map_err(db)?
        .try_get(0)
        .map_err(db)?;
    fill_labels(&tx, std::iter::once(&mut root).chain(replies.iter_mut())).await?;
    tx.commit().await.map_err(db)?;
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

/// The sequence a cursor names, as Postgres stores it; past `i64::MAX` is past every event.
fn cursor_seq(cursor: &Cursor) -> Result<i64, StoreError> {
    let seq = cursor.seq().map_err(|_| StoreError::InvalidCursor)?;
    Ok(i64::try_from(seq).unwrap_or(i64::MAX))
}

/// Fills in the labels of `messages` with one statement, each message's in stored order.
async fn fill_labels<'m>(
    tx: &tokio_postgres::Transaction<'_>,
    messages: impl Iterator<Item = &'m mut Message>,
) -> Result<(), StoreError> {
    let mut messages: Vec<&mut Message> = messages.collect();
    let ids: Vec<&str> = messages.iter().map(|m| m.id.as_str()).collect();
    counted();
    let rows = tx
        .query(
            "SELECT message_id, key, value FROM labels WHERE message_id = ANY($1)
              ORDER BY message_id, position",
            &[&ids],
        )
        .await
        .map_err(db)?;
    let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
    for row in &rows {
        let label = Label::new(row.try_get(1).map_err(db)?, row.try_get(2).map_err(db)?)
            .map_err(backend)?;
        labels
            .entry(row.try_get(0).map_err(db)?)
            .or_default()
            .push(label);
    }
    for message in &mut messages {
        message.labels = labels.remove(message.id.as_str()).unwrap_or_default();
    }
    Ok(())
}

/// Rebuilds a message from a `MESSAGE_COLUMNS` row, re-validating every field; its labels are
/// filled in by the caller.
fn message_from_row(row: &Row) -> Result<Message, StoreError> {
    let id: &str = row.try_get(0).map_err(db)?;
    let board: &str = row.try_get(1).map_err(db)?;
    let channel: &str = row.try_get(2).map_err(db)?;
    let thread_id: &str = row.try_get(3).map_err(db)?;
    let author: &str = row.try_get(4).map_err(db)?;
    let seq: i64 = row.try_get(7).map_err(db)?;
    let principal_kind: Option<&str> = row.try_get(8).map_err(db)?;
    Ok(Message {
        id: MessageId::new(id).map_err(backend)?,
        board: BoardId::new(board).map_err(backend)?,
        channel: ChannelPath::new(channel).map_err(backend)?,
        thread_id: MessageId::new(thread_id).map_err(backend)?,
        author: Principal::new(author).map_err(backend)?,
        author_kind: stored_author_kind(principal_kind)?,
        text: row.try_get(5).map_err(db)?,
        labels: Vec::new(),
        at_ms: row.try_get(6).map_err(db)?,
        seq: u64::try_from(seq).map_err(backend)?,
    })
}

#[cfg(test)]
mod tests {
    use stigmer_core::{NewMessage, Target};
    use stigmer_store::Store;

    use super::*;
    use crate::task_rows::take_reads;
    use crate::testing::{database_url, TestSchema};
    use crate::PgStore;

    /// A thread of `replies` replies on main, each with two labels; returns its id.
    async fn thread_of(store: &PgStore, replies: usize) -> MessageId {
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

    /// A page of 1000 replies costs as many reads as a page of 10 (audit item 4): the labels are
    /// read once per page, not once per message, and each message keeps its own.
    #[tokio::test]
    async fn a_thread_page_reads_its_labels_once() {
        const TEST: &str = "a_thread_page_reads_its_labels_once";
        let Some(url) = database_url(TEST).unwrap() else {
            return;
        };
        let schema = TestSchema::create(&url).await.unwrap();
        let store = PgStore::connect(schema.url(), schema.options())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let short = thread_of(&store, 10).await;
        let long = thread_of(&store, 1_000).await;
        let page = |thread: MessageId| {
            let store = &store;
            async move {
                take_reads();
                let request = ThreadPageRequest::default();
                let page = store
                    .read_thread_page(&BoardId::main(), &thread, request)
                    .await
                    .unwrap();
                (page, take_reads())
            }
        };
        let (few, few_reads) = page(short).await;
        let (many, many_reads) = page(long).await;
        assert_eq!(
            (few.thread.replies.len(), many.thread.replies.len()),
            (10, 1_000)
        );
        assert_eq!(many_reads, few_reads, "1000 replies cost what 10 do");
        assert_eq!(
            many_reads, 4,
            "the root, the replies, the replies behind, the labels"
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
