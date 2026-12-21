//! Tasks and the board: archived boards, the event log, the chain and waits.

use std::sync::Arc;

use stigmer_core::task::{BlockReason, TaskAction, TaskState};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{ConflictKind, StoreError, TaskChange, TaskFilter, TaskStore};

use crate::support::{
    board, board_archived, board_created, ok, valid_chain, yield_times, LONG, YIELDS,
};
use crate::tasks_support::{
    act_ok, after, agent, claim_ok, create_one, events_since, head_of, human, reload, spec, DEAD,
    LEASE, NOW,
};

/// Every task write on an archived board is refused (P4), checked first; reads keep working.
pub(crate) async fn an_archived_board_refuses_task_writes<S: TaskStore>(store: S) {
    const SCENARIO: &str = "an_archived_board_refuses_task_writes";
    let old = board("old");
    ok(
        store
            .create_board(&old, None, board_created(&old, NOW))
            .await,
        SCENARIO,
    );
    let (lead, w) = (agent("lead"), agent("w"));
    let waiting_on = create_one(&store, &old, &lead, spec("eng", "x"), SCENARIO).await;
    create_one(&store, &old, &lead, after("y", &[&waiting_on]), SCENARIO).await;
    let held = claim_ok(&store, &old, &w, NOW, SCENARIO).await;
    ok(
        store.archive_board(&old, board_archived(&old, NOW)).await,
        SCENARIO,
    );
    let head = head_of(&store, &old, SCENARIO).await;
    let archived = Err::<(), _>(StoreError::Conflict(ConflictKind::BoardArchived));
    let create = store
        .create_tasks(&old, &lead, vec![spec("eng", "z")], None, NOW)
        .await;
    assert_eq!(create.map(drop), archived, "{SCENARIO}: create");
    let claim = store
        .claim_next(&old, &w, &TaskFilter::default(), LEASE, NOW + DEAD, None)
        .await;
    assert_eq!(
        claim.map(drop),
        archived,
        "{SCENARIO}: claim, even with an overdue lease"
    );
    let actions = [
        TaskAction::Heartbeat {
            epoch: 1,
            lease_ms: LEASE,
        },
        TaskAction::Complete { epoch: 1 },
        TaskAction::Fail { epoch: 1 },
        TaskAction::Release { epoch: 1 },
        TaskAction::Block {
            epoch: 1,
            reason: BlockReason::NeedsInput,
        },
        TaskAction::Cancel,
        TaskAction::Assign { to: None },
    ];
    for action in actions {
        let got = store
            .act(&old, &held.id, &w, TaskChange::plain(action.clone()), NOW)
            .await;
        assert_eq!(got.map(drop), archived, "{SCENARIO}: {action:?}");
    }
    assert_eq!(
        head_of(&store, &old, SCENARIO).await,
        head,
        "{SCENARIO}: nothing written"
    );
    assert_eq!(
        reload(&store, &old, &held, SCENARIO).await,
        held,
        "{SCENARIO}: get works"
    );
    let all = TaskFilter {
        limit: 10,
        ..TaskFilter::default()
    };
    assert_eq!(
        ok(store.list_tasks(&old, &all).await, SCENARIO).len(),
        2,
        "{SCENARIO}: list works"
    );
}

/// One life of a task, event by event: each names the task's brief and channel and the actor;
/// a heartbeat and a replay record nothing; the chain still verifies.
pub(crate) async fn each_action_records_its_event_and_the_chain_holds<S: TaskStore>(store: S) {
    const SCENARIO: &str = "each_action_records_its_event_and_the_chain_holds";
    let main = BoardId::main();
    let (lead, w, ann) = (agent("lead"), agent("w"), human("ann"));
    let task = create_one(&store, &main, &lead, spec("eng/ops", "x"), SCENARIO).await;
    let steps: Vec<(TaskAction, &stigmer_core::task::Actor, Vec<EventKind>)> = vec![
        (
            TaskAction::Assign {
                to: Some(w.principal.clone()),
            },
            &lead,
            vec![EventKind::TaskAssigned],
        ),
        (
            TaskAction::Claim { lease_ms: LEASE },
            &w,
            vec![EventKind::TaskClaimed],
        ),
        (
            TaskAction::Heartbeat {
                epoch: 1,
                lease_ms: LEASE,
            },
            &w,
            vec![],
        ),
        (
            TaskAction::Block {
                epoch: 1,
                reason: BlockReason::AwaitingApproval,
            },
            &w,
            vec![EventKind::TaskBlocked],
        ),
        (
            TaskAction::Unblock {
                dependencies: vec![],
            },
            &ann,
            vec![EventKind::TaskUnblocked],
        ),
        (
            TaskAction::Claim { lease_ms: LEASE },
            &w,
            vec![EventKind::TaskClaimed],
        ),
        (
            TaskAction::Release { epoch: 2 },
            &w,
            vec![EventKind::TaskReleased],
        ),
        (TaskAction::Release { epoch: 2 }, &w, vec![]),
        (
            TaskAction::Claim { lease_ms: LEASE },
            &w,
            vec![EventKind::TaskClaimed],
        ),
        (
            TaskAction::Fail { epoch: 3 },
            &w,
            vec![EventKind::TaskFailed],
        ),
        (TaskAction::Fail { epoch: 3 }, &w, vec![]),
    ];
    let mut revision = task.revision;
    for (n, (action, by, expected)) in steps.into_iter().enumerate() {
        let head = head_of(&store, &main, SCENARIO).await;
        let current = reload(&store, &main, &task, SCENARIO).await;
        let after_act = act_ok(
            &store,
            &main,
            &current,
            by,
            action.clone(),
            NOW + n as i64,
            SCENARIO,
        )
        .await;
        let events = events_since(&store, &main, head.as_ref(), SCENARIO).await;
        let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, expected, "{SCENARIO}: step {n} {action:?}");
        for e in &events {
            assert_eq!(
                (&e.message_id, &e.thread_id, &e.channel),
                (&task.id, &task.id, &task.channel),
                "{SCENARIO}"
            );
            assert_eq!(
                (&e.actor, e.at_ms),
                (&by.principal, NOW + n as i64),
                "{SCENARIO}: step {n}"
            );
        }
        assert!(
            after_act.revision >= revision,
            "{SCENARIO}: revision never falls"
        );
        revision = after_act.revision;
    }
    assert_eq!(
        reload(&store, &main, &task, SCENARIO).await.state,
        TaskState::Failed,
        "{SCENARIO}"
    );
    let head = ok(store.head(&main).await, SCENARIO).map(|c| ok(c.seq(), SCENARIO));
    let checked = head.unwrap_or(0);
    assert_eq!(
        store.verify_chain(&main).await,
        Ok(valid_chain(checked)),
        "{SCENARIO}"
    );
}

/// A waiter on the head wakes for every task event, in every interleaving.
pub(crate) async fn waits_wake_on_task_events<S: TaskStore>(store: S) {
    const SCENARIO: &str = "waits_wake_on_task_events";
    let store = Arc::new(store);
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    for yields in 0..=YIELDS {
        // Created; claimed; released; claimed again; expired by the sweep: each must wake.
        let mut current: Option<stigmer_core::task::Task> = None;
        for step in 0..5 {
            let head = head_of(&*store, &main, SCENARIO).await;
            let waiter = {
                let (store, main, head) = (Arc::clone(&store), main.clone(), head.clone());
                tokio::spawn(async move { store.wait_past(&main, head.as_ref(), LONG).await })
            };
            yield_times(yields).await;
            current = Some(match (step, current) {
                (0, _) => create_one(&*store, &main, &lead, spec("eng", "x"), SCENARIO).await,
                (1 | 3, _) => claim_ok(&*store, &main, &w, NOW, SCENARIO).await,
                (2, Some(held)) => {
                    let release = TaskAction::Release {
                        epoch: held.claim_epoch,
                    };
                    act_ok(&*store, &main, &held, &w, release, NOW, SCENARIO).await
                }
                (_, Some(held)) => {
                    let expired = ok(store.expire_overdue(NOW + DEAD).await, SCENARIO);
                    assert_eq!(expired, vec![(main.clone(), held.id.clone())], "{SCENARIO}");
                    reload(&*store, &main, &held, SCENARIO).await
                }
                (_, None) => crate::support::fail("no task yet"),
            });
            let woke = ok(waiter.await, format_args!("{SCENARIO}: waiter"));
            assert_eq!(woke, Ok(true), "{SCENARIO}: step {step}, {yields} yields");
        }
        if let Some(task) = current {
            act_ok(
                &*store,
                &main,
                &task,
                &lead,
                TaskAction::Cancel,
                NOW,
                SCENARIO,
            )
            .await;
        }
    }
}
