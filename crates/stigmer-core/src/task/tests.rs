//! The transition table and the rules around claims, leases and blocks.

use super::*;
use crate::{ChannelPath, EventKind, MessageId, PrincipalKind, Role};

pub(super) const NOW: i64 = 1_700_000_000_000;
pub(super) const MINUTE: i64 = 60_000;

pub(super) fn p(name: &str) -> Principal {
    Principal::new(name).unwrap()
}

pub(super) fn id(n: u8) -> TaskId {
    MessageId::new(&format!("msg_{:024x}", n)).unwrap()
}

pub(super) fn actor(name: &str, kind: PrincipalKind, role: Role) -> Actor {
    Actor {
        principal: p(name),
        kind,
        role,
    }
}

pub(super) fn worker() -> Actor {
    actor("worker", PrincipalKind::Agent, Role::Member)
}

pub(super) fn person() -> Actor {
    actor("person", PrincipalKind::Human, Role::Member)
}

pub(super) fn boss() -> Actor {
    actor("boss", PrincipalKind::Human, Role::Admin)
}

pub(super) fn ready() -> Task {
    Task {
        id: id(1),
        channel: ChannelPath::new("eng/ops").unwrap(),
        state: TaskState::Ready,
        block_reason: None,
        creator: p("lead"),
        creator_kind: PrincipalKind::Agent,
        assignee: None,
        claimed_by: None,
        claim_epoch: 0,
        lease_expires_at_ms: None,
        expiries: 0,
        depends_on: vec![],
        labels: vec![],
        revision: 1,
        created_at_ms: NOW - MINUTE,
        updated_at_ms: NOW - MINUTE,
    }
}

/// A task in `state` as the normal flow leaves it: the worker held claim 1 unless it is still
/// waiting or ready.
pub(super) fn in_state(state: TaskState) -> Task {
    let mut task = ready();
    task.state = state;
    match state {
        TaskState::Waiting => task.depends_on = vec![id(2)],
        TaskState::Ready => {}
        TaskState::Claimed => {
            task.claimed_by = Some(p("worker"));
            task.claim_epoch = 1;
            task.lease_expires_at_ms = Some(NOW + MINUTE);
        }
        TaskState::Blocked => {
            task.claimed_by = Some(p("worker"));
            task.claim_epoch = 1;
            task.block_reason = Some(BlockReason::AwaitingApproval);
        }
        TaskState::Done | TaskState::Failed | TaskState::Cancelled => {
            task.claimed_by = Some(p("worker"));
            task.claim_epoch = 1;
        }
    }
    task
}

fn every_action() -> Vec<TaskAction> {
    vec![
        TaskAction::Claim { lease_ms: MINUTE },
        TaskAction::Heartbeat {
            epoch: 1,
            lease_ms: MINUTE,
        },
        TaskAction::Complete { epoch: 1 },
        TaskAction::Fail { epoch: 1 },
        TaskAction::Block {
            epoch: 1,
            reason: BlockReason::NeedsInput,
        },
        TaskAction::Release { epoch: 1 },
        TaskAction::Unblock {
            dependencies: vec![],
        },
        TaskAction::Cancel,
        TaskAction::Assign {
            to: Some(p("other")),
        },
    ]
}

/// Who performs each action in the table: the one the rules allow.
fn performer(action: &TaskAction) -> Actor {
    match action {
        TaskAction::Claim { .. }
        | TaskAction::Heartbeat { .. }
        | TaskAction::Complete { .. }
        | TaskAction::Fail { .. }
        | TaskAction::Block { .. }
        | TaskAction::Release { .. } => worker(),
        TaskAction::Unblock { .. } => person(),
        TaskAction::Cancel | TaskAction::Assign { .. } => boss(),
    }
}

type Expect = Result<(TaskState, Option<EventKind>), TaskError>;

/// The whole table. No wildcard: a new state or action does not compile until it is decided.
fn expected(state: TaskState, action: &TaskAction) -> Expect {
    use TaskState::*;
    let wrong = Err(TaskError::WrongState { state });
    match (state, action) {
        (Ready, TaskAction::Claim { .. }) => Ok((Claimed, Some(EventKind::TaskClaimed))),
        (Claimed, TaskAction::Claim { .. }) => Err(TaskError::AlreadyClaimed),
        (Waiting | Blocked | Done | Failed | Cancelled, TaskAction::Claim { .. }) => wrong,

        (Claimed, TaskAction::Heartbeat { .. }) => Ok((Claimed, None)),
        (Claimed, TaskAction::Complete { .. }) => Ok((Done, Some(EventKind::TaskCompleted))),
        (Done, TaskAction::Complete { .. }) => Ok((Done, None)),
        (Claimed, TaskAction::Fail { .. }) => Ok((Failed, Some(EventKind::TaskFailed))),
        (Failed, TaskAction::Fail { .. }) => Ok((Failed, None)),
        (Claimed, TaskAction::Block { .. }) => Ok((Blocked, Some(EventKind::TaskBlocked))),
        (Claimed, TaskAction::Release { .. }) => Ok((Ready, Some(EventKind::TaskReleased))),
        (
            Waiting | Ready | Blocked | Done | Failed | Cancelled,
            TaskAction::Heartbeat { .. } | TaskAction::Block { .. } | TaskAction::Release { .. },
        )
        | (Waiting | Ready | Blocked | Failed | Cancelled, TaskAction::Complete { .. })
        | (Waiting | Ready | Blocked | Done | Cancelled, TaskAction::Fail { .. }) => {
            Err(TaskError::StaleClaim)
        }

        (Blocked, TaskAction::Unblock { .. }) => Ok((Ready, Some(EventKind::TaskUnblocked))),
        (Waiting | Ready | Claimed | Done | Failed | Cancelled, TaskAction::Unblock { .. }) => {
            wrong
        }

        (Waiting | Ready | Claimed | Blocked, TaskAction::Cancel) => {
            Ok((Cancelled, Some(EventKind::TaskCancelled)))
        }
        (Waiting | Ready | Claimed | Blocked, TaskAction::Assign { .. }) => {
            Ok((state, Some(EventKind::TaskAssigned)))
        }
        (Done | Failed | Cancelled, TaskAction::Cancel | TaskAction::Assign { .. }) => wrong,
    }
}

#[test]
fn every_state_and_action_has_the_expected_result() {
    let mut checked = 0;
    for state in TaskState::ALL {
        for action in every_action() {
            let task = in_state(*state);
            let got = transition(&task, action.clone(), &performer(&action), NOW)
                .map(|t| (t.task.state, t.event, t.task));
            let want = expected(*state, &action);
            match (got, want) {
                (Ok((s, e, after)), Ok((ws, we))) => {
                    assert_eq!((s, e), (ws, we), "{state:?} {action:?}");
                    let rises = matches!(action, TaskAction::Claim { .. });
                    assert_eq!(after.claim_epoch, task.claim_epoch + u64::from(rises));
                    let changed = after != task;
                    assert_eq!(after.revision, task.revision + u64::from(changed));
                    // Only a replay (or the same assignee) changes nothing; a heartbeat always
                    // moves the lease, so it counts as a change without an event.
                    let heartbeat = matches!(action, TaskAction::Heartbeat { .. });
                    assert_eq!(changed, e.is_some() || heartbeat, "{state:?} {action:?}");
                }
                (Err(g), Err(w)) => assert_eq!(g, w, "{state:?} {action:?}"),
                (g, w) => panic!(
                    "{state:?} {action:?}: got {:?}, want {w:?}",
                    g.map(|t| (t.0, t.1))
                ),
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 7 * 9);
}

#[test]
fn claim_from_ready_takes_a_lease_and_raises_the_epoch() {
    let t = transition(
        &ready(),
        TaskAction::Claim {
            lease_ms: 5 * MINUTE,
        },
        &worker(),
        NOW,
    )
    .unwrap();
    assert_eq!(t.task.claimed_by, Some(p("worker")));
    assert_eq!(t.task.claim_epoch, 1);
    assert_eq!(t.task.lease_expires_at_ms, Some(NOW + 5 * MINUTE));
    assert_eq!(t.task.revision, 2);
    assert_eq!(t.task.updated_at_ms, NOW);
}

#[test]
fn claim_is_refused_when_the_task_is_for_someone_else() {
    let mut task = ready();
    task.assignee = Some(p("someone"));
    let claim = TaskAction::Claim { lease_ms: MINUTE };
    assert_eq!(
        transition(&task, claim.clone(), &worker(), NOW),
        Err(TaskError::NotAllowed)
    );
    assert_eq!(
        transition(&task, claim.clone(), &boss(), NOW),
        Err(TaskError::NotAllowed)
    );
    let named = actor("someone", PrincipalKind::Agent, Role::Member);
    assert!(transition(&task, claim, &named, NOW).is_ok());
}

#[test]
fn bridges_cannot_claim() {
    let claim = TaskAction::Claim { lease_ms: MINUTE };
    for a in [
        actor("intake", PrincipalKind::Bridge, Role::Bridge),
        actor("intake", PrincipalKind::Agent, Role::Bridge),
        actor("intake", PrincipalKind::Bridge, Role::Member),
    ] {
        assert_eq!(
            transition(&ready(), claim.clone(), &a, NOW),
            Err(TaskError::BridgeCannotClaim)
        );
    }
}

#[test]
fn lease_must_be_within_bounds() {
    for lease_ms in [MIN_LEASE_MS - 1, MAX_LEASE_MS + 1, 0, -1] {
        let claim = TaskAction::Claim { lease_ms };
        assert_eq!(
            transition(&ready(), claim, &worker(), NOW),
            Err(TaskError::BadLease)
        );
        let beat = TaskAction::Heartbeat { epoch: 1, lease_ms };
        assert_eq!(
            transition(&in_state(TaskState::Claimed), beat, &worker(), NOW),
            Err(TaskError::BadLease)
        );
    }
    for lease_ms in [MIN_LEASE_MS, DEFAULT_LEASE_MS, MAX_LEASE_MS] {
        assert!(transition(&ready(), TaskAction::Claim { lease_ms }, &worker(), NOW).is_ok());
    }
}

#[test]
fn heartbeat_extends_the_lease_and_keeps_the_epoch() {
    let task = in_state(TaskState::Claimed);
    let beat = TaskAction::Heartbeat {
        epoch: 1,
        lease_ms: 5 * MINUTE,
    };
    let t = transition(&task, beat, &worker(), NOW + 30_000).unwrap();
    assert_eq!(t.task.lease_expires_at_ms, Some(NOW + 30_000 + 5 * MINUTE));
    assert_eq!(t.task.claim_epoch, 1);
    assert_eq!(t.event, None);
}

#[test]
fn a_stale_epoch_is_refused() {
    let mut task = in_state(TaskState::Claimed);
    task.claim_epoch = 2;
    for action in [
        TaskAction::Complete { epoch: 1 },
        TaskAction::Heartbeat {
            epoch: 1,
            lease_ms: MINUTE,
        },
        TaskAction::Release { epoch: 1 },
    ] {
        assert_eq!(
            transition(&task, action, &worker(), NOW),
            Err(TaskError::StaleClaim)
        );
    }
}

#[test]
fn the_old_worker_is_refused_after_a_takeover() {
    let mut task = in_state(TaskState::Claimed);
    task.lease_expires_at_ms = Some(NOW - LEASE_GRACE_MS - 1);
    let back = expire(&task, NOW).unwrap().task;
    let taken = transition(
        &back,
        TaskAction::Claim { lease_ms: MINUTE },
        &person(),
        NOW,
    )
    .unwrap()
    .task;
    assert_eq!(taken.claim_epoch, 2);
    let beat = TaskAction::Heartbeat {
        epoch: 1,
        lease_ms: MINUTE,
    };
    assert_eq!(
        transition(&taken, beat, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
    assert_eq!(
        transition(&taken, TaskAction::Complete { epoch: 1 }, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
}

#[test]
fn only_the_holder_may_act_on_a_claim() {
    let task = in_state(TaskState::Claimed);
    assert_eq!(
        transition(&task, TaskAction::Complete { epoch: 1 }, &boss(), NOW),
        Err(TaskError::NotAllowed)
    );
}

#[test]
fn a_lease_past_its_grace_is_dead_for_the_holder() {
    let mut task = in_state(TaskState::Claimed);
    task.lease_expires_at_ms = Some(NOW - LEASE_GRACE_MS);
    assert!(transition(&task, TaskAction::Complete { epoch: 1 }, &worker(), NOW).is_ok());
    task.lease_expires_at_ms = Some(NOW - LEASE_GRACE_MS - 1);
    assert_eq!(
        transition(&task, TaskAction::Complete { epoch: 1 }, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
}

#[test]
fn a_replay_by_the_same_claimant_and_epoch_succeeds_without_change() {
    for (action, done) in [
        (TaskAction::Complete { epoch: 1 }, TaskState::Done),
        (TaskAction::Fail { epoch: 1 }, TaskState::Failed),
        (TaskAction::Release { epoch: 1 }, TaskState::Ready),
    ] {
        let first = transition(
            &in_state(TaskState::Claimed),
            action.clone(),
            &worker(),
            NOW,
        )
        .unwrap();
        assert_eq!(first.task.state, done);
        let again = transition(&first.task, action.clone(), &worker(), NOW + 1).unwrap();
        assert_eq!(
            again,
            Transition {
                task: first.task.clone(),
                event: None
            }
        );
        let other = actor("other", PrincipalKind::Agent, Role::Member);
        assert_eq!(
            transition(&first.task, action, &other, NOW),
            Err(TaskError::NotAllowed)
        );
    }
    let done = in_state(TaskState::Done);
    assert_eq!(
        transition(&done, TaskAction::Complete { epoch: 2 }, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
    assert_eq!(
        transition(&done, TaskAction::Fail { epoch: 1 }, &worker(), NOW),
        Err(TaskError::StaleClaim)
    );
}

#[test]
fn state_and_reason_serde_names_are_their_wire_names() {
    for state in TaskState::ALL {
        assert_eq!(serde_json::to_value(state).unwrap(), state.as_str());
    }
    for reason in BlockReason::ALL {
        assert_eq!(serde_json::to_value(reason).unwrap(), reason.as_str());
    }
}

#[test]
fn only_bridges_are_refused_as_claimers() {
    assert_eq!(check_claimer(&worker()), Ok(()));
    assert_eq!(check_claimer(&boss()), Ok(()));
    for bridge in [
        actor("relay", PrincipalKind::Bridge, Role::Member),
        actor("pipe", PrincipalKind::Agent, Role::Bridge),
    ] {
        assert_eq!(check_claimer(&bridge), Err(TaskError::BridgeCannotClaim));
    }
}

#[test]
fn the_holder_is_who_held_the_claim_else_the_creator() {
    let never_claimed = ready();
    assert_eq!(never_claimed.holder(), &p("lead"));
    let mut held = ready();
    held.claimed_by = Some(p("worker"));
    assert_eq!(held.holder(), &p("worker"));
}
