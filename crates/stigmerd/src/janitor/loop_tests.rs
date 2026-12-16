//! The loop the sweeps run in: its timing, what it does after a failure, that it never overlaps
//! itself and that shutdown ends it, on paused time moved by hand (never a sleep).

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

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
