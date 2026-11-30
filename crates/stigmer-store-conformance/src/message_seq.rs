//! Every message carries the sequence number of the event that recorded it: a thread root the
//! sequence of its `thread.created` event, a reply that of its `message.replied` event. Every
//! path that returns a message (post, replay, thread read) agrees with the log.
//!
//! The stores read `seq` by joining a message to its event, which relies on every message having
//! exactly one event (`thread.created` or `message.replied`). The `events_message` index on
//! `(board_id, message_id)` is not unique, so the schema does not enforce this. A future event
//! kind that points at an existing message must revisit those joins (in each backend's
//! `find_keyed` and `read_thread`): Postgres `query_opt` would fail on the second row, SQLite
//! would take the first.

use std::collections::HashMap;

use stigmer_core::{BoardId, Event, EventFilter, EventKind, Message, MessageId};
use stigmer_store::Store;

use crate::support::{keyed, new_thread, ok, post_ok, reply, valid_chain, verify_main};

/// Reads a main-board thread, panicking with `scenario` on error.
async fn thread_ok<S: Store>(store: &S, thread: &MessageId, scenario: &str) -> Vec<Message> {
    let read = ok(
        store.read_thread(&BoardId::main(), thread).await,
        format_args!("{scenario}: read_thread failed"),
    );
    let mut messages = vec![read.root];
    messages.extend(read.replies);
    messages
}

/// Every main-board event, oldest first.
async fn all_events<S: Store>(store: &S, scenario: &str) -> Vec<Event> {
    ok(
        store
            .events_after(&BoardId::main(), None, &EventFilter::default(), 500)
            .await,
        format_args!("{scenario}: events_after failed"),
    )
}

/// Asserts that every message of every thread on the main board carries the sequence of the
/// event that names it, and that every event's message is found.
async fn assert_every_message_matches_its_event<S: Store>(store: &S, scenario: &str) {
    let events = all_events(store, scenario).await;
    let mut messages: HashMap<MessageId, Message> = HashMap::new();
    for event in events.iter().filter(|e| e.kind == EventKind::ThreadCreated) {
        for message in thread_ok(store, &event.thread_id, scenario).await {
            messages.insert(message.id.clone(), message);
        }
    }
    assert_eq!(
        messages.len(),
        events.len(),
        "{scenario}: one message per event"
    );
    for event in &events {
        let Some(message) = messages.get(&event.message_id) else {
            panic!("{scenario}: no message for event {}", event.seq);
        };
        assert_eq!(
            message.seq, event.seq,
            "{scenario}: message {} carries the sequence of its event",
            message.id
        );
    }
}

pub(crate) async fn posted_message_carries_the_sequence_of_its_event<S: Store>(store: S) {
    const SCENARIO: &str = "posted_message_carries_the_sequence_of_its_event";
    let root = post_ok(&store, new_thread("eng", "alice", "root"), SCENARIO).await;
    let other = post_ok(&store, new_thread("ops", "bob", "other"), SCENARIO).await;
    let answer = post_ok(&store, reply(&root.message.id, "bob", "answer"), SCENARIO).await;
    for posted in [&root, &other, &answer] {
        assert_eq!(
            posted.message.seq, posted.event.seq,
            "{SCENARIO}: posted message and its event"
        );
    }
    assert_eq!(
        [root.message.seq, other.message.seq, answer.message.seq],
        [1, 2, 3],
        "{SCENARIO}: sequences in posting order"
    );
}

pub(crate) async fn read_thread_messages_carry_the_sequence_of_their_events<S: Store>(store: S) {
    const SCENARIO: &str = "read_thread_messages_carry_the_sequence_of_their_events";
    // Interleave two threads so a thread's sequences have gaps: a sequence computed from the
    // position in the thread, or from the head, differs from the event's.
    let first = post_ok(&store, new_thread("eng", "alice", "first"), SCENARIO).await;
    let second = post_ok(&store, new_thread("eng", "bob", "second"), SCENARIO).await;
    let mut replies = Vec::new();
    for n in 0..3 {
        replies.push(
            post_ok(
                &store,
                reply(&first.message.id, "bob", &format!("reply {n}")),
                SCENARIO,
            )
            .await,
        );
        post_ok(
            &store,
            reply(&second.message.id, "alice", &format!("noise {n}")),
            SCENARIO,
        )
        .await;
    }

    let read = ok(
        store.read_thread(&BoardId::main(), &first.message.id).await,
        format_args!("{SCENARIO}: read_thread failed"),
    );
    assert_eq!(
        read.root.seq, first.event.seq,
        "{SCENARIO}: the root carries its thread.created sequence"
    );
    assert_eq!(read.root, first.message, "{SCENARIO}: root as posted");
    let got: Vec<u64> = read.replies.iter().map(|m| m.seq).collect();
    let want: Vec<u64> = replies.iter().map(|p| p.event.seq).collect();
    assert_eq!(
        got, want,
        "{SCENARIO}: each reply carries its event's sequence"
    );
    assert!(
        got.windows(2).all(|pair| pair[0] < pair[1]),
        "{SCENARIO}: reply sequences strictly increase: {got:?}"
    );
    assert_eq!(want, [3, 5, 7], "{SCENARIO}: the interleaved sequences");
    assert_every_message_matches_its_event(&store, SCENARIO).await;
}

pub(crate) async fn every_event_names_a_message_carrying_its_sequence<S: Store>(store: S) {
    const SCENARIO: &str = "every_event_names_a_message_carrying_its_sequence";
    let a = post_ok(&store, new_thread("eng", "alice", "a"), SCENARIO).await;
    let b = post_ok(&store, new_thread("ops/db", "bob", "b"), SCENARIO).await;
    post_ok(&store, reply(&b.message.id, "alice", "b1"), SCENARIO).await;
    post_ok(&store, reply(&a.message.id, "bob", "a1"), SCENARIO).await;
    post_ok(&store, new_thread("eng", "carol", "c"), SCENARIO).await;
    post_ok(&store, reply(&b.message.id, "carol", "b2"), SCENARIO).await;
    assert_eq!(all_events(&store, SCENARIO).await.len(), 6, "{SCENARIO}");
    assert_every_message_matches_its_event(&store, SCENARIO).await;
}

pub(crate) async fn idempotent_replay_returns_the_original_sequence<S: Store>(store: S) {
    const SCENARIO: &str = "idempotent_replay_returns_the_original_sequence";
    let root_msg = keyed(new_thread("eng", "alice", "root"), "root-1");
    let root = post_ok(&store, root_msg.clone(), SCENARIO).await;
    let reply_msg = keyed(reply(&root.message.id, "bob", "answer"), "reply-1");
    let answer = post_ok(&store, reply_msg.clone(), SCENARIO).await;
    // Move the head on, so a replay that reported the head would be caught.
    post_ok(&store, new_thread("eng", "carol", "later"), SCENARIO).await;
    post_ok(&store, new_thread("eng", "carol", "later still"), SCENARIO).await;

    let root_again = post_ok(&store, root_msg, SCENARIO).await;
    let answer_again = post_ok(&store, reply_msg, SCENARIO).await;
    assert!(root_again.replayed && answer_again.replayed, "{SCENARIO}");
    assert_eq!(root_again.message.seq, 1, "{SCENARIO}: root replay");
    assert_eq!(answer_again.message.seq, 2, "{SCENARIO}: reply replay");
    assert_eq!(
        root_again.message, root.message,
        "{SCENARIO}: root as posted"
    );
    assert_eq!(
        answer_again.message, answer.message,
        "{SCENARIO}: reply as posted"
    );
    assert_eq!(
        verify_main(&store, SCENARIO).await,
        valid_chain(4),
        "{SCENARIO}: replays write nothing"
    );
}

/// Two handles on one database report the same sequence for the same message, written by
/// either handle and read or replayed through either.
pub(crate) async fn message_sequence_is_the_same_across_handles<S: Store>(a: S, b: S) {
    const SCENARIO: &str = "message_sequence_is_the_same_across_handles";
    let root_msg = keyed(new_thread("eng", "alice", "root"), "root-1");
    let root = post_ok(&a, root_msg.clone(), SCENARIO).await;
    let answer = post_ok(&b, reply(&root.message.id, "bob", "answer"), SCENARIO).await;
    post_ok(&a, reply(&root.message.id, "carol", "more"), SCENARIO).await;

    let through_a = thread_ok(&a, &root.message.id, SCENARIO).await;
    let through_b = thread_ok(&b, &root.message.id, SCENARIO).await;
    assert_eq!(
        through_a, through_b,
        "{SCENARIO}: both handles read the same thread"
    );
    let seqs: Vec<u64> = through_b.iter().map(|m| m.seq).collect();
    assert_eq!(
        seqs,
        [1, 2, 3],
        "{SCENARIO}: sequences through the other handle"
    );
    assert_eq!(through_a[1], answer.message, "{SCENARIO}: reply as posted");

    let replayed = post_ok(&b, root_msg, SCENARIO).await;
    assert!(
        replayed.replayed,
        "{SCENARIO}: the retry through b is a replay"
    );
    assert_eq!(
        replayed.message, root.message,
        "{SCENARIO}: a replay through the other handle keeps the original sequence"
    );
    assert_every_message_matches_its_event(&a, SCENARIO).await;
    assert_every_message_matches_its_event(&b, SCENARIO).await;
}
