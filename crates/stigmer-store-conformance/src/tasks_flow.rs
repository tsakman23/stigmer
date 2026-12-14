//! What actions do: dependencies, blocks, notes, cancels and their audit rows.

use std::sync::Arc;

use stigmer_core::task::{BlockReason, TaskAction, TaskState};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{TaskFilter, TaskStore};

use crate::fixture::Fixture;
use crate::support::ok;
use crate::tasks_support::{
    act_ok, after, agent, chain_ok, claim_ok, create_one, head_of, human, kinds_since, reload,
    spec, NOW,
};

/// Completing the last open dependency readies the dependent; a failed or cancelled one blocks
/// it (`dependency_failed`). The moves are recorded right after the action that caused them.
pub(crate) async fn finishing_a_dependency_moves_its_dependents<S: TaskStore>(store: S) {
    const SCENARIO: &str = "finishing_a_dependency_moves_its_dependents";
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    let finish: [(TaskAction, EventKind, TaskState, EventKind); 3] = [
        (
            TaskAction::Complete { epoch: 1 },
            EventKind::TaskCompleted,
            TaskState::Ready,
            EventKind::TaskReady,
        ),
        (
            TaskAction::Fail { epoch: 1 },
            EventKind::TaskFailed,
            TaskState::Blocked,
            EventKind::TaskBlocked,
        ),
        (
            TaskAction::Cancel,
            EventKind::TaskCancelled,
            TaskState::Blocked,
            EventKind::TaskBlocked,
        ),
    ];
    for (action, done_kind, moved_to, moved_kind) in finish {
        let one = create_one(&store, &main, &lead, spec("eng", "one"), SCENARIO).await;
        let two = create_one(&store, &main, &lead, spec("eng", "two"), SCENARIO).await;
        let both = create_one(&store, &main, &lead, after("both", &[&one, &two]), SCENARIO).await;
        let only_one = create_one(&store, &main, &lead, after("one", &[&one]), SCENARIO).await;
        assert_eq!(
            (both.state, only_one.state),
            (TaskState::Waiting, TaskState::Waiting),
            "{SCENARIO}"
        );
        let held = claim_ok(&store, &main, &w, NOW, SCENARIO).await;
        assert_eq!(held.id, one.id, "{SCENARIO}");
        let by = if action == TaskAction::Cancel {
            &lead
        } else {
            &w
        };
        let head = head_of(&store, &main, SCENARIO).await;
        act_ok(&store, &main, &held, by, action.clone(), NOW + 1, SCENARIO).await;
        let moved = reload(&store, &main, &only_one, SCENARIO).await;
        assert_eq!(moved.state, moved_to, "{SCENARIO}: {action:?}");
        let both_now = reload(&store, &main, &both, SCENARIO).await;
        if moved_to == TaskState::Ready {
            assert_eq!(
                both_now.state,
                TaskState::Waiting,
                "{SCENARIO}: two is still open"
            );
            assert_eq!(
                kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
                [done_kind, moved_kind],
                "{SCENARIO}"
            );
        } else {
            assert_eq!(
                moved.block_reason,
                Some(BlockReason::DependencyFailed),
                "{SCENARIO}"
            );
            assert_eq!(
                both_now.state,
                TaskState::Blocked,
                "{SCENARIO}: any failed dependency blocks"
            );
            assert_eq!(
                kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
                [done_kind, moved_kind, moved_kind],
                "{SCENARIO}"
            );
            // A person goes on without the failed dependency.
            let unblock = TaskAction::Unblock {
                dependencies: vec![],
            };
            let resumed = act_ok(
                &store,
                &main,
                &both_now,
                &human("ann"),
                unblock,
                NOW + 2,
                SCENARIO,
            )
            .await;
            assert_eq!(
                resumed.state,
                TaskState::Waiting,
                "{SCENARIO}: two is still open"
            );
            assert_eq!(
                resumed.depends_on,
                vec![two.id.clone()],
                "{SCENARIO}: the failed one dropped"
            );
            assert_eq!(
                reload(&store, &main, &both, SCENARIO).await,
                resumed,
                "{SCENARIO}: stored"
            );
        }
        // Clean up so the next round's claim takes its own task.
        for t in [&two, &both, &only_one] {
            let t = reload(&store, &main, t, SCENARIO).await;
            if !t.state.is_final() {
                act_ok(
                    &store,
                    &main,
                    &t,
                    &lead,
                    TaskAction::Cancel,
                    NOW + 3,
                    SCENARIO,
                )
                .await;
            }
        }
    }
    chain_ok(&store, &main, SCENARIO).await;
}

/// A reader on another handle never sees a dependency done while its dependent still waits: the
/// move commits with the completion.
pub(crate) async fn dependents_move_in_the_same_transaction<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "dependents_move_in_the_same_transaction";
    let writer = Arc::new(fixture.fresh().await);
    let reader = Arc::new(fixture.second_handle(&writer).await);
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    for round in 0..20 {
        let dep = create_one(&*writer, &main, &lead, spec("eng", "dep"), SCENARIO).await;
        let next = create_one(&*writer, &main, &lead, after("next", &[&dep]), SCENARIO).await;
        let held = claim_ok(&*writer, &main, &w, NOW, SCENARIO).await;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watcher = {
            let (reader, main, stop) = (Arc::clone(&reader), main.clone(), Arc::clone(&stop));
            let (dep, next) = (dep.id.clone(), next.id.clone());
            tokio::spawn(async move {
                let all = TaskFilter {
                    limit: 200,
                    ..TaskFilter::default()
                };
                let mut seen = 0u32;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) || seen == 0 {
                    let tasks = ok(reader.list_tasks(&main, &all).await, SCENARIO);
                    let state = |id| tasks.iter().find(|t| t.id == id).map(|t| t.state);
                    if state(dep.clone()) == Some(TaskState::Done) {
                        seen += 1;
                        assert_eq!(
                            state(next.clone()),
                            Some(TaskState::Ready),
                            "{SCENARIO}: torn read"
                        );
                    }
                    tokio::task::yield_now().await;
                }
            })
        };
        tokio::task::yield_now().await;
        act_ok(
            &*writer,
            &main,
            &held,
            &w,
            TaskAction::Complete { epoch: 1 },
            NOW,
            SCENARIO,
        )
        .await;
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        ok(watcher.await, format_args!("{SCENARIO}: round {round}"));
        let next = reload(&*writer, &main, &next, SCENARIO).await;
        act_ok(
            &*writer,
            &main,
            &next,
            &lead,
            TaskAction::Cancel,
            NOW,
            SCENARIO,
        )
        .await;
    }
}
