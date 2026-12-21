//! Claims: one winner, leases that run out, and the races between them.

use std::sync::Arc;

use stigmer_core::task::{BlockReason, Task, TaskAction, TaskError, TaskState, MAX_EXPIRIES};
use stigmer_core::{BoardId, EventKind, PrincipalKind, Role};
use stigmer_store::{IdentityStore, StoreError, TaskFilter, TaskStore};

use crate::fixture::Fixture;
use crate::support::{fail, member_removed, mode_enabled, ok, principal, spawn_across};
use crate::support::{yield_times, YIELDS};
use crate::tasks_support::{
    act_ok, agent, bridge, chain_ok, claim_ok, create_one, head_of, kinds_since, reload, spec,
    DEAD, LEASE, NOW,
};

/// Sixteen claimers over four handles race for one ready task, twenty times over: exactly one wins
/// each round and the log holds exactly one `task.claimed` for it.
pub(crate) async fn many_claimers_one_winner<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "many_claimers_one_winner";
    const CLAIMERS: usize = 16;
    let first = fixture.fresh().await;
    let mut handles = vec![];
    for _ in 0..3 {
        handles.push(Arc::new(fixture.second_handle(&first).await));
    }
    handles.push(Arc::new(first));
    let main = BoardId::main();
    let lead = agent("lead");
    for round in 0..20 {
        let task = create_one(&*handles[0], &main, &lead, spec("eng", "one"), SCENARIO).await;
        let head = head_of(&*handles[0], &main, SCENARIO).await;
        let results = spawn_across(&handles, CLAIMERS, SCENARIO, |store, i| {
            let main = main.clone();
            async move {
                let me = agent(&format!("w{i}"));
                store
                    .claim_next(&main, &me, &TaskFilter::default(), LEASE, NOW, None)
                    .await
            }
        })
        .await;
        // A loser gets a clean Ok(None): any error (a backend "changed underneath", a deadlock,
        // a duplicate sequence) is a failure, not a lost race.
        let mut winners: Vec<Task> = Vec::new();
        for (i, result) in results.into_iter().enumerate() {
            match result {
                Ok(Some(task)) => winners.push(task),
                Ok(None) => {}
                Err(e) => fail(format_args!(
                    "{SCENARIO}: round {round}: claimer {i} got {e:?}, not a clean Ok(None)"
                )),
            }
        }
        assert_eq!(winners.len(), 1, "{SCENARIO}: round {round}: one winner");
        let winner = &winners[0];
        assert_eq!(
            (&winner.id, winner.claim_epoch),
            (&task.id, 1),
            "{SCENARIO}"
        );
        assert_eq!(
            kinds_since(&*handles[1], &main, head.as_ref(), SCENARIO).await,
            [EventKind::TaskClaimed],
            "{SCENARIO}: round {round}: one claim event"
        );
        let holder = agent(winner.claimed_by.as_ref().map_or("?", |p| p.as_str()));
        let done = TaskAction::Complete { epoch: 1 };
        act_ok(
            &*handles[0],
            &main,
            winner,
            &holder,
            done,
            NOW + 1,
            SCENARIO,
        )
        .await;
    }
    chain_ok(&*handles[1], &main, SCENARIO).await;
}

/// A worker whose lease ran out acts while another worker takes the task over, in every order:
/// the old worker never holds the task again (stale), and the new claim stands. Run for a new
/// worker with another name and for the same name (a restarted worker), so only the epoch tells
/// the two claims apart.
pub(crate) async fn an_expired_worker_never_beats_the_takeover<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "an_expired_worker_never_beats_the_takeover";
    let store = Arc::new(fixture.fresh().await);
    let main = BoardId::main();
    let lead = agent("lead");
    let actions: [fn(u64) -> TaskAction; 5] = [
        |epoch| TaskAction::Heartbeat {
            epoch,
            lease_ms: LEASE,
        },
        |epoch| TaskAction::Complete { epoch },
        |epoch| TaskAction::Fail { epoch },
        |epoch| TaskAction::Block {
            epoch,
            reason: BlockReason::NeedsInput,
        },
        |epoch| TaskAction::Release { epoch },
    ];
    for new_name in ["new", "old"] {
        for (a, action) in actions.iter().enumerate() {
            for yields in 0..=YIELDS {
                let round = format!("{SCENARIO} ({new_name}, action {a}, {yields} yields)");
                let old = agent("old");
                let new = agent(new_name);
                let task = create_one(&*store, &main, &lead, spec("eng", "x"), SCENARIO).await;
                let first = claim_ok(&*store, &main, &old, NOW, SCENARIO).await;
                assert_eq!(first.id, task.id, "{round}");
                let late = NOW + DEAD;
                let head = head_of(&*store, &main, SCENARIO).await;
                let stale = {
                    let (store, main, first) = (Arc::clone(&store), main.clone(), first.clone());
                    let change = stigmer_store::TaskChange::plain(action(1));
                    tokio::spawn(
                        async move { store.act(&main, &first.id, &old, change, late).await },
                    )
                };
                yield_times(yields).await;
                let taken = claim_ok(&*store, &main, &new, late, SCENARIO).await;
                let stale = ok(stale.await, format_args!("{round}: task"));
                match stale {
                    Err(StoreError::Task(TaskError::StaleClaim)) => {}
                    // Only a release may answer success: it was done before the takeover and
                    // the task was ready, as the worker asked (ADR 0023, retries).
                    Ok(t) if a == 4 && t.state == TaskState::Ready => {}
                    // Anything else, a backend error included, is not a clean refusal.
                    other => fail(format_args!(
                        "{round}: old worker got {other:?}, not a clean StaleClaim"
                    )),
                }
                assert_eq!((&taken.id, taken.claim_epoch), (&task.id, 2), "{round}");
                let now = reload(&*store, &main, &task, SCENARIO).await;
                assert_eq!(
                    now.state,
                    TaskState::Claimed,
                    "{round}: the new claim stands"
                );
                assert_eq!((now.claim_epoch, now.expiries), (2, 1), "{round}");
                assert_eq!(now.claimed_by.as_ref(), Some(&new.principal), "{round}");
                assert_eq!(
                    kinds_since(&*store, &main, head.as_ref(), SCENARIO).await,
                    [EventKind::TaskExpired, EventKind::TaskClaimed],
                    "{round}"
                );
                let done = TaskAction::Complete { epoch: 2 };
                act_ok(&*store, &main, &now, &new, done, late + 1, SCENARIO).await;
            }
        }
    }
}

/// `claim_next` first records the expiry of an overdue claim (counted), then claims, in one
/// transaction; the third expiry blocks the task for a person instead.
pub(crate) async fn claim_next_expires_overdue_claims_first<S: TaskStore>(store: S) {
    const SCENARIO: &str = "claim_next_expires_overdue_claims_first";
    let main = BoardId::main();
    let task = create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let mut now = NOW;
    for round in 1..MAX_EXPIRIES {
        claim_ok(&store, &main, &agent("w"), now, SCENARIO).await;
        now += DEAD;
        let head = head_of(&store, &main, SCENARIO).await;
        let again = claim_ok(&store, &main, &agent("w2"), now, SCENARIO).await;
        assert_eq!(
            (again.expiries, again.claim_epoch),
            (round, u64::from(round) * 2),
            "{SCENARIO}"
        );
        assert_eq!(
            kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
            [EventKind::TaskExpired, EventKind::TaskClaimed],
            "{SCENARIO}: round {round}"
        );
        let release = TaskAction::Release {
            epoch: again.claim_epoch,
        };
        act_ok(&store, &main, &again, &agent("w2"), release, now, SCENARIO).await;
    }
    claim_ok(&store, &main, &agent("w"), now, SCENARIO).await;
    let head = head_of(&store, &main, SCENARIO).await;
    let none = store
        .claim_next(
            &main,
            &agent("w2"),
            &TaskFilter::default(),
            LEASE,
            now + DEAD,
            None,
        )
        .await;
    assert_eq!(none, Ok(None), "{SCENARIO}: blocked, nothing to claim");
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [EventKind::TaskBlocked],
        "{SCENARIO}: the third expiry blocks"
    );
    let blocked = reload(&store, &main, &task, SCENARIO).await;
    assert_eq!(blocked.state, TaskState::Blocked, "{SCENARIO}");
    assert_eq!(
        blocked.block_reason,
        Some(BlockReason::ExpiredTooOften),
        "{SCENARIO}"
    );
    assert_eq!(blocked.expiries, MAX_EXPIRIES, "{SCENARIO}");
    let events = crate::tasks_support::events_since(&store, &main, head.as_ref(), SCENARIO).await;
    assert_eq!(
        events[0].actor,
        principal("w"),
        "{SCENARIO}: an expiry names the holder"
    );
}

/// The sweep expires overdue claims on live boards only, and nothing inside the grace.
pub(crate) async fn expire_overdue_sweeps_live_boards<S: TaskStore + IdentityStore>(store: S) {
    const SCENARIO: &str = "expire_overdue_sweeps_live_boards";
    let main = BoardId::main();
    let old = crate::support::board("old");
    ok(
        store
            .create_board(&old, None, crate::support::board_created(&old, NOW))
            .await,
        SCENARIO,
    );
    let a = create_one(&store, &main, &agent("lead"), spec("eng", "a"), SCENARIO).await;
    let b = create_one(&store, &old, &agent("lead"), spec("eng", "b"), SCENARIO).await;
    claim_ok(&store, &main, &agent("w"), NOW, SCENARIO).await;
    claim_ok(&store, &old, &agent("w"), NOW, SCENARIO).await;
    ok(
        store
            .archive_board(&old, crate::support::board_archived(&old, NOW))
            .await,
        SCENARIO,
    );
    assert_eq!(
        store.expire_overdue(NOW + DEAD - 1).await,
        Ok(vec![]),
        "{SCENARIO}: in grace"
    );
    assert_eq!(
        store.expire_overdue(NOW + DEAD).await,
        Ok(vec![(main.clone(), a.id.clone())]),
        "{SCENARIO}: main only"
    );
    assert_eq!(
        store.expire_overdue(NOW + DEAD).await,
        Ok(vec![]),
        "{SCENARIO}: once"
    );
    assert_eq!(
        reload(&store, &main, &a, SCENARIO).await.state,
        TaskState::Ready,
        "{SCENARIO}"
    );
    assert_eq!(
        reload(&store, &old, &b, SCENARIO).await.state,
        TaskState::Claimed,
        "{SCENARIO}"
    );
}

/// A bridge never claims; a task for a named assignee is claimed only by them.
pub(crate) async fn bridges_and_other_principals_cannot_claim<S: TaskStore>(store: S) {
    const SCENARIO: &str = "bridges_and_other_principals_cannot_claim";
    let main = BoardId::main();
    let mut for_bob = spec("eng", "for bob");
    for_bob.assignee = Some(principal("bob"));
    let task = create_one(&store, &main, &agent("lead"), for_bob, SCENARIO).await;
    assert_eq!(
        store
            .claim_next(
                &main,
                &agent("carol"),
                &TaskFilter::default(),
                LEASE,
                NOW,
                None
            )
            .await,
        Ok(None),
        "{SCENARIO}: not for carol"
    );
    let as_carol = TaskAction::Claim { lease_ms: LEASE };
    let change = stigmer_store::TaskChange::plain(as_carol);
    assert_eq!(
        store
            .act(&main, &task.id, &agent("carol"), change, NOW)
            .await,
        Err(StoreError::Task(TaskError::NotAllowed)),
        "{SCENARIO}: carol by id"
    );
    let mut for_anyone = spec("eng", "anyone");
    for_anyone.assignee = None;
    create_one(&store, &main, &agent("lead"), for_anyone, SCENARIO).await;
    assert_eq!(
        store
            .claim_next(
                &main,
                &bridge("relay"),
                &TaskFilter::default(),
                LEASE,
                NOW,
                None
            )
            .await,
        Err(StoreError::Task(TaskError::BridgeCannotClaim)),
        "{SCENARIO}: a bridge"
    );
    let bob = claim_ok(&store, &main, &agent("bob"), NOW, SCENARIO).await;
    assert_eq!(
        bob.id, task.id,
        "{SCENARIO}: bob gets his task first (oldest)"
    );
}

/// Network mode: an assignee must be a current member who may claim. A removed member's claim
/// is not ended by the removal; it runs out (P5).
pub(crate) async fn assignees_must_be_members_and_removed_members_claims_expire<
    S: TaskStore + IdentityStore,
>(
    store: S,
) {
    const SCENARIO: &str = "assignees_must_be_members_and_removed_members_claims_expire";
    let main = BoardId::main();
    let lead = agent("lead");
    let for_whom = |who: &str| {
        let mut s = spec("eng", "x");
        s.assignee = Some(principal(who));
        s
    };
    // Local mode has no members: any name may be named.
    create_one(&store, &main, &lead, for_whom("ghost"), SCENARIO).await;
    ok(store.enable_network_mode(mode_enabled(NOW)).await, SCENARIO);
    for (name, kind, role) in [
        ("bob", PrincipalKind::Agent, Role::Member),
        ("relay", PrincipalKind::Bridge, Role::Member),
        ("pipe", PrincipalKind::Agent, Role::Bridge),
    ] {
        ok(
            store
                .add_member(&main, &principal(name), kind, role, NOW)
                .await,
            SCENARIO,
        );
    }
    let head = head_of(&store, &main, SCENARIO).await;
    for who in ["ghost", "relay", "pipe"] {
        assert_eq!(
            store
                .create_tasks(&main, &lead, vec![for_whom(who)], None, NOW)
                .await,
            Err(StoreError::Task(TaskError::BadAssignee)),
            "{SCENARIO}: {who}"
        );
    }
    assert_eq!(
        head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}: nothing written"
    );
    let task = create_one(&store, &main, &lead, for_whom("bob"), SCENARIO).await;
    let reassign = |who: &str| TaskAction::Assign {
        to: Some(principal(who)),
    };
    let change = stigmer_store::TaskChange::plain(reassign("relay"));
    assert_eq!(
        store.act(&main, &task.id, &lead, change, NOW).await,
        Err(StoreError::Task(TaskError::BadAssignee)),
        "{SCENARIO}: reassign to a bridge"
    );
    let bob = agent("bob");
    let held = act_ok(
        &store,
        &main,
        &task,
        &bob,
        TaskAction::Claim { lease_ms: LEASE },
        NOW,
        SCENARIO,
    )
    .await;
    ok(
        store
            .remove_member(&main, &principal("bob"), member_removed(&main, NOW))
            .await,
        SCENARIO,
    );
    assert_eq!(
        reload(&store, &main, &task, SCENARIO).await,
        held,
        "{SCENARIO}: still held"
    );
    assert_eq!(
        store.expire_overdue(NOW + DEAD).await,
        Ok(vec![(main.clone(), task.id.clone())]),
        "{SCENARIO}: the claim runs out"
    );
}
