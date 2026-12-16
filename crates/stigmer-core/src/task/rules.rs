//! The state machine: who may do what to a task, and what it becomes.

use crate::{EventKind, PrincipalKind, Role};

use super::{
    Actor, BlockReason, Task, TaskAction, TaskError, TaskId, TaskState, Transition, LEASE_GRACE_MS,
    MAX_EXPIRIES, MAX_LEASE_MS, MIN_LEASE_MS,
};

/// Applies `action` by `actor` at `now_ms` (the server's clock), or says why not.
///
/// A claimed task whose lease has run out is not claimable here: the store calls [`expire`]
/// first, in the same transaction, so every expiry is counted.
pub fn transition(
    task: &Task,
    action: TaskAction,
    actor: &Actor,
    now_ms: i64,
) -> Result<Transition, TaskError> {
    let mut next = task.clone();
    let event = match action {
        TaskAction::Claim { lease_ms } => {
            check_claimer(actor)?;
            if task
                .assignee
                .as_ref()
                .is_some_and(|a| *a != actor.principal)
            {
                return Err(TaskError::NotAllowed);
            }
            match task.state {
                TaskState::Ready => {}
                TaskState::Claimed => return Err(TaskError::AlreadyClaimed),
                state @ (TaskState::Waiting
                | TaskState::Blocked
                | TaskState::Done
                | TaskState::Failed
                | TaskState::Cancelled) => return Err(TaskError::WrongState { state }),
            }
            check_lease(lease_ms)?;
            next.state = TaskState::Claimed;
            next.claim_epoch += 1;
            next.claimed_by = Some(actor.principal.clone());
            next.lease_expires_at_ms = Some(now_ms.saturating_add(lease_ms));
            Some(EventKind::TaskClaimed)
        }
        TaskAction::Heartbeat { epoch, lease_ms } => {
            check_holder(task, actor, epoch, now_ms)?;
            check_lease(lease_ms)?;
            next.lease_expires_at_ms = Some(now_ms.saturating_add(lease_ms));
            None
        }
        TaskAction::Complete { epoch } => {
            return end_claim(
                task,
                actor,
                epoch,
                now_ms,
                TaskState::Done,
                EventKind::TaskCompleted,
            )
        }
        TaskAction::Fail { epoch } => {
            return end_claim(
                task,
                actor,
                epoch,
                now_ms,
                TaskState::Failed,
                EventKind::TaskFailed,
            )
        }
        TaskAction::Release { epoch } => {
            return end_claim(
                task,
                actor,
                epoch,
                now_ms,
                TaskState::Ready,
                EventKind::TaskReleased,
            )
        }
        TaskAction::Block { epoch, reason } => {
            if !matches!(
                reason,
                BlockReason::NeedsInput | BlockReason::AwaitingApproval
            ) {
                return Err(TaskError::BadBlockReason);
            }
            check_holder(task, actor, epoch, now_ms)?;
            next.state = TaskState::Blocked;
            next.block_reason = Some(reason);
            next.lease_expires_at_ms = None;
            Some(EventKind::TaskBlocked)
        }
        TaskAction::Unblock { dependencies } => {
            if task.state != TaskState::Blocked {
                return Err(TaskError::WrongState { state: task.state });
            }
            check_may_unblock(task, actor)?;
            let state_of =
                |id: &TaskId| dependencies.iter().find(|(d, _)| d == id).map(|(_, s)| *s);
            if task.block_reason == Some(BlockReason::DependencyFailed) {
                // The person says "go on without them".
                next.depends_on.retain(|d| {
                    !matches!(state_of(d), Some(TaskState::Failed | TaskState::Cancelled))
                });
            }
            let all_done = next
                .depends_on
                .iter()
                .all(|d| state_of(d) == Some(TaskState::Done));
            next.state = if all_done {
                TaskState::Ready
            } else {
                TaskState::Waiting
            };
            next.block_reason = None;
            if actor.kind == PrincipalKind::Human {
                next.expiries = 0;
            }
            Some(EventKind::TaskUnblocked)
        }
        TaskAction::Cancel => {
            check_creator_or_admin(task, actor)?;
            next.state = TaskState::Cancelled;
            next.block_reason = None;
            next.lease_expires_at_ms = None;
            Some(EventKind::TaskCancelled)
        }
        TaskAction::Assign { to } => {
            check_creator_or_admin(task, actor)?;
            if task.assignee == to {
                return Ok(unchanged(task));
            }
            next.assignee = to;
            Some(EventKind::TaskAssigned)
        }
    };
    Ok(changed(next, event, now_ms))
}

/// Whether `actor` may claim tasks at all: a bridge (by role or by kind) never may. The store asks
/// this before it looks at the queue, so a bridge learns nothing about it.
pub fn check_claimer(actor: &Actor) -> Result<(), TaskError> {
    if is_bridge(actor) {
        Err(TaskError::BridgeCannotClaim)
    } else {
        Ok(())
    }
}

/// Ends a claim whose lease ran out more than [`LEASE_GRACE_MS`] ago: back to ready, or
/// blocked (`expired_too_often`) on the [`MAX_EXPIRIES`]th time. `None` if nothing expired.
pub fn expire(task: &Task, now_ms: i64) -> Option<Transition> {
    if task.state != TaskState::Claimed || !lease_dead(task, now_ms) {
        return None;
    }
    let mut next = task.clone();
    next.lease_expires_at_ms = None;
    next.expiries = task.expiries.saturating_add(1);
    let event = if next.expiries >= MAX_EXPIRIES {
        next.state = TaskState::Blocked;
        next.block_reason = Some(BlockReason::ExpiredTooOften);
        EventKind::TaskBlocked
    } else {
        next.state = TaskState::Ready;
        EventKind::TaskExpired
    };
    Some(changed(next, Some(event), now_ms))
}

/// What a waiting task becomes once its dependencies move: blocked (`dependency_failed`) when
/// any ended failed or cancelled, ready when all are done, else nothing. `dep_states` holds the
/// current state of the dependencies; one missing from it counts as open. The store applies
/// this to every dependent in the transaction that finishes a dependency.
pub fn dependent_move(
    dependent: &Task,
    dep_states: &[(TaskId, TaskState)],
    now_ms: i64,
) -> Option<Transition> {
    if dependent.state != TaskState::Waiting {
        return None;
    }
    let state_of = |id: &TaskId| dep_states.iter().find(|(d, _)| d == id).map(|(_, s)| *s);
    let mut next = dependent.clone();
    let ended = |d: &TaskId| matches!(state_of(d), Some(TaskState::Failed | TaskState::Cancelled));
    let event = if dependent.depends_on.iter().any(ended) {
        next.state = TaskState::Blocked;
        next.block_reason = Some(BlockReason::DependencyFailed);
        EventKind::TaskBlocked
    } else if dependent
        .depends_on
        .iter()
        .all(|d| state_of(d) == Some(TaskState::Done))
    {
        next.state = TaskState::Ready;
        EventKind::TaskReady
    } else {
        return None;
    };
    Some(changed(next, Some(event), now_ms))
}

/// Complete, fail or release. Repeating one that already took effect, by the same claimant
/// with the same epoch, answers success and changes nothing (a retried request).
fn end_claim(
    task: &Task,
    actor: &Actor,
    epoch: u64,
    now_ms: i64,
    to: TaskState,
    event: EventKind,
) -> Result<Transition, TaskError> {
    let same_claim =
        task.claim_epoch == epoch && task.claimed_by.as_ref() == Some(&actor.principal);
    if task.state == to && same_claim {
        return Ok(unchanged(task));
    }
    check_holder(task, actor, epoch, now_ms)?;
    let mut next = task.clone();
    next.state = to;
    next.lease_expires_at_ms = None;
    Ok(changed(next, Some(event), now_ms))
}

/// The actor must hold the task's live claim with this epoch.
fn check_holder(task: &Task, actor: &Actor, epoch: u64, now_ms: i64) -> Result<(), TaskError> {
    if epoch != task.claim_epoch {
        return Err(TaskError::StaleClaim);
    }
    if task.claimed_by.as_ref() != Some(&actor.principal) {
        return Err(TaskError::NotAllowed);
    }
    if task.state != TaskState::Claimed || lease_dead(task, now_ms) {
        return Err(TaskError::StaleClaim);
    }
    Ok(())
}

/// A question can be answered by the creator, an admin or any person; every other block
/// (approval, too many expiries, a failed dependency) needs a person. Bridges never unblock.
fn check_may_unblock(task: &Task, actor: &Actor) -> Result<(), TaskError> {
    if is_bridge(actor) {
        return Err(TaskError::NotAllowed);
    }
    let human = actor.kind == PrincipalKind::Human;
    match task.block_reason {
        Some(BlockReason::NeedsInput) => {
            if human || actor.role == Role::Admin || task.creator == actor.principal {
                Ok(())
            } else {
                Err(TaskError::NotAllowed)
            }
        }
        Some(
            BlockReason::AwaitingApproval
            | BlockReason::ExpiredTooOften
            | BlockReason::DependencyFailed,
        )
        | None => {
            if human {
                Ok(())
            } else {
                Err(TaskError::NeedsHuman)
            }
        }
    }
}

/// Cancel and reassign: the creator or an admin, on a task that is not final.
fn check_creator_or_admin(task: &Task, actor: &Actor) -> Result<(), TaskError> {
    if task.creator != actor.principal && actor.role != Role::Admin {
        return Err(TaskError::NotAllowed);
    }
    if task.state.is_final() {
        return Err(TaskError::WrongState { state: task.state });
    }
    Ok(())
}

/// A bridge by role or by kind: it may create tasks but never claim or unblock them.
fn is_bridge(actor: &Actor) -> bool {
    actor.role == Role::Bridge || actor.kind == PrincipalKind::Bridge
}

fn check_lease(lease_ms: i64) -> Result<(), TaskError> {
    if (MIN_LEASE_MS..=MAX_LEASE_MS).contains(&lease_ms) {
        Ok(())
    } else {
        Err(TaskError::BadLease)
    }
}

/// True once `now_ms` is more than [`LEASE_GRACE_MS`] past the lease's end, or there is none.
fn lease_dead(task: &Task, now_ms: i64) -> bool {
    task.lease_expires_at_ms
        .is_none_or(|end| now_ms > end.saturating_add(LEASE_GRACE_MS))
}

fn changed(mut next: Task, event: Option<EventKind>, now_ms: i64) -> Transition {
    next.revision += 1;
    next.updated_at_ms = now_ms;
    Transition { task: next, event }
}

fn unchanged(task: &Task) -> Transition {
    Transition {
        task: task.clone(),
        event: None,
    }
}
