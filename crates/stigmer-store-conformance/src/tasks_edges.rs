//! Edges of the task rules: the open-task limit under concurrent creates, the order of the
//! checks, and a failed dependency that does not cascade.

use std::sync::Arc;

use stigmer_core::task::{BlockReason, TaskAction, TaskError, TaskState, MAX_OPEN_TASKS};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{ConflictKind, Entity, NewNote, StoreError, TaskChange, TaskFilter, TaskStore};

use crate::fixture::Fixture;
use crate::support::{board, board_archived, board_created, fail, ok, spawn_across};
use crate::tasks_support::{
    act_ok, after, agent, all_tasks, bridge, chain_ok, claim_ok, create_one, events_since, head_of,
    human, kinds_since, reload, spec, DEAD, LEASE, NOW,
};

/// Creators on four handles race to fill the last 100 open places with 100 tasks each, three
/// times over: exactly one batch commits and the board never holds more than the limit.
pub(crate) async fn concurrent_creates_never_pass_the_open_limit<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "concurrent_creates_never_pass_the_open_limit";
    const CREATORS: usize = 4;
    let main = BoardId::main();
    for round in 0..3 {
        let first = fixture.fresh().await;
        let mut handles = vec![];
        for _ in 0..CREATORS - 1 {
            handles.push(Arc::new(fixture.second_handle(&first).await));
        }
        handles.push(Arc::new(first));
        let lead = agent("lead");
        for _ in 0..(MAX_OPEN_TASKS / 100 - 1) {
            let batch = (0..100).map(|i| spec("eng", &format!("t{i}"))).collect();
            ok(
                handles[0]
                    .create_tasks(&main, &lead, batch, None, NOW)
                    .await,
                SCENARIO,
            );
        }
        let results = spawn_across(&handles, CREATORS, SCENARIO, |store, i| {
            let main = main.clone();
            async move {
                let batch = (0..100)
                    .map(|n| spec("eng", &format!("c{i}-{n}")))
                    .collect();
                store
                    .create_tasks(&main, &agent(&format!("c{i}")), batch, None, NOW)
                    .await
            }
        })
        .await;
        let mut winners = 0;
        for result in results {
            match result {
                Ok(_) => winners += 1,
                Err(StoreError::Task(TaskError::TooMany { .. })) => {}
                Err(e) => fail(format_args!("{SCENARIO}: round {round}: {e}")),
            }
        }
        assert_eq!(winners, 1, "{SCENARIO}: round {round}: one batch fits");
        let open = all_tasks(&*handles[0], &main, SCENARIO).await;
        assert_eq!(
            open.len(),
            MAX_OPEN_TASKS,
            "{SCENARIO}: round {round}: exactly the limit"
        );
    }
}

/// An unknown or archived board answers that before the batch is checked.
pub(crate) async fn create_checks_the_board_before_the_batch<S: TaskStore>(store: S) {
    const SCENARIO: &str = "create_checks_the_board_before_the_batch";
    let (old, nowhere) = (board("old"), board("nowhere"));
    ok(
        store
            .create_board(&old, None, board_created(&old, NOW))
            .await,
        SCENARIO,
    );
    ok(
        store.archive_board(&old, board_archived(&old, NOW)).await,
        SCENARIO,
    );
    let lead = agent("lead");
    for bad in [vec![], vec![crate::tasks_support::keyed_spec("a", &["a"])]] {
        assert_eq!(
            store
                .create_tasks(&old, &lead, bad.clone(), None, NOW)
                .await,
            Err(StoreError::Conflict(ConflictKind::BoardArchived)),
            "{SCENARIO}: archived"
        );
        assert!(
            matches!(
                store.create_tasks(&nowhere, &lead, bad, None, NOW).await,
                Err(StoreError::NotFound {
                    entity: Entity::Board,
                    ..
                })
            ),
            "{SCENARIO}: unknown"
        );
    }
}

/// A bridge is refused before the queue is read: on an empty queue too, and an overdue claim is
/// left for the next real claim (or the sweep) to expire.
pub(crate) async fn a_bridge_is_refused_before_the_queue_is_read<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_bridge_is_refused_before_the_queue_is_read";
    let main = BoardId::main();
    let refused = Err(StoreError::Task(TaskError::BridgeCannotClaim));
    let none = TaskFilter::default();
    assert_eq!(
        store
            .claim_next(&main, &bridge("relay"), &none, LEASE, NOW, None)
            .await,
        refused,
        "{SCENARIO}: empty queue"
    );
    create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    claim_ok(&store, &main, &agent("w"), NOW, SCENARIO).await;
    let head = head_of(&store, &main, SCENARIO).await;
    assert_eq!(
        store
            .claim_next(&main, &bridge("relay"), &none, LEASE, NOW + DEAD, None)
            .await,
        refused,
        "{SCENARIO}: overdue claim present"
    );
    assert_eq!(
        head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}: nothing written"
    );
}

/// A fails: B (after A) blocks with dependency_failed, C (after B) keeps waiting. A person
/// unblocking B lets the chain go on; cancelling B instead blocks C.
pub(crate) async fn a_failed_dependency_does_not_cascade<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_failed_dependency_does_not_cascade";
    let (lead, w) = (agent("lead"), agent("w"));
    let two = board("two");
    ok(
        store
            .create_board(&two, None, board_created(&two, NOW))
            .await,
        SCENARIO,
    );
    for (on, go_on) in [(BoardId::main(), true), (two, false)] {
        let a = create_one(&store, &on, &lead, spec("eng", "a"), SCENARIO).await;
        let b = create_one(&store, &on, &lead, after("b", &[&a]), SCENARIO).await;
        let c = create_one(&store, &on, &lead, after("c", &[&b]), SCENARIO).await;
        let held = claim_ok(&store, &on, &w, NOW, SCENARIO).await;
        act_ok(
            &store,
            &on,
            &held,
            &w,
            TaskAction::Fail { epoch: 1 },
            NOW,
            SCENARIO,
        )
        .await;
        let b_now = reload(&store, &on, &b, SCENARIO).await;
        assert_eq!(
            b_now.block_reason,
            Some(BlockReason::DependencyFailed),
            "{SCENARIO}"
        );
        assert_eq!(
            reload(&store, &on, &c, SCENARIO).await.state,
            TaskState::Waiting,
            "{SCENARIO}"
        );
        if go_on {
            let unblock = TaskAction::Unblock {
                dependencies: vec![],
            };
            let b_now = act_ok(&store, &on, &b_now, &human("ann"), unblock, NOW, SCENARIO).await;
            assert_eq!(
                (b_now.state, b_now.depends_on.len()),
                (TaskState::Ready, 0),
                "{SCENARIO}"
            );
            let held = claim_ok(&store, &on, &w, NOW, SCENARIO).await;
            assert_eq!(held.id, b.id, "{SCENARIO}");
            let done = TaskAction::Complete {
                epoch: held.claim_epoch,
            };
            act_ok(&store, &on, &held, &w, done, NOW, SCENARIO).await;
            assert_eq!(
                reload(&store, &on, &c, SCENARIO).await.state,
                TaskState::Ready,
                "{SCENARIO}"
            );
        } else {
            act_ok(
                &store,
                &on,
                &b_now,
                &lead,
                TaskAction::Cancel,
                NOW,
                SCENARIO,
            )
            .await;
            let c_now = reload(&store, &on, &c, SCENARIO).await;
            assert_eq!(
                c_now.block_reason,
                Some(BlockReason::DependencyFailed),
                "{SCENARIO}"
            );
        }
        chain_ok(&store, &on, SCENARIO).await;
    }
}

/// An expiry, a takeover, a completion with a note and the dependent it readies, in that order
/// in the log; the chain verifies.
pub(crate) async fn expiry_notes_and_dependents_keep_the_chain<S: TaskStore>(store: S) {
    const SCENARIO: &str = "expiry_notes_and_dependents_keep_the_chain";
    let main = BoardId::main();
    let lead = agent("lead");
    let a = create_one(&store, &main, &lead, spec("eng", "a"), SCENARIO).await;
    let b = create_one(&store, &main, &lead, after("b", &[&a]), SCENARIO).await;
    claim_ok(&store, &main, &agent("w"), NOW, SCENARIO).await;
    let head = head_of(&store, &main, SCENARIO).await;
    let late = NOW + DEAD;
    let w2 = agent("w2");
    let held = claim_ok(&store, &main, &w2, late, SCENARIO).await;
    let note = ok(NewNote::new("done".into(), vec![]), SCENARIO);
    let change = TaskChange {
        action: TaskAction::Complete {
            epoch: held.claim_epoch,
        },
        note: Some(note),
        audit: None,
    };
    ok(
        store.act(&main, &held.id, &w2, change, late).await,
        SCENARIO,
    );
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [
            EventKind::TaskExpired,
            EventKind::TaskClaimed,
            EventKind::TaskCompleted,
            EventKind::MessageReplied,
            EventKind::TaskReady,
        ],
        "{SCENARIO}"
    );
    let events = events_since(&store, &main, head.as_ref(), SCENARIO).await;
    assert_eq!(
        events[4].message_id, b.id,
        "{SCENARIO}: the dependent's event"
    );
    assert_eq!(
        reload(&store, &main, &b, SCENARIO).await.state,
        TaskState::Ready,
        "{SCENARIO}"
    );
    chain_ok(&store, &main, SCENARIO).await;
}
