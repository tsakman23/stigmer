//! Paged thread reads (ADR 0025): the root always, up to a limit of replies oldest first, from
//! the start, after or before a position, or from the end, with flags and cursors that walk the
//! whole thread with no gap and no duplicate.

use stigmer_core::{
    BoardId, Cursor, Message, MessageId, PrincipalKind, Role, Target, ThreadPage,
    ThreadPageRequest, ThreadPosition,
};
use stigmer_store::{Entity, IdentityStore, Store, StoreError};

use crate::identity::NOW;
use crate::support::{channel, label, message, new_thread, ok, post_ok, principal, reply};

pub(crate) fn request(limit: u32, position: ThreadPosition) -> ThreadPageRequest {
    ThreadPageRequest { limit, position }
}

pub(crate) async fn page_ok<S: Store>(
    store: &S,
    thread: &MessageId,
    request: ThreadPageRequest,
    scenario: &str,
) -> ThreadPage {
    let what = format!("{scenario}: read_thread_page({request:?})");
    ok(
        store
            .read_thread_page(&BoardId::main(), thread, request)
            .await,
        what,
    )
}

pub(crate) fn seqs(messages: &[Message]) -> Vec<u64> {
    messages.iter().map(|m| m.seq).collect()
}

/// The cursors a page must carry for its replies.
pub(crate) fn assert_cursors(page: &ThreadPage, scenario: &str) {
    let replies = &page.thread.replies;
    assert_eq!(
        page.prev_before,
        replies.first().map(|m| Cursor::from_seq(m.seq)),
        "{scenario}: prev_before is the first reply's position"
    );
    assert_eq!(
        page.next_after,
        replies.last().map(|m| Cursor::from_seq(m.seq)),
        "{scenario}: next_after is the last reply's position"
    );
}

/// Posts a thread of `n` replies on main, with a reply to another thread after every 97th, so
/// the thread's positions are not contiguous. Returns the root and the replies as posted.
async fn long_thread<S: Store>(store: &S, n: usize, scenario: &str) -> (Message, Vec<Message>) {
    let root = post_ok(store, new_thread("eng", "alice", "root"), scenario).await;
    let other = post_ok(store, new_thread("eng", "alice", "other"), scenario).await;
    let mut replies = Vec::with_capacity(n);
    for i in 0..n {
        let text = format!("reply {i}");
        let answer = post_ok(store, reply(&root.message.id, "bob", &text), scenario).await;
        replies.push(answer.message);
        if i % 97 == 0 {
            post_ok(store, reply(&other.message.id, "carol", "aside"), scenario).await;
        }
    }
    (root.message, replies)
}

pub(crate) async fn a_long_thread_pages_forward_backward_and_from_the_end<S: Store>(store: S) {
    const SCENARIO: &str = "a_long_thread_pages_forward_backward_and_from_the_end";
    let (root, replies) = long_thread(&store, 2_500, SCENARIO).await;
    let id = &root.id;
    let all = seqs(&replies);

    // Forward from the start: 1000, 1000, 500.
    let mut walked = Vec::new();
    let mut position = ThreadPosition::First;
    let mut sizes = Vec::new();
    loop {
        let page = page_ok(&store, id, request(1_000, position), SCENARIO).await;
        assert_eq!(page.thread.root, root, "{SCENARIO}: the root on every page");
        assert_cursors(&page, SCENARIO);
        assert_eq!(
            page.has_more_before,
            !walked.is_empty(),
            "{SCENARIO}: has_more_before forward after {} replies",
            walked.len()
        );
        sizes.push(page.thread.replies.len());
        walked.extend(seqs(&page.thread.replies));
        assert_eq!(
            page.has_more_after,
            walked.len() < all.len(),
            "{SCENARIO}: has_more_after forward after {} replies",
            walked.len()
        );
        if !page.has_more_after {
            break;
        }
        let next = page.next_after.clone();
        position = ThreadPosition::After(next.unwrap_or_else(|| panic!("{SCENARIO}: no cursor")));
    }
    assert_eq!(
        sizes,
        vec![1_000, 1_000, 500],
        "{SCENARIO}: forward page sizes"
    );
    assert_eq!(
        walked, all,
        "{SCENARIO}: forward walk, no gap, no duplicate"
    );

    // A limit above the maximum is clamped to it; one below 1 to 1.
    let big = page_ok(&store, id, request(5_000, ThreadPosition::First), SCENARIO).await;
    assert_eq!(
        big.thread.replies.len(),
        1_000,
        "{SCENARIO}: limit clamped to 1000"
    );
    let one = page_ok(&store, id, request(0, ThreadPosition::First), SCENARIO).await;
    assert_eq!(
        seqs(&one.thread.replies),
        all[..1],
        "{SCENARIO}: limit 0 is 1"
    );
    assert!(
        one.has_more_after && !one.has_more_before,
        "{SCENARIO}: limit 0 flags"
    );

    // The newest 200, oldest first.
    let latest = page_ok(&store, id, request(200, ThreadPosition::Latest), SCENARIO).await;
    assert_eq!(
        latest.thread.root, root,
        "{SCENARIO}: the root with the latest page"
    );
    assert_eq!(
        seqs(&latest.thread.replies),
        all[all.len() - 200..],
        "{SCENARIO}: latest 200, oldest first"
    );
    assert!(latest.has_more_before, "{SCENARIO}: latest has_more_before");
    assert!(!latest.has_more_after, "{SCENARIO}: latest has_more_after");
    assert_cursors(&latest, SCENARIO);

    // Back from there to the root.
    let mut back = seqs(&latest.thread.replies);
    let mut cursor = latest.prev_before.clone();
    let mut has_more = latest.has_more_before;
    while has_more {
        let before = cursor.unwrap_or_else(|| panic!("{SCENARIO}: no prev_before"));
        let page = page_ok(
            &store,
            id,
            request(1_000, ThreadPosition::Before(before)),
            SCENARIO,
        )
        .await;
        assert_cursors(&page, SCENARIO);
        assert!(
            page.has_more_after,
            "{SCENARIO}: a page before has more after"
        );
        let mut earlier = seqs(&page.thread.replies);
        earlier.extend(back);
        back = earlier;
        assert_eq!(
            page.has_more_before,
            back.len() < all.len(),
            "{SCENARIO}: has_more_before backward with {} replies",
            back.len()
        );
        has_more = page.has_more_before;
        cursor = page.prev_before;
    }
    assert_eq!(back, all, "{SCENARIO}: backward walk, no gap, no duplicate");

    // Past the end: nothing more after, everything before.
    let past = Cursor::from_seq(all[all.len() - 1] + 1_000);
    let page = page_ok(
        &store,
        id,
        request(10, ThreadPosition::After(past)),
        SCENARIO,
    )
    .await;
    assert!(
        page.thread.replies.is_empty(),
        "{SCENARIO}: a page past the end is empty"
    );
    assert!(!page.has_more_after, "{SCENARIO}: nothing after the end");
    assert!(
        page.has_more_before,
        "{SCENARIO}: the thread is before the end"
    );
    assert_cursors(&page, SCENARIO);

    // A position between two replies that belongs to another thread: the next reply follows it.
    let aside = all[0] + 1;
    assert!(
        !all.contains(&aside),
        "{SCENARIO}: the fixture's aside is not a reply"
    );
    let page = page_ok(
        &store,
        id,
        request(2, ThreadPosition::After(Cursor::from_seq(aside))),
        SCENARIO,
    )
    .await;
    assert_eq!(
        seqs(&page.thread.replies),
        all[1..3],
        "{SCENARIO}: after another thread's position"
    );
    assert!(
        page.has_more_before && page.has_more_after,
        "{SCENARIO}: in the middle"
    );
    let page = page_ok(
        &store,
        id,
        request(2, ThreadPosition::Before(Cursor::from_seq(aside))),
        SCENARIO,
    )
    .await;
    assert_eq!(
        seqs(&page.thread.replies),
        all[..1],
        "{SCENARIO}: before another thread's position"
    );
    assert!(
        !page.has_more_before && page.has_more_after,
        "{SCENARIO}: at the start"
    );
}

pub(crate) async fn a_short_thread_reads_as_it_did_with_no_more_either_way<S>(store: S)
where
    S: Store + IdentityStore,
{
    const SCENARIO: &str = "a_short_thread_reads_as_it_did_with_no_more_either_way";
    let main = BoardId::main();
    for (name, kind) in [
        ("bot", PrincipalKind::Agent),
        ("alice", PrincipalKind::Human),
    ] {
        let added = store
            .add_member(&main, &principal(name), kind, Role::Member, NOW)
            .await;
        ok(added, format_args!("{SCENARIO}: add {name}"));
    }
    let root = post_ok(
        &store,
        message(
            main.clone(),
            Target::NewThread {
                channel: channel("eng"),
            },
            "bot",
            "root",
            vec![label("kind", "bug"), label("area", "store")],
        ),
        SCENARIO,
    )
    .await
    .message;
    let mut posted = Vec::new();
    for (author, labels) in [
        ("alice", vec![label("x", "1")]),
        ("zed", vec![]),
        (
            "bot",
            vec![label("b", "2"), label("a", "1"), label("c", "3")],
        ),
    ] {
        let target = Target::Reply {
            thread: root.id.clone(),
        };
        let msg = message(main.clone(), target, author, "reply", labels);
        posted.push(post_ok(&store, msg, SCENARIO).await.message);
    }

    let page = page_ok(&store, &root.id, ThreadPageRequest::default(), SCENARIO).await;
    assert_eq!(
        page.thread.root, root,
        "{SCENARIO}: the root, field by field"
    );
    assert_eq!(
        page.thread.replies, posted,
        "{SCENARIO}: the replies, field by field"
    );
    assert!(
        !page.has_more_after && !page.has_more_before,
        "{SCENARIO}: nothing more"
    );
    assert_cursors(&page, SCENARIO);
    let thread = ok(
        store.read_thread(&main, &root.id).await,
        format_args!("{SCENARIO}: read_thread"),
    );
    assert_eq!(
        thread, page.thread,
        "{SCENARIO}: read_thread is the first page"
    );
    let latest = page_ok(
        &store,
        &root.id,
        request(1_000, ThreadPosition::Latest),
        SCENARIO,
    )
    .await;
    assert_eq!(
        latest, page,
        "{SCENARIO}: the latest page of a short thread is the thread"
    );
}

pub(crate) async fn a_thread_without_replies_reads_an_empty_page<S: Store>(store: S) {
    const SCENARIO: &str = "a_thread_without_replies_reads_an_empty_page";
    let root = post_ok(&store, new_thread("eng", "alice", "alone"), SCENARIO)
        .await
        .message;
    let head = Cursor::from_seq(root.seq);
    for position in [
        ThreadPosition::First,
        ThreadPosition::Latest,
        ThreadPosition::After(head.clone()),
        ThreadPosition::Before(head),
    ] {
        let page = page_ok(&store, &root.id, request(10, position), SCENARIO).await;
        assert_eq!(page.thread.root, root, "{SCENARIO}: the root");
        assert!(page.thread.replies.is_empty(), "{SCENARIO}: no replies");
        assert!(
            !page.has_more_after && !page.has_more_before,
            "{SCENARIO}: no more"
        );
        assert_cursors(&page, SCENARIO);
    }
}

pub(crate) async fn replies_posted_between_pages_follow_the_cursor<S: Store>(store: S) {
    const SCENARIO: &str = "replies_posted_between_pages_follow_the_cursor";
    let root = post_ok(&store, new_thread("eng", "alice", "root"), SCENARIO)
        .await
        .message;
    let mut posted = Vec::new();
    for i in 0..5 {
        let text = format!("early {i}");
        posted.push(
            post_ok(&store, reply(&root.id, "bob", &text), SCENARIO)
                .await
                .message,
        );
    }
    let first = page_ok(
        &store,
        &root.id,
        request(2, ThreadPosition::First),
        SCENARIO,
    )
    .await;
    let mut walked = seqs(&first.thread.replies);
    for i in 0..3 {
        let text = format!("late {i}");
        posted.push(
            post_ok(&store, reply(&root.id, "carol", &text), SCENARIO)
                .await
                .message,
        );
    }
    let mut next = first.next_after;
    loop {
        let after = next.unwrap_or_else(|| panic!("{SCENARIO}: no next_after"));
        let page = page_ok(
            &store,
            &root.id,
            request(2, ThreadPosition::After(after)),
            SCENARIO,
        )
        .await;
        walked.extend(seqs(&page.thread.replies));
        if !page.has_more_after {
            break;
        }
        next = page.next_after;
    }
    assert_eq!(
        walked,
        seqs(&posted),
        "{SCENARIO}: every reply once, the late ones included"
    );
}

pub(crate) async fn a_paged_read_of_anything_but_a_thread_root_is_not_found<S: Store>(store: S) {
    const SCENARIO: &str = "a_paged_read_of_anything_but_a_thread_root_is_not_found";
    let root = post_ok(&store, new_thread("eng", "alice", "root"), SCENARIO).await;
    let answer = post_ok(&store, reply(&root.message.id, "bob", "answer"), SCENARIO).await;
    let unknown = ok(MessageId::new("msg_0123456789abcdef01234567"), SCENARIO);
    let nowhere = ok(BoardId::new("nowhere"), SCENARIO);
    let cases = [
        (BoardId::main(), unknown),
        (BoardId::main(), answer.message.id),
        (nowhere, root.message.id),
    ];
    for (board, id) in cases {
        for position in [ThreadPosition::First, ThreadPosition::Latest] {
            let what = format!("{position:?}");
            let result = store
                .read_thread_page(&board, &id, request(10, position))
                .await;
            assert!(
                matches!(
                    result,
                    Err(StoreError::NotFound {
                        entity: Entity::Thread,
                        ..
                    })
                ),
                "{SCENARIO}: {board} {id} {what} gave {result:?}"
            );
        }
    }
}
