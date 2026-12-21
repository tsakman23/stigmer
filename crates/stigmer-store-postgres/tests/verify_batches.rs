//! A chain check holds no pooled connection between its batches (audit item 15): with a pool of
//! one connection, a post made while the check is paused completes.

use std::time::Duration;

use stigmer_core::{BoardId, ChannelPath, NewMessage, Principal, Target};
use stigmer_store::{ChainReport, Store};
use stigmer_store_postgres::testing::{database_url, TestSchema};
use stigmer_store_postgres::{PgOptions, PgStore};

/// Upper bound on a post made between two batches; below the pool's 30-second wait, so a post
/// that waited for a connection the check kept fails here first.
const POST_BOUND: Duration = Duration::from_secs(10);

fn new_thread(text: &str) -> NewMessage {
    NewMessage::new(
        BoardId::main(),
        Target::NewThread {
            channel: ChannelPath::new("eng").unwrap(),
        },
        Principal::new("alice").unwrap(),
        text.to_owned(),
        vec![],
        None,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verify_holds_no_connection_between_batches() {
    const TEST: &str = "a_verify_holds_no_connection_between_batches";
    let Some(url) = database_url(TEST).unwrap() else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let options = PgOptions {
        max_connections: 1,
        ..schema.options()
    };
    let store = PgStore::connect(schema.url(), options).await.unwrap();
    store.migrate().await.unwrap();
    let main = BoardId::main();
    for n in 0..20 {
        store.post(new_thread(&format!("m{n}"))).await.unwrap();
    }

    let mut pauses = Vec::new();
    let report = store
        .verify_chain_in_batches_for_tests(&main, 7, |checked| {
            pauses.push(checked);
            let store = &store;
            async move {
                assert_eq!(store.pool_in_use_for_tests(), 0, "{TEST}: connection held");
                tokio::time::timeout(POST_BOUND, store.post(new_thread("between batches")))
                    .await
                    .expect("a post between batches waited for the paused check")
                    .unwrap();
            }
        })
        .await
        .unwrap();
    let valid = |checked| ChainReport {
        valid: true,
        checked,
        first_bad_seq: None,
    };
    assert_eq!(pauses, [7, 14], "{TEST}: a pause after each full batch");
    assert_eq!(
        report,
        valid(20),
        "{TEST}: stops at the head read at the start"
    );
    assert_eq!(store.verify_chain(&main).await.unwrap(), valid(22));
}
