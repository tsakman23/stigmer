//! A late worker's refused call: it keeps the lease expiry it recorded (committed, and waking
//! waiters like any write) and writes nothing of its own, also when it races a takeover claim.

use std::sync::Arc;

use stigmer_core::task::{BlockReason, TaskAction, TaskError, TaskState, MAX_EXPIRIES};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{
    IdentityStore, NewNote, SecurityEventKind, Store, StoreError, TaskChange, TaskFilter, TaskStore,
};

use crate::fixture::Fixture;
use crate::support::{audit, fail, log_of, mode_enabled, ok, principal, yield_times, LONG, YIELDS};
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

/// The late calls a worker whose lease ran out may make, each refused as stale: the claim's
/// heartbeat, complete, fail and block, and a release with another epoch (a release with its own
/// epoch is answered as done: the task is ready, as asked).
fn late_calls(epoch: u64) -> [TaskAction; 5] {
    [
        TaskAction::Heartbeat {
            epoch,
            lease_ms: LEASE,
        },
        TaskAction::Complete { epoch },
        TaskAction::Fail { epoch },
        TaskAction::Block {
            epoch,
            reason: BlockReason::NeedsInput,
        },
        TaskAction::Release { epoch: epoch + 1 },
    ]
}

/// Each late call, past lease and grace with nobody claiming meanwhile, is refused as stale and
/// leaves the task expired: ready with the expiry counted and `task.expired` recorded, or on
/// the third expiry blocked (`task.blocked`, expired too often). The same late call again
/// records nothing more.
pub(crate) async fn a_refused_late_call_keeps_the_expiry<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_refused_late_call_keeps_the_expiry";
    let main = BoardId::main();
    let w = agent("w");
    for (a, _) in late_calls(1).iter().enumerate() {
        let task = create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
        let mut now = NOW;
        for round in 1..=MAX_EXPIRIES {
            let at = format!("{SCENARIO}: action {a}, round {round}");
            let held = claim_ok(&store, &main, &w, now, SCENARIO).await;
            assert_eq!(held.id, task.id, "{at}");
            now += DEAD;
            let head = head_of(&store, &main, SCENARIO).await;
            let expected = if round < MAX_EXPIRIES {
                EventKind::TaskExpired
            } else {
                EventKind::TaskBlocked
            };
            for call in ["first", "second"] {
                let action = late_calls(held.claim_epoch)[a].clone();
                let got = store
                    .act(&main, &held.id, &w, TaskChange::plain(action), now)
                    .await;
                assert_eq!(got.map(drop), STALE, "{at}, {call} call");
                assert_eq!(
                    kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
                    [expected],
                    "{at}, after the {call} call: the expiry, once"
                );
            }
            let after = reload(&store, &main, &task, SCENARIO).await;
            assert_eq!(after.expiries, round, "{at}");
            if round < MAX_EXPIRIES {
                assert_eq!(after.state, TaskState::Ready, "{at}");
            } else {
                assert_eq!(
                    (after.state, after.block_reason),
                    (TaskState::Blocked, Some(BlockReason::ExpiredTooOften)),
                    "{at}: the third expiry blocks"
                );
            }
        }
    }
    chain_ok(&store, &main, SCENARIO).await;
}

/// A late complete with a note and an audit row is refused: only the expiry is recorded, no
/// reply and no audit row. The same for a refusal other than a stale claim: a reassignment, made
/// after the lease ran out, to someone who is not a member (network mode).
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

    ok(store.enable_network_mode(mode_enabled(NOW)).await, SCENARIO);
    let (kind, role) = (w.kind, w.role);
    let member = store.add_member(&main, &w.principal, kind, role, NOW);
    ok(member.await, SCENARIO);
    let held = claim_ok(&store, &main, &w, NOW + DEAD, SCENARIO).await;
    let rows = log_of(&store, SCENARIO).await.len();
    let head = head_of(&store, &main, SCENARIO).await;
    let change = TaskChange {
        action: TaskAction::Assign {
            to: Some(principal("ghost")),
        },
        note: Some(ok(NewNote::new("for ghost".into(), vec![]), SCENARIO)),
        audit: Some(audit(SecurityEventKind::TaskReassigned, Some(&main), NOW)),
    };
    let lead = agent("lead");
    let got = store
        .act(&main, &held.id, &lead, change, NOW + 2 * DEAD)
        .await;
    assert_eq!(
        got.map(drop),
        Err(StoreError::Task(TaskError::BadAssignee)),
        "{SCENARIO}: assign"
    );
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [EventKind::TaskExpired],
        "{SCENARIO}: assign: only the expiry"
    );
    let after = reload(&store, &main, &held, SCENARIO).await;
    assert_eq!(
        (after.state, after.expiries, after.assignee),
        (TaskState::Ready, held.expiries + 1, None),
        "{SCENARIO}: assign: expired, not reassigned"
    );
    let thread = ok(store.read_thread(&main, &task.id).await, SCENARIO);
    assert!(thread.replies.is_empty(), "{SCENARIO}: assign: no note");
    assert_eq!(
        log_of(&store, SCENARIO).await.len(),
        rows,
        "{SCENARIO}: assign: no audit row"
    );
}

/// Across two handles, as two servers: the expiry a refused late call keeps wakes a wait on the
/// other handle, in every interleaving; a refused call that expires nothing (a live lease,
/// another epoch) records nothing, so it wakes nobody.
pub(crate) async fn a_refused_late_call_wakes_waiters_only_with_an_expiry<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "a_refused_late_call_wakes_waiters_only_with_an_expiry";
    let a = Arc::new(fixture.fresh().await);
    let b = Arc::new(fixture.second_handle(&a).await);
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    let wait = |head: Option<stigmer_core::Cursor>| {
        let (a, main) = (Arc::clone(&a), main.clone());
        tokio::spawn(async move { a.wait_past(&main, head.as_ref(), LONG).await })
    };
    for yields in 0..=YIELDS {
        let round = format!("{SCENARIO} ({yields} yields)");
        let task = create_one(&*b, &main, &lead, spec("eng", "x"), SCENARIO).await;
        let held = claim_ok(&*b, &main, &w, NOW, SCENARIO).await;
        assert_eq!(held.id, task.id, "{round}");
        let head = head_of(&*b, &main, SCENARIO).await;
        let waiter = wait(head);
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
    // A live lease: a call with another epoch is refused before any expiry. A wait wakes only
    // when the board head moves past its cursor (ADR 0005), and a write wakes nobody without a
    // new event, so an unchanged head after each call is what "wakes nobody" means: checked
    // directly, with no timeout to wait out.
    create_one(&*b, &main, &lead, spec("eng", "live"), SCENARIO).await;
    let live = claim_ok(&*b, &main, &w, NOW, SCENARIO).await;
    let head = head_of(&*b, &main, SCENARIO).await;
    for (i, action) in late_calls(live.claim_epoch + 1).into_iter().enumerate() {
        let got = b
            .act(&main, &live.id, &w, TaskChange::plain(action), NOW + 1)
            .await;
        assert_eq!(got.map(drop), STALE, "{SCENARIO}: live, action {i}");
        assert_eq!(
            head_of(&*b, &main, SCENARIO).await,
            head,
            "{SCENARIO}: live, action {i}: no event, so no wake"
        );
        let past = a.wait_past(&main, head.as_ref(), std::time::Duration::ZERO);
        assert_eq!(past.await, Ok(false), "{SCENARIO}: live, action {i}");
    }
    assert_eq!(
        reload(&*b, &main, &live, SCENARIO).await,
        live,
        "{SCENARIO}: the live claim is untouched"
    );
}

/// A late call races a takeover claim by another worker, every number of yields, each side
/// started first, and once more with the claim sent only after the refusal answered: the late
/// call is refused as stale, and by the time it answers the expiry is in place (its own,
/// committed, or the claim's); exactly one `task.expired` and one `task.claimed` are recorded
/// and the new claim stands. When the two overlap the outcome is the same whichever side
/// records the expiry, so only the last order can tell a kept expiry from a rolled-back one.
pub(crate) async fn a_late_call_and_a_takeover_record_one_expiry<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "a_late_call_and_a_takeover_record_one_expiry";
    let store = Arc::new(fixture.fresh().await);
    let main = BoardId::main();
    let (lead, old, new) = (agent("lead"), agent("old"), agent("new"));
    for order in [
        "late call first",
        "takeover first",
        "takeover after the answer",
    ] {
        for yields in 0..=YIELDS {
            let round = format!("{SCENARIO} ({order}, {yields} yields)");
            let task = create_one(&*store, &main, &lead, spec("eng", "x"), SCENARIO).await;
            let held = claim_ok(&*store, &main, &old, NOW, SCENARIO).await;
            assert_eq!(held.id, task.id, "{round}");
            let head = head_of(&*store, &main, SCENARIO).await;
            let late = NOW + DEAD;
            let late_call = {
                let (store, main, old, id) = (
                    Arc::clone(&store),
                    main.clone(),
                    old.clone(),
                    held.id.clone(),
                );
                let change = heartbeat(held.claim_epoch);
                async move {
                    let got = store.act(&main, &id, &old, change, late).await;
                    (got, store.get_task(&main, &id).await)
                }
            };
            let takeover = {
                let (store, main, new) = (Arc::clone(&store), main.clone(), new.clone());
                async move {
                    let any = TaskFilter::default();
                    store.claim_next(&main, &new, &any, LEASE, late, None).await
                }
            };
            let ((got, seen), taken) = match order {
                "late call first" => {
                    let late_call = tokio::spawn(late_call);
                    yield_times(yields).await;
                    let taken = takeover.await;
                    (
                        ok(late_call.await, format_args!("{round}: late call")),
                        taken,
                    )
                }
                "takeover first" => {
                    let takeover = tokio::spawn(takeover);
                    yield_times(yields).await;
                    let answered = late_call.await;
                    (
                        answered,
                        ok(takeover.await, format_args!("{round}: takeover")),
                    )
                }
                _ => {
                    let answered = late_call.await;
                    (answered, takeover.await)
                }
            };
            assert_eq!(got.map(drop), STALE, "{round}: the late call");
            let seen = ok(seen, format_args!("{round}: get_task"));
            assert_eq!(
                seen.expiries, 1,
                "{round}: expired when the refusal answers"
            );
            assert_ne!(
                (seen.state, seen.claim_epoch),
                (TaskState::Claimed, held.claim_epoch),
                "{round}: the late worker does not hold the task"
            );
            let taken = ok(taken, format_args!("{round}: takeover"))
                .unwrap_or_else(|| fail(format_args!("{round}: the takeover claimed nothing")));
            assert_eq!(
                (&taken.id, taken.claim_epoch, taken.expiries),
                (&task.id, held.claim_epoch + 1, 1),
                "{round}"
            );
            assert_eq!(
                reload(&*store, &main, &task, SCENARIO).await,
                taken,
                "{round}: the new claim stands"
            );
            assert_eq!(
                kinds_since(&*store, &main, head.as_ref(), SCENARIO).await,
                [EventKind::TaskExpired, EventKind::TaskClaimed],
                "{round}: one expiry, one claim"
            );
            let done = TaskAction::Complete {
                epoch: taken.claim_epoch,
            };
            act_ok(&*store, &main, &taken, &new, done, late + 1, SCENARIO).await;
        }
    }
}
