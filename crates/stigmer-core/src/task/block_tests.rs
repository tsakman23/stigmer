//! Blocks, unblocks, cancel, reassignment, expiry and the JSON shape.

use super::tests::{actor, boss, id, in_state, p, person, ready, worker, MINUTE, NOW};
use super::LEASE_GRACE_MS;
use super::*;
use crate::{EventKind, PrincipalKind, Role};

#[test]
fn a_worker_cannot_set_a_system_block_reason() {
    for reason in [BlockReason::ExpiredTooOften, BlockReason::DependencyFailed] {
        let block = TaskAction::Block { epoch: 1, reason };
        assert_eq!(
            transition(&in_state(TaskState::Claimed), block, &worker(), NOW),
            Err(TaskError::BadBlockReason)
        );
    }
}

#[test]
fn blocking_ends_the_claim() {
    let block = TaskAction::Block {
        epoch: 1,
        reason: BlockReason::NeedsInput,
    };
    let t = transition(&in_state(TaskState::Claimed), block, &worker(), NOW).unwrap();
    assert_eq!(t.task.block_reason, Some(BlockReason::NeedsInput));
    assert_eq!(t.task.lease_expires_at_ms, None);
    let beat = TaskAction::Heartbeat {
        epoch: 1,
        lease_ms: MINUTE,
    };
    assert_eq!(
        transition(&t.task, beat, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
}

fn unblock() -> TaskAction {
    TaskAction::Unblock {
        dependencies: vec![],
    }
}

#[test]
fn only_a_person_clears_an_approval_block() {
    let task = in_state(TaskState::Blocked);
    let agent_admin = actor("bot", PrincipalKind::Agent, Role::Admin);
    let creator_agent = actor("lead", PrincipalKind::Agent, Role::Member);
    for a in [worker(), agent_admin, creator_agent] {
        assert_eq!(
            transition(&task, unblock(), &a, NOW),
            Err(TaskError::NeedsHuman)
        );
    }
    let human_bridge = actor("intake", PrincipalKind::Human, Role::Bridge);
    assert_eq!(
        transition(&task, unblock(), &human_bridge, NOW),
        Err(TaskError::NotAllowed)
    );
    assert_eq!(
        transition(&task, unblock(), &person(), NOW)
            .unwrap()
            .task
            .state,
        TaskState::Ready
    );
}

#[test]
fn a_question_can_be_answered_by_the_creator_an_admin_or_a_person() {
    let mut task = in_state(TaskState::Blocked);
    task.block_reason = Some(BlockReason::NeedsInput);
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let bot_admin = actor("bot", PrincipalKind::Agent, Role::Admin);
    for a in [lead, bot_admin, person()] {
        assert!(transition(&task, unblock(), &a, NOW).is_ok(), "{a:?}");
    }
    assert_eq!(
        transition(&task, unblock(), &worker(), NOW),
        Err(TaskError::NotAllowed)
    );
}

#[test]
fn admin_cancel_ends_a_lease() {
    let t = transition(
        &in_state(TaskState::Claimed),
        TaskAction::Cancel,
        &boss(),
        NOW,
    )
    .unwrap();
    assert_eq!(t.task.lease_expires_at_ms, None);
    assert_eq!(
        transition(&t.task, TaskAction::Complete { epoch: 1 }, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
    let stranger = actor("other", PrincipalKind::Human, Role::Member);
    assert_eq!(
        transition(&ready(), TaskAction::Cancel, &stranger, NOW),
        Err(TaskError::NotAllowed)
    );
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    assert!(transition(&ready(), TaskAction::Cancel, &lead, NOW).is_ok());
}

#[test]
fn reassigning_keeps_the_claim_and_the_same_name_is_a_no_op() {
    let task = in_state(TaskState::Claimed);
    let t = transition(
        &task,
        TaskAction::Assign {
            to: Some(p("other")),
        },
        &boss(),
        NOW,
    )
    .unwrap();
    assert_eq!(
        (t.task.claimed_by.clone(), t.task.claim_epoch),
        (Some(p("worker")), 1)
    );
    assert_eq!(t.task.assignee, Some(p("other")));
    let same = transition(
        &t.task,
        TaskAction::Assign {
            to: Some(p("other")),
        },
        &boss(),
        NOW,
    )
    .unwrap();
    assert_eq!(
        same,
        Transition {
            task: t.task.clone(),
            event: None
        }
    );
    let cleared = transition(&t.task, TaskAction::Assign { to: None }, &boss(), NOW).unwrap();
    assert_eq!(cleared.task.assignee, None);
    assert_eq!(
        transition(&task, TaskAction::Assign { to: None }, &worker(), NOW),
        Err(TaskError::NotAllowed)
    );
}

#[test]
fn unblocking_a_failed_dependency_drops_it_and_waits_for_the_rest() {
    let mut task = in_state(TaskState::Blocked);
    task.block_reason = Some(BlockReason::DependencyFailed);
    task.depends_on = vec![id(2), id(3), id(4), id(5)];
    let deps = |open: TaskState| {
        vec![
            (id(2), TaskState::Failed),
            (id(3), TaskState::Cancelled),
            (id(4), TaskState::Done),
            (id(5), open),
        ]
    };
    let t = transition(
        &task,
        TaskAction::Unblock {
            dependencies: deps(TaskState::Claimed),
        },
        &person(),
        NOW,
    )
    .unwrap();
    assert_eq!(t.task.depends_on, vec![id(4), id(5)]);
    assert_eq!(
        (t.task.state, t.task.block_reason),
        (TaskState::Waiting, None)
    );
    let t = transition(
        &task,
        TaskAction::Unblock {
            dependencies: deps(TaskState::Done),
        },
        &person(),
        NOW,
    )
    .unwrap();
    assert_eq!(t.task.state, TaskState::Ready);
    // A dependency the store did not report counts as still open.
    let t = transition(&task, unblock(), &person(), NOW).unwrap();
    assert_eq!(
        (t.task.state, t.task.depends_on.len()),
        (TaskState::Waiting, 4)
    );
    assert_eq!(
        transition(&task, unblock(), &worker(), NOW),
        Err(TaskError::NeedsHuman)
    );
}

#[test]
fn expiry_waits_out_the_grace_then_returns_the_task_and_blocks_on_the_third() {
    let mut task = in_state(TaskState::Claimed);
    let end = NOW + MINUTE;
    assert_eq!(expire(&task, end + LEASE_GRACE_MS), None);
    let t = expire(&task, end + LEASE_GRACE_MS + 1).unwrap();
    assert_eq!(
        (t.task.state, t.event, t.task.expiries),
        (TaskState::Ready, Some(EventKind::TaskExpired), 1)
    );
    assert_eq!((t.task.claim_epoch, t.task.lease_expires_at_ms), (1, None));
    assert_eq!(t.task.revision, task.revision + 1);
    assert_eq!(
        expire(&t.task, end + MINUTE),
        None,
        "a ready task does not expire"
    );
    task.expiries = MAX_EXPIRIES - 1;
    let t = expire(&task, end + LEASE_GRACE_MS + 1).unwrap();
    assert_eq!(t.task.state, TaskState::Blocked);
    assert_eq!(t.task.block_reason, Some(BlockReason::ExpiredTooOften));
    assert_eq!(
        (t.event, t.task.expiries),
        (Some(EventKind::TaskBlocked), MAX_EXPIRIES)
    );
    assert_eq!(
        transition(&t.task, unblock(), &worker(), NOW),
        Err(TaskError::NeedsHuman)
    );
    let back = transition(&t.task, unblock(), &person(), NOW).unwrap();
    assert_eq!((back.task.state, back.task.expiries), (TaskState::Ready, 0));
}

#[test]
fn an_unblock_by_an_agent_keeps_the_expiry_count() {
    let mut task = in_state(TaskState::Blocked);
    task.block_reason = Some(BlockReason::NeedsInput);
    task.expiries = 2;
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    assert_eq!(
        transition(&task, unblock(), &lead, NOW)
            .unwrap()
            .task
            .expiries,
        2
    );
    assert_eq!(
        transition(&task, unblock(), &person(), NOW)
            .unwrap()
            .task
            .expiries,
        0
    );
}

#[test]
fn a_release_does_not_count_as_an_expiry() {
    let t = transition(
        &in_state(TaskState::Claimed),
        TaskAction::Release { epoch: 1 },
        &worker(),
        NOW,
    )
    .unwrap();
    assert_eq!((t.task.expiries, t.task.lease_expires_at_ms), (0, None));
}

#[test]
fn task_and_its_enums_roundtrip_through_json() {
    for state in TaskState::ALL {
        let json = serde_json::to_string(state).unwrap();
        assert_eq!(json, format!("\"{}\"", state.as_str()));
        assert_eq!(serde_json::from_str::<TaskState>(&json).unwrap(), *state);
    }
    for reason in BlockReason::ALL {
        let json = serde_json::to_string(reason).unwrap();
        assert_eq!(json, format!("\"{}\"", reason.as_str()));
        assert_eq!(serde_json::from_str::<BlockReason>(&json).unwrap(), *reason);
    }
    let mut task = in_state(TaskState::Blocked);
    task.labels = vec![crate::Label::new("area", "db").unwrap()];
    task.assignee = Some(p("worker"));
    let back: Task = serde_json::from_str(&serde_json::to_string(&task).unwrap()).unwrap();
    assert_eq!(back, task);
    assert!(serde_json::from_str::<TaskState>("\"paused\"").is_err());
}

#[test]
fn only_done_failed_and_cancelled_are_final() {
    let finals: Vec<_> = TaskState::ALL.iter().filter(|s| s.is_final()).collect();
    assert_eq!(
        finals,
        [&TaskState::Done, &TaskState::Failed, &TaskState::Cancelled]
    );
}

#[test]
fn a_bridge_never_unblocks_whatever_its_role() {
    let mut task = in_state(TaskState::Blocked);
    task.block_reason = Some(BlockReason::NeedsInput);
    // "lead" created the task; a bridge-kind principal with the member role is still refused.
    let bridge_creator = actor("lead", PrincipalKind::Bridge, Role::Member);
    assert_eq!(
        transition(&task, unblock(), &bridge_creator, NOW),
        Err(TaskError::NotAllowed)
    );
    task.block_reason = Some(BlockReason::AwaitingApproval);
    let bridge_admin = actor("intake", PrincipalKind::Bridge, Role::Admin);
    assert_eq!(
        transition(&task, unblock(), &bridge_admin, NOW),
        Err(TaskError::NotAllowed)
    );
}

/// A stale holder's release on a task that is ready again under the same epoch answers success
/// and changes nothing (ADR 0023, "Retries").
#[test]
fn a_late_release_on_a_task_ready_again_under_the_same_epoch_is_a_no_op() {
    let release = TaskAction::Release { epoch: 1 };
    let mut claimed = in_state(TaskState::Claimed);
    claimed.lease_expires_at_ms = Some(NOW - LEASE_GRACE_MS - 1);
    let expired = expire(&claimed, NOW).unwrap().task;
    let mut blocked = in_state(TaskState::Blocked);
    blocked.block_reason = Some(BlockReason::NeedsInput);
    let unblocked = transition(&blocked, unblock(), &person(), NOW)
        .unwrap()
        .task;
    for ready_again in [expired, unblocked] {
        assert_eq!(ready_again.state, TaskState::Ready);
        let t = transition(&ready_again, release.clone(), &worker(), NOW + 1).unwrap();
        assert_eq!(
            t,
            Transition {
                task: ready_again.clone(),
                event: None
            }
        );
        // Once another worker claims, the old epoch is stale, claimed or released again.
        let other = actor("other", PrincipalKind::Agent, Role::Member);
        let taken = transition(
            &ready_again,
            TaskAction::Claim { lease_ms: MINUTE },
            &other,
            NOW,
        )
        .unwrap()
        .task;
        assert_eq!(
            transition(&taken, release.clone(), &worker(), NOW),
            Err(TaskError::StaleClaim)
        );
        let given_back = transition(&taken, TaskAction::Release { epoch: 2 }, &other, NOW)
            .unwrap()
            .task;
        assert_eq!(
            transition(&given_back, release.clone(), &worker(), NOW),
            Err(TaskError::StaleClaim)
        );
    }
}

#[test]
fn complete_and_fail_are_not_replays_of_each_other() {
    let done = in_state(TaskState::Done);
    let failed = in_state(TaskState::Failed);
    let cancelled = in_state(TaskState::Cancelled);
    for (task, action) in [
        (&done, TaskAction::Fail { epoch: 1 }),
        (&failed, TaskAction::Complete { epoch: 1 }),
        (&cancelled, TaskAction::Complete { epoch: 1 }),
        (&cancelled, TaskAction::Fail { epoch: 1 }),
        (&done, TaskAction::Release { epoch: 1 }),
    ] {
        assert_eq!(
            transition(task, action, &worker(), NOW),
            Err(TaskError::StaleClaim)
        );
    }
}
