//! Storage for tasks (ADR 0023): a thread plus a record that one worker at a time claims.
//!
//! The store never decides a transition itself. It reads the task, asks
//! [`stigmer_core::task`] (`transition`, `expire`, `dependent_move`, `check_batch`) what
//! happens, and writes the result with its events in one transaction under the board lock.

use std::future::Future;

use stigmer_core::task::{Actor, BlockReason, NewTaskSpec, Task, TaskAction, TaskId, TaskState};
use stigmer_core::Principal;
use stigmer_core::{check_text_and_labels, BoardId, ChannelPath, CoreError, IdempotencyKey, Label};

use crate::{SecurityEvent, Store, StoreError};

/// The most tasks one listing returns; a larger limit is clamped to this.
pub const TASK_LIST_MAX_LIMIT: u32 = 200;

/// Which tasks a listing or a claim looks at. Every condition that is set must hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskFilter {
    /// Tasks in one of these states; empty means any. `claim_next` looks only at ready tasks.
    pub states: Vec<TaskState>,
    /// Tasks in a channel under this prefix (whole path segments).
    pub channel_prefix: Option<ChannelPath>,
    /// Tasks whose brief carries every one of these labels.
    pub labels: Vec<Label>,
    /// Tasks for this assignee.
    pub assignee: Option<Principal>,
    /// `list_tasks` only: the last task of the previous page.
    pub after: Option<TaskId>,
    /// `list_tasks` only: clamped to 1..=[`TASK_LIST_MAX_LIMIT`].
    pub limit: u32,
}

/// The task state a backend stored as `raw`; an unknown name is a `Backend` error.
pub fn parse_task_state(raw: &str) -> Result<TaskState, StoreError> {
    TaskState::ALL
        .iter()
        .copied()
        .find(|s| s.as_str() == raw)
        .ok_or_else(|| StoreError::Backend(format!("unknown task state {raw:?}")))
}

/// The block reason a backend stored as `raw`; an unknown name is a `Backend` error.
pub fn parse_block_reason(raw: &str) -> Result<BlockReason, StoreError> {
    BlockReason::ALL
        .iter()
        .copied()
        .find(|r| r.as_str() == raw)
        .ok_or_else(|| StoreError::Backend(format!("unknown block reason {raw:?}")))
}

/// A note posted with an action: a reply by the actor in the task's thread, with the limits of a
/// message. Build it with [`NewNote::new`], so it is always valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNote {
    text: String,
    labels: Vec<Label>,
}

impl NewNote {
    /// Checks the text and labels by the message rules.
    pub fn new(text: String, labels: Vec<Label>) -> Result<Self, CoreError> {
        check_text_and_labels(&text, &labels)?;
        Ok(Self { text, labels })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn labels(&self) -> &[Label] {
        &self.labels
    }

    /// The text and labels, for the backend that posts the note.
    pub fn into_parts(self) -> (String, Vec<Label>) {
        (self.text, self.labels)
    }
}

/// What `act` is asked to do: the action, its optional note and, for an admin acting on a task
/// that is not theirs, the security log row (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskChange {
    pub action: TaskAction,
    pub note: Option<NewNote>,
    pub audit: Option<SecurityEvent>,
}

impl TaskChange {
    /// An action with no note and no audit row.
    pub fn plain(action: TaskAction) -> Self {
        Self {
            action,
            note: None,
            audit: None,
        }
    }
}

/// Storage for tasks. Every backend meets the shared conformance suite.
///
/// **Who is acting.** The caller passes the [`Actor`] its credential proves (principal, kind and
/// role); the store trusts it, as `post` trusts its author, and does not look the actor up. A
/// member removed mid-claim simply cannot act any more (their token is revoked) and the claim
/// runs out (P5). A removed member's ready tasks stay assigned to them, unclaimable, until an
/// admin reassigns them.
///
/// **Named assignees** (create, and `TaskAction::Assign`) are checked by the store, inside the
/// transaction, against the board's members: in network mode the assignee must be a current
/// member of the board who may claim (not a bridge by role or by kind), else
/// `TaskError::BadAssignee`. In local mode there are no members, every caller is trusted as the
/// instance admin, and any principal name is accepted: a name nobody uses leaves the task
/// unclaimable until a caller acts under that name or the task is reassigned.
///
/// **Time.** `now_ms` is the server's clock; leases, expiry and the event times use it.
///
/// **Writes.** Every write runs in one transaction that takes the board lock first, refuses an
/// archived board with `Conflict(BoardArchived)` before anything else (P4) and an unknown board
/// with `NotFound` (`Entity::Board`); a task id that is not a task of the board is `NotFound`
/// (`Entity::Task`). A refusal by the task rules is `StoreError::Task` and writes nothing.
/// Each task event names the task as `message_id` and `thread_id`, its channel, and the actor;
/// an expiry names the holder whose lease ran out. A write that records events wakes waiters as
/// a post does. Reads work on archived boards.
pub trait TaskStore: Store {
    /// Creates a batch for `actor`. The board is checked first (unknown or archived), then the
    /// batch (`check_batch`). For each spec, in order: posts the
    /// brief as a new thread by the actor (`thread.created`), records the task waiting
    /// (`task.created`), then `task.ready` if `dependent_move` says so. Dependencies by key name
    /// tasks of the batch; by id, a task of this board that has not ended failed or cancelled
    /// (else `BadDependency`). The board's open tasks plus the batch may not pass
    /// `MAX_OPEN_TASKS`. With `key`, a retry by the same creator on the same board with the same
    /// batch returns the tasks as they are now and writes nothing (no event, no sequence number);
    /// a different batch is `Conflict(IdempotencyKeyReused)`. Returns the tasks in batch order.
    fn create_tasks(
        &self,
        board: &BoardId,
        actor: &Actor,
        specs: Vec<NewTaskSpec>,
        key: Option<IdempotencyKey>,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send;

    /// The task `id` of `board`.
    fn get_task(
        &self,
        board: &BoardId,
        id: &TaskId,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send;

    /// Tasks matching `filter`, oldest first (creation order, never wall-clock time). An
    /// `after` that is not a task of the board is `NotFound` (`Entity::Task`).
    fn list_tasks(
        &self,
        board: &BoardId,
        filter: &TaskFilter,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send;

    /// Never waits. A bridge (by role or kind) is refused with `BridgeCannotClaim` before the
    /// queue is read, so it learns nothing about it. Otherwise, in one transaction: first expires
    /// every overdue claim on the board
    /// (`expire`, recording `task.expired`, or `task.blocked` on the third), then claims the
    /// oldest ready task that matches `filter` and is for nobody or for the actor
    /// (`task.claimed`). `None` when there is none.
    ///
    /// A claim with nothing to do (no ready task it may claim, no lease past its grace) may
    /// answer `None` from a look without the board lock, so idle claim waiters do not queue the
    /// board's writers (what that saves depends on the backend: see each one's `claim_next`).
    /// Such a look can only be stale in a way a waiter recovers from: anything
    /// that makes a task claimable records an event, which wakes a wait on the head read before
    /// the claim (ADR 0005).
    ///
    /// **With `key`** (audit item 9): if the actor holds a claim on the board taken with this
    /// key whose lease is not dead (not past its end plus the grace), that task is returned as
    /// stored, with no event, no new epoch and no longer lease, from the look without the lock.
    /// Otherwise the claim goes on as above and the key is recorded on the task it claims. A
    /// later claim of the task drops the key. Another actor's key never matches.
    fn claim_next(
        &self,
        board: &BoardId,
        actor: &Actor,
        filter: &TaskFilter,
        lease_ms: i64,
        now_ms: i64,
        key: Option<&IdempotencyKey>,
    ) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send;

    /// Applies `change.action` by `actor` to task `id`, in one transaction: an overdue claim on
    /// it is expired first; then `transition` decides. When it records an event, also in order:
    /// the note as a reply by the actor (`message.replied`), the audit row, and, if the task just
    /// ended, `dependent_move` for each waiting dependent (`task.ready` or `task.blocked`). A
    /// heartbeat or a replay records nothing and posts no note. The store fills
    /// `TaskAction::Unblock`'s dependency states itself; what the caller passes is ignored.
    ///
    /// A refused action (`StoreError::Task`) writes nothing of its own: no note, no audit row.
    /// If this call expired the task's claim first, that expiry still commits (its event, the
    /// head, the waiters woken) before the refusal is returned, so a late worker's refused
    /// heartbeat or complete leaves the task expired. Any other error rolls everything back.
    fn act(
        &self,
        board: &BoardId,
        id: &TaskId,
        actor: &Actor,
        change: TaskChange,
        now_ms: i64,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send;

    /// Expires every overdue claim on every board that is not archived, as `claim_next` does
    /// first, and returns the tasks it changed. Each board in its own transaction: a board that
    /// fails does not stop the others (their expiries commit and wake waiters), and the first
    /// failure is returned after the rest are done.
    fn expire_overdue(
        &self,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<(BoardId, TaskId)>, StoreError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_states_and_reasons_parse_back_and_unknown_ones_are_backend_errors() {
        for state in TaskState::ALL {
            assert_eq!(parse_task_state(state.as_str()), Ok(*state));
        }
        for reason in BlockReason::ALL {
            assert_eq!(parse_block_reason(reason.as_str()), Ok(*reason));
        }
        assert_eq!(
            parse_task_state("Ready"),
            Err(StoreError::Backend("unknown task state \"Ready\"".into()))
        );
        assert_eq!(
            parse_block_reason("later"),
            Err(StoreError::Backend("unknown block reason \"later\"".into()))
        );
    }

    #[test]
    fn a_note_follows_the_message_rules() {
        assert!(NewNote::new("done".into(), vec![]).is_ok());
        assert_eq!(
            NewNote::new(String::new(), vec![]),
            Err(CoreError::EmptyText)
        );
        assert!(NewNote::new("x".repeat(10_001), vec![]).is_err());
        let note = NewNote::new("ok".into(), vec![Label::new("k", "v").unwrap()]).unwrap();
        assert_eq!((note.text(), note.labels().len()), ("ok", 1));
    }
}
