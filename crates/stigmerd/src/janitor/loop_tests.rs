//! The loop the sweeps run in: its timing, what it does after a failure, that it never overlaps
//! itself and that shutdown ends it, on paused time moved by hand (never a sleep).

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use stigmer_core::task::TaskState;
use stigmer_core::BoardId;
use stigmer_store::{SecurityEventKind, Store};
use stigmer_store_sqlite::SqliteStore;

use super::task_tests::{abandoned, audit, break_task, claim, reload, BOUND, DEAD, NOW};
use super::*;

/// Waits until `reached` holds, bounded in real time: tokio's clock is paused here.
async fn until_real(what: &str, mut reached: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + BOUND;
    while !reached() {
        assert!(
            std::time::Instant::now() < deadline,
            "never reached: {what}"
        );
        tokio::task::yield_now().await;
    }
}

/// Lets every ready task on this (current-thread, paused-time) runtime run until it waits.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_loop_runs_at_once_then_every_period_and_goes_on_after_a_failure() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (stop, shutdown) = watch::channel(false);
    let counted = Arc::clone(&calls);
    let task = tokio::spawn(every(
        Duration::from_secs(7),
        shutdown,
        "planted failure",
        move || {
            let n = counted.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err(StoreError::Backend("planted".into()))
                } else {
                    Ok(())
                }
            }
        },
    ));
    let count = || calls.load(Ordering::SeqCst);
    settle().await;
    assert_eq!(count(), 1, "at once");
    tokio::time::advance(Duration::from_millis(6_999)).await;
    settle().await;
    assert_eq!(count(), 1, "not before the period");
    tokio::time::advance(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(count(), 2, "again after a failure");
    tokio::time::advance(Duration::from_secs(7)).await;
    settle().await;
    assert_eq!(count(), 3);
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_millis(1), task)
        .await
        .expect("the loop stops on shutdown")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_loop_never_overlaps_itself_and_shutdown_ends_a_run_in_progress() {
    let (started, running, most) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (stop, shutdown) = watch::channel(false);
    let work = {
        let (started, running, most, gate) = (
            Arc::clone(&started),
            Arc::clone(&running),
            Arc::clone(&most),
            Arc::clone(&gate),
        );
        move || {
            started.fetch_add(1, Ordering::SeqCst);
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            let (running, gate) = (Arc::clone(&running), Arc::clone(&gate));
            async move {
                gate.acquire().await.unwrap().forget();
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            }
        }
    };
    let task = tokio::spawn(every(Duration::from_secs(5), shutdown, "unused", work));
    settle().await;
    // The first run hangs across three periods: no second run starts beside it.
    tokio::time::advance(Duration::from_secs(15)).await;
    settle().await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
    gate.add_permits(1);
    settle().await;
    assert_eq!(
        started.load(Ordering::SeqCst),
        2,
        "the missed tick runs once it is free"
    );
    assert_eq!(most.load(Ordering::SeqCst), 1, "never two at once");
    // The second run hangs; shutdown ends it without waiting for it.
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_millis(1), task)
        .await
        .expect("shutdown ends a run in progress")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn spawn_sweeps_tasks_at_the_period_it_is_given() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    // Each task sweep reads the clock once; local mode runs no other sweep that would.
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reads);
    let clock: Clock = Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        NOW
    });
    let (_stop, shutdown) = watch::channel(false);
    spawn(
        Mode::Local,
        &store,
        &clock,
        Duration::from_secs(2),
        &shutdown,
    );
    let count = || reads.load(Ordering::SeqCst);
    until_real("the first sweep", || count() == 1).await;
    tokio::time::advance(Duration::from_millis(1_999)).await;
    settle().await;
    assert_eq!(count(), 1, "not before the period");
    tokio::time::advance(Duration::from_millis(1)).await;
    until_real("a sweep after 2 s", || count() == 2).await;
    tokio::time::advance(Duration::from_secs(2)).await;
    until_real("a sweep after 4 s", || count() == 3).await;
}

#[tokio::test(start_paused = true)]
async fn after_a_failed_task_sweep_the_next_one_sweeps_the_healthy_boards() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stigmer.db");
    let store = Arc::new(SqliteStore::open(&path).await.unwrap());
    let (broken, healthy) = (BoardId::new("aaa").unwrap(), BoardId::new("zzz").unwrap());
    for board in [&broken, &healthy] {
        let created = audit(SecurityEventKind::BoardCreated, board);
        store.create_board(board, None, created).await.unwrap();
    }
    let bad = abandoned(&*store, &broken).await;
    break_task(&path, &bad);
    // The healthy board's lease runs out only after the first sweep, which fails on aaa.
    let task = abandoned_at(&store, &healthy, NOW + DEAD).await;
    let now = Arc::new(AtomicI64::new(NOW + DEAD));
    let reads = Arc::new(AtomicUsize::new(0));
    let clock: Clock = {
        let (now, reads) = (Arc::clone(&now), Arc::clone(&reads));
        Arc::new(move || {
            reads.fetch_add(1, Ordering::SeqCst);
            now.load(Ordering::SeqCst)
        })
    };
    let (_stop, shutdown) = watch::channel(false);
    let period = Duration::from_secs(2);
    tokio::spawn(run_tasks(Arc::clone(&store), clock, period, shutdown));
    until_real("the first sweep", || reads.load(Ordering::SeqCst) == 1).await;
    now.store(NOW + 2 * DEAD, Ordering::SeqCst);
    tokio::time::advance(period).await;
    let deadline = std::time::Instant::now() + BOUND;
    while reload(&*store, &healthy, &task).await.state != TaskState::Ready {
        assert!(
            std::time::Instant::now() < deadline,
            "the healthy board was never swept"
        );
        tokio::task::yield_now().await;
    }
    assert!(reads.load(Ordering::SeqCst) >= 2, "swept by a later sweep");
}

/// A new task on `board`, claimed by `w` at `at` and abandoned.
async fn abandoned_at(store: &SqliteStore, board: &BoardId, at: i64) -> stigmer_core::task::Task {
    super::task_tests::create(store, board, "work").await;
    claim(store, board, at).await
}

mod with_postgres {
    use stigmer_store_postgres::testing::{
        backend_pid, database_url, queued_behind, store_with_poll, TestSchema, HOURLY_POLL,
    };

    use super::*;

    /// Shutdown may drop a sweep while it waits for a board's lock. That must not cost the pool a
    /// connection or leave the board locked: it is done more times than the pool has
    /// connections (8), and a sweep afterwards still runs and expires the lease.
    #[tokio::test]
    async fn a_sweep_dropped_while_it_waits_for_a_board_lock_leaves_the_store_usable() {
        let test = "a_sweep_dropped_while_it_waits_for_a_board_lock_leaves_the_store_usable";
        let Some(url) = database_url(test).unwrap() else {
            return;
        };
        let schema = TestSchema::create(&url).await.unwrap();
        let store = Arc::new(store_with_poll(&schema, HOURLY_POLL).await.unwrap());
        let main = BoardId::main();
        let task = abandoned(&*store, &main).await;
        let holder = schema.client().await.unwrap();
        let pid = backend_pid(&holder).await.unwrap();
        for _ in 0..schema.options().max_connections + 1 {
            holder
                .batch_execute("BEGIN; SELECT 1 FROM boards WHERE id = 'main' FOR UPDATE")
                .await
                .unwrap();
            let sweep = tokio::spawn({
                let store = Arc::clone(&store);
                async move { sweep_tasks(&*store, NOW + DEAD).await }
            });
            let queued = tokio::time::timeout(BOUND, async {
                while queued_behind(&holder, pid).await.unwrap() == 0 {
                    tokio::task::yield_now().await;
                }
            });
            queued.await.expect("the sweep waits for the board lock");
            sweep.abort();
            assert!(sweep.await.unwrap_err().is_cancelled());
            holder.batch_execute("ROLLBACK").await.unwrap();
        }
        assert_eq!(
            reload(&*store, &main, &task).await.state,
            TaskState::Claimed
        );
        tokio::time::timeout(BOUND, sweep_tasks(&*store, NOW + DEAD))
            .await
            .expect("the pool still serves a sweep")
            .unwrap();
        assert_eq!(reload(&*store, &main, &task).await.state, TaskState::Ready);
    }
}
