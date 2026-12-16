//! What a waiting task becomes when its dependencies finish.

use super::tests::{id, in_state, NOW};
use super::*;
use crate::EventKind;

fn waiting_on_three() -> Task {
    let mut task = in_state(TaskState::Waiting);
    task.depends_on = vec![id(2), id(3), id(4)];
    task
}

fn states(a: TaskState, b: TaskState, c: TaskState) -> Vec<(TaskId, TaskState)> {
    vec![(id(2), a), (id(3), b), (id(4), c)]
}

#[test]
fn every_dependency_state_mix_has_the_expected_move() {
    use TaskState::*;
    for a in TaskState::ALL {
        for b in TaskState::ALL {
            let deps = states(*a, *b, Done);
            let any_ended = [a, b].iter().any(|s| matches!(s, Failed | Cancelled));
            let all_done = *a == Done && *b == Done;
            let got = dependent_move(&waiting_on_three(), &deps, NOW)
                .map(|t| (t.task.state, t.task.block_reason, t.event));
            let want = if any_ended {
                Some((
                    Blocked,
                    Some(BlockReason::DependencyFailed),
                    Some(EventKind::TaskBlocked),
                ))
            } else if all_done {
                Some((Ready, None, Some(EventKind::TaskReady)))
            } else {
                None
            };
            assert_eq!(got, want, "{a:?} {b:?}");
        }
    }
}

#[test]
fn a_move_is_a_change() {
    let t = dependent_move(
        &waiting_on_three(),
        &states(TaskState::Done, TaskState::Done, TaskState::Done),
        NOW,
    )
    .unwrap();
    assert_eq!(
        (t.task.revision, t.task.updated_at_ms),
        (waiting_on_three().revision + 1, NOW)
    );
    assert_eq!(t.task.claim_epoch, 0);
}

#[test]
fn a_dependency_missing_from_the_list_counts_as_open() {
    let deps = vec![(id(2), TaskState::Done), (id(3), TaskState::Done)];
    assert_eq!(dependent_move(&waiting_on_three(), &deps, NOW), None);
    // States of tasks it does not depend on are ignored.
    let mut extra = states(TaskState::Done, TaskState::Done, TaskState::Done);
    extra.push((id(9), TaskState::Failed));
    assert_eq!(
        dependent_move(&waiting_on_three(), &extra, NOW)
            .unwrap()
            .task
            .state,
        TaskState::Ready
    );
}

#[test]
fn only_waiting_tasks_move() {
    let failed = states(TaskState::Failed, TaskState::Done, TaskState::Done);
    let done = states(TaskState::Done, TaskState::Done, TaskState::Done);
    for state in TaskState::ALL.iter().filter(|s| **s != TaskState::Waiting) {
        let mut task = in_state(*state);
        task.depends_on = vec![id(2), id(3), id(4)];
        assert_eq!(dependent_move(&task, &failed, NOW), None, "{state:?}");
        assert_eq!(dependent_move(&task, &done, NOW), None, "{state:?}");
    }
}
