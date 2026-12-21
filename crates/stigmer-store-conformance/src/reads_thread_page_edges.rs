//! Paged thread reads at their edges (ADR 0025): a thread of exactly the limit and one more, a
//! limit of 1 walked both ways, a root alone, positions at and below the first reply, positions
//! past what SQL stores, and threads of other and archived boards.

use stigmer_core::{BoardId, Cursor, Message, ThreadPosition, THREAD_PAGE_MAX_LIMIT};
use stigmer_store::{Entity, Store, StoreError};

use crate::reads_thread_pages::{assert_cursors, page_ok, request, seqs};
use crate::support::{
    board, board_archived, board_created, new_thread, new_thread_on, ok, post_ok, reply, reply_on,
    NOW,
};

/// Posts a thread of `n` replies on main; returns the root and the replies.
async fn thread_of<S: Store>(store: &S, n: usize, scenario: &str) -> (Message, Vec<Message>) {
    let root = post_ok(store, new_thread("eng", "alice", "root"), scenario).await;
    let mut replies = Vec::with_capacity(n);
    for i in 0..n {
        let text = format!("reply {i}");
        replies.push(
            post_ok(store, reply(&root.message.id, "bob", &text), scenario)
                .await
                .message,
        );
    }
    (root.message, replies)
}

pub(crate) async fn a_thread_of_exactly_the_limit_is_one_page_and_one_more_is_two<S: Store>(
    store: S,
) {
    const SCENARIO: &str = "a_thread_of_exactly_the_limit_is_one_page_and_one_more_is_two";
    let max = THREAD_PAGE_MAX_LIMIT as usize;
    let (root, mut replies) = thread_of(&store, max, SCENARIO).await;
    let id = &root.id;
    for position in [ThreadPosition::First, ThreadPosition::Latest] {
        let page = page_ok(
            &store,
            id,
            request(THREAD_PAGE_MAX_LIMIT, position),
            SCENARIO,
        )
        .await;
        assert_eq!(
            seqs(&page.thread.replies),
            seqs(&replies),
            "{SCENARIO}: one whole page"
        );
        assert!(
            !page.has_more_after,
            "{SCENARIO}: exactly the limit, nothing after"
        );
        assert!(
            !page.has_more_before,
            "{SCENARIO}: exactly the limit, nothing before"
        );
    }

    replies.push(
        post_ok(&store, reply(id, "bob", "one more"), SCENARIO)
            .await
            .message,
    );
    let first = page_ok(
        &store,
        id,
        request(THREAD_PAGE_MAX_LIMIT, ThreadPosition::First),
        SCENARIO,
    )
    .await;
    assert_eq!(
        seqs(&first.thread.replies),
        seqs(&replies[..max]),
        "{SCENARIO}: first page"
    );
    assert!(
        first.has_more_after && !first.has_more_before,
        "{SCENARIO}: one more after"
    );
    let next = first.next_after.clone();
    let next = next.unwrap_or_else(|| panic!("{SCENARIO}: no next_after"));
    let second = page_ok(
        &store,
        id,
        request(THREAD_PAGE_MAX_LIMIT, ThreadPosition::After(next)),
        SCENARIO,
    )
    .await;
    assert_eq!(
        seqs(&second.thread.replies),
        seqs(&replies[max..]),
        "{SCENARIO}: the last one"
    );
    assert!(
        !second.has_more_after && second.has_more_before,
        "{SCENARIO}: second page flags"
    );
    assert_cursors(&second, SCENARIO);
    let latest = page_ok(
        &store,
        id,
        request(THREAD_PAGE_MAX_LIMIT, ThreadPosition::Latest),
        SCENARIO,
    )
    .await;
    assert_eq!(
        seqs(&latest.thread.replies),
        seqs(&replies[1..]),
        "{SCENARIO}: latest page"
    );
    assert!(
        latest.has_more_before && !latest.has_more_after,
        "{SCENARIO}: one more before"
    );
}

pub(crate) async fn a_limit_of_one_walks_every_reply_once_both_ways<S: Store>(store: S) {
    const SCENARIO: &str = "a_limit_of_one_walks_every_reply_once_both_ways";
    let (root, replies) = thread_of(&store, 5, SCENARIO).await;
    let all = seqs(&replies);

    let mut forward = Vec::new();
    let mut position = ThreadPosition::First;
    loop {
        let page = page_ok(&store, &root.id, request(1, position), SCENARIO).await;
        assert_eq!(page.thread.replies.len(), 1, "{SCENARIO}: one reply a page");
        assert_eq!(
            page.has_more_before,
            !forward.is_empty(),
            "{SCENARIO}: before, forward"
        );
        forward.extend(seqs(&page.thread.replies));
        assert_eq!(
            page.has_more_after,
            forward.len() < all.len(),
            "{SCENARIO}: after, forward"
        );
        if !page.has_more_after {
            break;
        }
        position = ThreadPosition::After(
            page.next_after
                .unwrap_or_else(|| panic!("{SCENARIO}: cursor")),
        );
    }
    assert_eq!(
        forward, all,
        "{SCENARIO}: forward, every reply once, in order"
    );

    let mut backward = Vec::new();
    let mut position = ThreadPosition::Latest;
    loop {
        let page = page_ok(&store, &root.id, request(1, position), SCENARIO).await;
        assert_eq!(page.thread.replies.len(), 1, "{SCENARIO}: one reply a page");
        assert_eq!(
            page.has_more_after,
            !backward.is_empty(),
            "{SCENARIO}: after, backward"
        );
        backward.splice(0..0, seqs(&page.thread.replies));
        assert_eq!(
            page.has_more_before,
            backward.len() < all.len(),
            "{SCENARIO}: before, backward"
        );
        if !page.has_more_before {
            break;
        }
        position = ThreadPosition::Before(
            page.prev_before
                .unwrap_or_else(|| panic!("{SCENARIO}: cursor")),
        );
    }
    assert_eq!(
        backward, all,
        "{SCENARIO}: backward, every reply once, in order"
    );
}

pub(crate) async fn a_root_alone_reads_an_empty_page_at_limit_one<S: Store>(store: S) {
    const SCENARIO: &str = "a_root_alone_reads_an_empty_page_at_limit_one";
    let (root, _) = thread_of(&store, 0, SCENARIO).await;
    let at = Cursor::from_seq(root.seq);
    for position in [
        ThreadPosition::First,
        ThreadPosition::Latest,
        ThreadPosition::After(at.clone()),
        ThreadPosition::Before(at),
    ] {
        let page = page_ok(&store, &root.id, request(1, position), SCENARIO).await;
        assert_eq!(
            page.thread.root, root,
            "{SCENARIO}: the root, never a reply"
        );
        assert!(page.thread.replies.is_empty(), "{SCENARIO}: no replies");
        assert!(
            !page.has_more_after && !page.has_more_before,
            "{SCENARIO}: no more"
        );
        assert_cursors(&page, SCENARIO);
    }
}

pub(crate) async fn a_page_before_the_first_reply_is_empty_with_the_thread_after<S: Store>(
    store: S,
) {
    const SCENARIO: &str = "a_page_before_the_first_reply_is_empty_with_the_thread_after";
    let (root, replies) = thread_of(&store, 3, SCENARIO).await;
    // At the first reply, at the root, and at the very first position of the log.
    for seq in [replies[0].seq, root.seq, 1] {
        let before = ThreadPosition::Before(Cursor::from_seq(seq));
        let page = page_ok(&store, &root.id, request(10, before), SCENARIO).await;
        assert!(
            page.thread.replies.is_empty(),
            "{SCENARIO}: nothing before {seq}"
        );
        assert!(page.has_more_after, "{SCENARIO}: the thread is after {seq}");
        assert!(!page.has_more_before, "{SCENARIO}: nothing before {seq}");
        assert_cursors(&page, SCENARIO);
    }
    // At the last reply: every reply but it, and it is after.
    let last = ThreadPosition::Before(Cursor::from_seq(replies[2].seq));
    let page = page_ok(&store, &root.id, request(10, last), SCENARIO).await;
    assert_eq!(
        seqs(&page.thread.replies),
        seqs(&replies[..2]),
        "{SCENARIO}: before the last"
    );
    assert!(
        page.has_more_after && !page.has_more_before,
        "{SCENARIO}: before the last, flags"
    );
}

pub(crate) async fn a_position_past_what_sql_stores_neither_panics_nor_wraps<S: Store>(store: S) {
    const SCENARIO: &str = "a_position_past_what_sql_stores_neither_panics_nor_wraps";
    let (root, replies) = thread_of(&store, 3, SCENARIO).await;
    let all = seqs(&replies);
    // i64::MAX + 1 and u64::MAX: wrapped to i64 they would be negative, before every reply.
    for seq in [1_u64 << 63, u64::MAX] {
        let after = ThreadPosition::After(Cursor::from_seq(seq));
        let page = page_ok(&store, &root.id, request(10, after), SCENARIO).await;
        assert!(
            page.thread.replies.is_empty(),
            "{SCENARIO}: nothing after {seq}"
        );
        assert!(
            !page.has_more_after && page.has_more_before,
            "{SCENARIO}: after {seq}, flags"
        );
        let before = ThreadPosition::Before(Cursor::from_seq(seq));
        let page = page_ok(&store, &root.id, request(10, before), SCENARIO).await;
        assert_eq!(
            seqs(&page.thread.replies),
            all,
            "{SCENARIO}: everything before {seq}"
        );
        assert!(
            !page.has_more_after && !page.has_more_before,
            "{SCENARIO}: before {seq}, flags"
        );
    }
}

pub(crate) async fn threads_of_other_and_archived_boards_read_as_read_thread_does<S: Store>(
    store: S,
) {
    const SCENARIO: &str = "threads_of_other_and_archived_boards_read_as_read_thread_does";
    let (ops, old) = (board("ops"), board("old"));
    for on in [&ops, &old] {
        ok(
            store.create_board(on, None, board_created(on, NOW)).await,
            SCENARIO,
        );
    }
    let elsewhere = post_ok(
        &store,
        new_thread_on(&ops, "eng", "alice", "ops root"),
        SCENARIO,
    )
    .await;
    post_ok(
        &store,
        reply_on(&ops, &elsewhere.message.id, "bob", "ops reply"),
        SCENARIO,
    )
    .await;
    let archived = post_ok(
        &store,
        new_thread_on(&old, "eng", "alice", "old root"),
        SCENARIO,
    )
    .await;
    post_ok(
        &store,
        reply_on(&old, &archived.message.id, "bob", "old reply"),
        SCENARIO,
    )
    .await;
    ok(
        store.archive_board(&old, board_archived(&old, NOW)).await,
        SCENARIO,
    );

    // Another board's thread, read through main: NotFound, as read_thread says.
    for position in [ThreadPosition::First, ThreadPosition::Latest] {
        let read = store
            .read_thread_page(
                &BoardId::main(),
                &elsewhere.message.id,
                request(10, position),
            )
            .await;
        assert!(
            matches!(
                read,
                Err(StoreError::NotFound {
                    entity: Entity::Thread,
                    ..
                })
            ),
            "{SCENARIO}: ops thread through main gave {read:?}"
        );
    }
    let old_through_main: Result<_, StoreError> = store
        .read_thread(&BoardId::main(), &archived.message.id)
        .await;
    assert!(
        matches!(
            old_through_main,
            Err(StoreError::NotFound {
                entity: Entity::Thread,
                ..
            })
        ),
        "{SCENARIO}: read_thread agrees, got {old_through_main:?}"
    );
    // On its own board, archived or not, the page is the thread read_thread returns.
    for (on, thread) in [(&ops, &elsewhere.message.id), (&old, &archived.message.id)] {
        let page = ok(
            store
                .read_thread_page(on, thread, request(10, ThreadPosition::First))
                .await,
            format_args!("{SCENARIO}: page of {thread} on {on}"),
        );
        let whole = ok(
            store.read_thread(on, thread).await,
            format_args!("{SCENARIO}: read_thread of {thread} on {on}"),
        );
        assert_eq!(page.thread, whole, "{SCENARIO}: {on}");
        assert_eq!(
            page.thread.replies.len(),
            1,
            "{SCENARIO}: {on} has its reply"
        );
    }
}
