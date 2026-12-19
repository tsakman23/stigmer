//! A long chain verifies in batches (audit item 15): the report is the same whatever the batch
//! size, a bad event or a gap is found exactly at and around batch boundaries, and a post made
//! between two batches neither waits for the check nor breaks it.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use stigmer_core::BoardId;
use stigmer_store::{ChainReport, Store};

use crate::fixture::Fixture;
use crate::support::{fail, new_thread, ok, post_ok, valid_chain, verify_main};

const SCENARIO: &str = "chain_batches";
/// Three batches of the backends' 1,000, and hundreds of [`TINY`] ones.
const EVENTS: u64 = 2_500;
/// Tiny batches, so most events sit at or next to a boundary.
const TINY: u64 = 7;
const FULL: u64 = 1_000;
/// Upper bound on a post made between two batches: one that waited for the paused check's
/// connection or lock would hit it.
const POST_BOUND: Duration = Duration::from_secs(10);

pub(crate) async fn a_long_chain_verifies_in_batches<X: Fixture>(fixture: &X) {
    let store = fixture.fresh().await;
    for n in 0..EVENTS {
        post_ok(
            &store,
            new_thread("eng", "alice", &format!("m{n}")),
            SCENARIO,
        )
        .await;
    }
    for batch in [TINY, FULL] {
        let report = verify(fixture, &store, batch, |_| async {}).await;
        assert_eq!(
            report,
            valid_chain(EVENTS),
            "{SCENARIO}: batches of {batch}"
        );
    }
    assert_eq!(
        verify_main(&store, SCENARIO).await,
        valid_chain(EVENTS),
        "{SCENARIO}: verify_chain"
    );

    // Every 100th pause, post. Each post completes while the check is paused, and the check
    // stops at the head it read when it started, so the new events neither count nor break it.
    let posted = AtomicU64::new(0);
    let report = verify(fixture, &store, TINY, |checked| {
        let (store, posted) = (&store, &posted);
        async move {
            if checked % (100 * TINY) != 0 {
                return;
            }
            let post = store.post(new_thread("eng", "bob", "between batches"));
            match tokio::time::timeout(POST_BOUND, post).await {
                Ok(Ok(_)) => posted.fetch_add(1, Ordering::SeqCst),
                Ok(Err(e)) => fail(format_args!("{SCENARIO}: post between batches: {e}")),
                Err(_) => fail(format_args!(
                    "{SCENARIO}: a post between batches waited for the paused check"
                )),
            };
        }
    })
    .await;
    let posted = posted.load(Ordering::SeqCst);
    assert_eq!(posted, 3, "{SCENARIO}: posts between batches");
    assert_eq!(report, valid_chain(EVENTS), "{SCENARIO}: check with posts");
    let head = EVENTS + posted;
    assert_eq!(
        verify_main(&store, SCENARIO).await,
        valid_chain(head),
        "{SCENARIO}: the new events chain on"
    );

    // 1,503 is the 5th of a batch of 7 and inside the second batch of 1,000.
    let main = BoardId::main();
    fixture.corrupt_event(&main, 1_503).await;
    expect(fixture, &store, &[TINY, FULL], bad_at(1_503)).await;
    // A gap at the first seq of the second batch of 1,000.
    fixture.delete_event(&main, 1_001).await;
    expect(fixture, &store, &[TINY, FULL], bad_at(1_001)).await;
    // A gap at the first seq of a batch of 7 (708 = 101 x 7 + 1), then at the last (700).
    fixture.delete_event(&main, 708).await;
    expect(fixture, &store, &[TINY, FULL], bad_at(708)).await;
    fixture.delete_event(&main, 700).await;
    expect(fixture, &store, &[TINY, FULL], bad_at(700)).await;
}

/// The edges of batching, at batch sizes 1 and 7: an empty chain, one of exactly a batch and
/// one of a batch and one, then the tail of the chain and a seq no chain has.
pub(crate) async fn chain_edges_verify_at_tiny_batch_sizes<X: Fixture>(fixture: &X) {
    const SIZES: [u64; 2] = [1, TINY];
    let main = BoardId::main();
    for events in [0, TINY] {
        let store = fixture.fresh().await;
        post_events(&store, events).await;
        expect(fixture, &store, &SIZES, valid_chain(events)).await;
    }
    let store = fixture.fresh().await;
    post_events(&store, TINY + 1).await;
    expect(fixture, &store, &SIZES, valid_chain(TINY + 1)).await;

    // An event past the head is the first bad one.
    fixture.copy_event(&main, 2, 9).await;
    expect(fixture, &store, &SIZES, bad_at(9)).await;
    // A head past the last event: every event checks out, the head's seq is bad.
    fixture.delete_event(&main, 9).await;
    fixture.delete_event(&main, 8).await;
    let tail = ChainReport {
        valid: false,
        checked: 7,
        first_bad_seq: Some(8),
    };
    expect(fixture, &store, &SIZES, tail).await;
    // An event at seq 0 comes before genesis: seq 1 is reported bad.
    fixture.copy_event(&main, 1, 0).await;
    expect(fixture, &store, &SIZES, bad_at(1)).await;
}

async fn post_events<S: Store>(store: &S, events: u64) {
    for n in 0..events {
        post_ok(
            store,
            new_thread("eng", "alice", &format!("m{n}")),
            SCENARIO,
        )
        .await;
    }
}

/// Checks main's chain in batches of `batch`, awaiting `between` after each full batch.
async fn verify<X, F, Fut>(fixture: &X, store: &X::Store, batch: u64, between: F) -> ChainReport
where
    X: Fixture,
    F: FnMut(u64) -> Fut,
    Fut: Future<Output = ()>,
{
    ok(
        fixture
            .verify_chain_in_batches(store, &BoardId::main(), batch, between)
            .await,
        format_args!("{SCENARIO}: verify in batches of {batch}"),
    )
}

/// The report a check with `seq` as the first bad event gives.
fn bad_at(seq: u64) -> ChainReport {
    ChainReport {
        valid: false,
        checked: seq,
        first_bad_seq: Some(seq),
    }
}

/// Every batch size in `batches`, and `verify_chain`, give `expected`.
async fn expect<X: Fixture>(fixture: &X, store: &X::Store, batches: &[u64], expected: ChainReport) {
    for &batch in batches {
        let report = verify(fixture, store, batch, |_| async {}).await;
        assert_eq!(report, expected, "{SCENARIO}: batches of {batch}");
    }
    assert_eq!(
        verify_main(store, SCENARIO).await,
        expected,
        "{SCENARIO}: verify_chain"
    );
}
