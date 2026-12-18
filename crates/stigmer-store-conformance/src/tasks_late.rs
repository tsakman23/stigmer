//! A late worker's refused call: it keeps the lease expiry it recorded (committed, and waking
//! waiters like any write) and writes nothing of its own. The race with a takeover claim is
//! `tasks_claims::an_expired_worker_never_beats_the_takeover`.

use std::sync::Arc;
use std::time::Duration;

use stigmer_core::task::{BlockReason, TaskAction, TaskError, TaskState, MAX_EXPIRIES};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{
    IdentityStore, NewNote, SecurityEventKind, Store, StoreError, TaskChange, TaskStore,
};

use crate::fixture::Fixture;
use crate::support::{audit, log_of, ok, yield_times, LONG, YIELDS};
use crate::tasks_support::{
    act_ok, agent, chain_ok, claim_ok, create_one, head_of, kinds_since, reload, spec, DEAD, LEASE,
    NOW,
};

const STALE: Result<(), StoreError> = Err(StoreError::Task(TaskError::StaleClaim));

fn heartbeat(epoch: u64) -> TaskChange {
    TaskChange::plain(TaskAction::Heartbeat {
        epoch,
        lease_ms: LEASE,
    })
}

/// A heartbeat past lease and grace, with nobody claiming meanwhile, is refused as stale and
/// leaves the task expired: ready with the expiry counted and `task.expired` recorded, or on
/// the third expiry blocked (`task.blocked`, expired too often). The same late call again
/// records nothing more.
pub(crate) async fn a_refused_late_call_keeps_the_expiry<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_refused_late_call_keeps_the_expiry";
    let main = BoardId::main();
    let w = agent("w");
    let task = create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let mut now = NOW;
    for round in 1..=MAX_EXPIRIES {
        let held = claim_ok(&store, &main, &w, now, SCENARIO).await;
        assert_eq!(held.id, task.id, "{SCENARIO}: round {round}");
        now += DEAD;
        let head = head_of(&store, &main, SCENARIO).await;
        let expected = if round < MAX_EXPIRIES {
            EventKind::TaskExpired
        } else {
            EventKind::TaskBlocked
        };
        for call in ["first", "second"] {
            let got = store
                .act(&main, &held.id, &w, heartbeat(held.claim_epoch), now)
                .await;
            assert_eq!(
                got.map(drop),
                STALE,
                "{SCENARIO}: round {round}, {call} call"
            );
            assert_eq!(
                kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
                [expected],
                "{SCENARIO}: round {round}, after the {call} call: the expiry, once"
            );
        }
        let after = reload(&store, &main, &task, SCENARIO).await;
        assert_eq!(after.expiries, round, "{SCENARIO}: round {round}");
        if round < MAX_EXPIRIES {
            assert_eq!(after.state, TaskState::Ready, "{SCENARIO}: round {round}");
        } else {
            assert_eq!(
                (after.state, after.block_reason),
                (TaskState::Blocked, Some(BlockReason::ExpiredTooOften)),
                "{SCENARIO}: the third expiry blocks"
            );
        }
    }
    chain_ok(&store, &main, SCENARIO).await;
}

/// A late complete with a note and an audit row is refused: only the expiry is recorded, no
/// reply and no audit row.
pub(crate) async fn a_refused_late_call_writes_nothing_of_its_own<S>(store: S)
where
    S: TaskStore + IdentityStore,
{
    const SCENARIO: &str = "a_refused_late_call_writes_nothing_of_its_own";
    let main = BoardId::main();
    let w = agent("w");
    let task = create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let held = claim_ok(&store, &main, &w, NOW, SCENARIO).await;
    let rows = log_of(&store, SCENARIO).await.len();
    let head = head_of(&store, &main, SCENARIO).await;
    let change = TaskChange {
        action: TaskAction::Complete {
            epoch: held.claim_epoch,
        },
        note: Some(ok(NewNote::new("done".into(), vec![]), SCENARIO)),
        audit: Some(audit(SecurityEventKind::TaskReassigned, Some(&main), NOW)),
    };
    let got = store.act(&main, &held.id, &w, change, NOW + DEAD).await;
    assert_eq!(got.map(drop), STALE, "{SCENARIO}");
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [EventKind::TaskExpired],
        "{SCENARIO}: only the expiry"
    );
    let thread = ok(store.read_thread(&main, &task.id).await, SCENARIO);
    assert!(thread.replies.is_empty(), "{SCENARIO}: no note");
    assert_eq!(
        log_of(&store, SCENARIO).await.len(),
        rows,
        "{SCENARIO}: no audit row"
    );
}

/// Across two handles, as two servers: the expiry a refused late call keeps wakes a wait on the
/// other handle, in every interleaving; a refused call that expires nothing (a live lease,
/// another epoch) records nothing and wakes nobody.
pub(crate) async fn a_refused_late_call_wakes_waiters_only_with_an_expiry<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "a_refused_late_call_wakes_waiters_only_with_an_expiry";
    let a = Arc::new(fixture.fresh().await);
    let b = Arc::new(fixture.second_handle(&a).await);
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    let wait = |head: Option<stigmer_core::Cursor>, timeout: Duration| {
        let (a, main) = (Arc::clone(&a), main.clone());
        tokio::spawn(async move { a.wait_past(&main, head.as_ref(), timeout).await })
    };
    for yields in 0..=YIELDS {
        let round = format!("{SCENARIO} ({yields} yields)");
        let task = create_one(&*b, &main, &lead, spec("eng", "x"), SCENARIO).await;
        let held = claim_ok(&*b, &main, &w, NOW, SCENARIO).await;
        assert_eq!(held.id, task.id, "{round}");
        let head = head_of(&*b, &main, SCENARIO).await;
        let waiter = wait(head, LONG);
        yield_times(yields).await;
        let got = b
            .act(&main, &held.id, &w, heartbeat(held.claim_epoch), NOW + DEAD)
            .await;
        assert_eq!(got.map(drop), STALE, "{round}");
        let woke = ok(waiter.await, format_args!("{round}: waiter"));
        assert_eq!(woke, Ok(true), "{round}: the kept expiry wakes the wait");
        act_ok(
            &*b,
            &main,
            &task,
            &lead,
            TaskAction::Cancel,
            NOW + DEAD,
            SCENARIO,
        )
        .await;
    }
    // A live lease: a call with an old epoch is refused before any expiry. The rounds overlap,
    // as nothing is written: each waiter sees its own call and the later ones.
    create_one(&*b, &main, &lead, spec("eng", "live"), SCENARIO).await;
    let live = claim_ok(&*b, &main, &w, NOW, SCENARIO).await;
    let head = head_of(&*b, &main, SCENARIO).await;
    let mut waiters = Vec::new();
    for yields in 0..=YIELDS {
        let waiter = wait(head.clone(), Duration::from_millis(300));
        yield_times(yields).await;
        let got = b
            .act(
                &main,
                &live.id,
                &w,
                heartbeat(live.claim_epoch + 1),
                NOW + 1,
            )
            .await;
        assert_eq!(got.map(drop), STALE, "{SCENARIO}: live ({yields} yields)");
        waiters.push((yields, waiter));
    }
    for (yields, waiter) in waiters {
        let woke = ok(waiter.await, format_args!("{SCENARIO}: waiter"));
        assert_eq!(
            woke,
            Ok(false),
            "{SCENARIO}: nothing recorded ({yields} yields)"
        );
    }
    assert_eq!(
        head_of(&*b, &main, SCENARIO).await,
        head,
        "{SCENARIO}: no event"
    );
    assert_eq!(
        reload(&*b, &main, &live, SCENARIO).await,
        live,
        "{SCENARIO}: the live claim is untouched"
    );
}
