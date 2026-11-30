//! Channel lists: the channels of a board that hold threads, latest activity first (built on
//! ADR 0015's thread summaries).

use stigmer_core::{BoardId, ChannelPath, ChannelSummary, CHANNEL_LIST_MAX_LIMIT};
use stigmer_store::{Entity, Store, StoreError};

use crate::support::{
    board, board_archived, board_created, channel, new_thread, new_thread_on, ok, post_ok, reply,
    NOW,
};

/// The channel list of `on`, panicking with `scenario` if the store refuses it.
async fn list<S: Store>(
    store: &S,
    on: &BoardId,
    prefix: Option<&str>,
    limit: u32,
    scenario: &str,
) -> Vec<ChannelSummary> {
    let prefix = prefix.map(channel);
    ok(
        store.list_channels(on, prefix.as_ref(), limit).await,
        format_args!("{scenario}: list_channels({prefix:?}, {limit})"),
    )
}

fn summary(path: &str, thread_count: u32, last_seq: u64) -> ChannelSummary {
    ChannelSummary {
        path: channel(path),
        thread_count,
        last_seq,
    }
}

fn paths(listed: &[ChannelSummary]) -> Vec<&str> {
    listed.iter().map(|c| c.path.as_str()).collect()
}

pub(crate) async fn list_channels_of_an_empty_board_is_empty<S: Store>(store: S) {
    const SCENARIO: &str = "list_channels_of_an_empty_board_is_empty";
    let main = BoardId::main();
    assert_eq!(
        list(&store, &main, None, 50, SCENARIO).await,
        vec![],
        "{SCENARIO}: all"
    );
    assert_eq!(
        list(&store, &main, Some("eng"), 50, SCENARIO).await,
        vec![],
        "{SCENARIO}: under a prefix"
    );
}

pub(crate) async fn list_channels_orders_by_latest_activity_and_counts_thread_roots<S: Store>(
    store: S,
) {
    const SCENARIO: &str = "list_channels_orders_by_latest_activity_and_counts_thread_roots";
    let main = BoardId::main();
    let first = post_ok(&store, new_thread("research/tls", "alice", "a"), SCENARIO).await;
    post_ok(&store, new_thread("ops", "alice", "b"), SCENARIO).await;
    post_ok(&store, new_thread("research/tls", "bob", "c"), SCENARIO).await;
    let last = post_ok(&store, new_thread("research/rust", "bob", "d"), SCENARIO).await;
    assert_eq!(last.event.seq, 4, "{SCENARIO}: four events");
    assert_eq!(
        list(&store, &main, None, 50, SCENARIO).await,
        vec![
            summary("research/rust", 1, 4),
            summary("research/tls", 2, 3),
            summary("ops", 1, 2),
        ],
        "{SCENARIO}: the channel posted to last comes first"
    );

    // Replies move their channel up and leave the thread count alone.
    post_ok(&store, reply(&first.message.id, "carol", "one"), SCENARIO).await;
    let answer = post_ok(&store, reply(&first.message.id, "dave", "two"), SCENARIO).await;
    assert_eq!(
        list(&store, &main, None, 50, SCENARIO).await,
        vec![
            summary("research/tls", 2, answer.event.seq),
            summary("research/rust", 1, 4),
            summary("ops", 1, 2),
        ],
        "{SCENARIO}: a reply moves its channel to the top; replies are not threads"
    );
}

pub(crate) async fn list_channels_matches_whole_path_segments_only<S: Store>(store: S) {
    const SCENARIO: &str = "list_channels_matches_whole_path_segments_only";
    let main = BoardId::main();
    for path in [
        "research",
        "research/tls",
        "research/tls",
        "research2",
        "researchx/tls",
        "a_b/c",
        "axb/c",
    ] {
        post_ok(&store, new_thread(path, "alice", path), SCENARIO).await;
    }
    assert_eq!(
        list(&store, &main, Some("research"), 50, SCENARIO).await,
        vec![summary("research/tls", 2, 3), summary("research", 1, 1)],
        "{SCENARIO}: the prefix itself and what sits under it, each channel on its own"
    );
    assert_eq!(
        paths(&list(&store, &main, Some("research/tls"), 50, SCENARIO).await),
        vec!["research/tls"],
        "{SCENARIO}: a deeper prefix"
    );
    assert_eq!(
        paths(&list(&store, &main, Some("a_b"), 50, SCENARIO).await),
        vec!["a_b/c"],
        "{SCENARIO}: _ is not a wildcard"
    );
    assert_eq!(
        list(&store, &main, Some("resea"), 50, SCENARIO).await,
        vec![],
        "{SCENARIO}: part of a segment matches nothing"
    );
    assert_eq!(
        paths(&list(&store, &main, None, 50, SCENARIO).await),
        vec![
            "axb/c",
            "a_b/c",
            "researchx/tls",
            "research2",
            "research/tls",
            "research"
        ],
        "{SCENARIO}: no prefix lists every channel"
    );
}

pub(crate) async fn list_channels_clamps_the_limit_to_1_and_the_maximum<S: Store>(store: S) {
    const SCENARIO: &str = "list_channels_clamps_the_limit_to_1_and_the_maximum";
    let max = ok(usize::try_from(CHANNEL_LIST_MAX_LIMIT), SCENARIO);
    // One channel more than a list may hold; channel `c<i>` gets event `i + 1`.
    let name = |i: usize| format!("c{i:04}");
    let main = BoardId::main();
    for i in 0..=max {
        post_ok(&store, new_thread(&name(i), "alice", "x"), SCENARIO).await;
    }
    let seq = |i: usize| ok(u64::try_from(i + 1), SCENARIO);
    let newest = summary(&name(max), 1, seq(max));
    let zero = list(&store, &main, None, 0, SCENARIO).await;
    assert_eq!(zero, vec![newest.clone()], "{SCENARIO}: 0 is 1");
    let three = list(&store, &main, None, 3, SCENARIO).await;
    let expected: Vec<String> = (max - 2..=max).rev().map(name).collect();
    assert_eq!(paths(&three), expected, "{SCENARIO}: 3");
    for limit in [CHANNEL_LIST_MAX_LIMIT + 1, 10_000, u32::MAX] {
        let all = list(&store, &main, None, limit, SCENARIO).await;
        assert_eq!(
            all.len(),
            max,
            "{SCENARIO}: {limit} is {CHANNEL_LIST_MAX_LIMIT}"
        );
        assert_eq!(all[0], newest, "{SCENARIO}: {limit}: newest first");
        assert_eq!(
            all[max - 1],
            summary(&name(1), 1, seq(1)),
            "{SCENARIO}: {limit}: the oldest channel is the one left out"
        );
    }
}

pub(crate) async fn list_channels_works_on_archived_boards_and_keeps_boards_apart<S: Store>(
    store: S,
) {
    const SCENARIO: &str = "list_channels_works_on_archived_boards_and_keeps_boards_apart";
    let old = board("old");
    ok(
        store
            .create_board(&old, None, board_created(&old, NOW))
            .await,
        format_args!("{SCENARIO}: create"),
    );
    post_ok(&store, new_thread_on(&old, "eng", "alice", "x"), SCENARIO).await;
    post_ok(&store, new_thread_on(&old, "ops", "alice", "y"), SCENARIO).await;
    post_ok(&store, new_thread("sales", "alice", "on main"), SCENARIO).await;
    ok(
        store.archive_board(&old, board_archived(&old, NOW)).await,
        format_args!("{SCENARIO}: archive"),
    );
    assert_eq!(
        list(&store, &old, None, 50, SCENARIO).await,
        vec![summary("ops", 1, 2), summary("eng", 1, 1)],
        "{SCENARIO}: an archived board still lists its channels, and only its own"
    );
    assert_eq!(
        list(&store, &BoardId::main(), None, 50, SCENARIO).await,
        vec![summary("sales", 1, 1)],
        "{SCENARIO}: main lists only its own"
    );
}

pub(crate) async fn list_channels_of_an_unknown_board_is_not_found<S: Store>(store: S) {
    const SCENARIO: &str = "list_channels_of_an_unknown_board_is_not_found";
    let nowhere = board("nowhere");
    let missing = Err(StoreError::NotFound {
        entity: Entity::Board,
        id: "nowhere".to_owned(),
    });
    assert_eq!(
        store.list_channels(&nowhere, None, 50).await,
        missing,
        "{SCENARIO}: no prefix"
    );
    let eng = channel("eng");
    assert_eq!(
        store.list_channels(&nowhere, Some(&eng), 50).await,
        missing,
        "{SCENARIO}: with a prefix"
    );
}

pub(crate) async fn list_channels_round_trips_the_longest_paths<S: Store>(store: S) {
    const SCENARIO: &str = "list_channels_round_trips_the_longest_paths";
    let main = BoardId::main();
    // Eight segments, 128 bytes: the longest path there can be, every legal character in it.
    let longest = format!(
        "{}/{}",
        ["ab.c_d-e0123456"; 7].join("/"),
        "z9.y_x-w87654321"
    );
    assert_eq!(longest.len(), 128, "{SCENARIO}: the test path");
    post_ok(&store, new_thread(&longest, "alice", "deep"), SCENARIO).await;
    post_ok(&store, new_thread("eng", "alice", "short"), SCENARIO).await;
    assert_eq!(
        list(&store, &main, Some(&longest), 50, SCENARIO).await,
        vec![summary(&longest, 1, 1)],
        "{SCENARIO}: the longest path as prefix and as result"
    );
    assert_eq!(
        paths(&list(&store, &main, Some("ab.c_d-e0123456"), 50, SCENARIO).await),
        vec![longest.as_str()],
        "{SCENARIO}: under its first segment"
    );
    // A path outside [a-z0-9._-] cannot exist, so no backend ever stores or returns one.
    for bad in [
        "caf\u{e9}",
        "\u{202e}eng",
        "eng\u{0}",
        "eng\nops",
        &"a".repeat(129),
    ] {
        assert!(
            ChannelPath::new(bad).is_err(),
            "{SCENARIO}: {bad:?} is refused"
        );
    }
}
