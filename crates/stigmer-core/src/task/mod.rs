//! Tasks: a thread plus a state that one worker at a time claims under a lease (ADR 0023).
//!
//! Everything here is pure. A store reads a task, asks [`transition`] or [`expire`] what
//! happens, and writes the new task and its event in one transaction under the board lock.
//! [`transition`] is the single place that decides who may do what to a task.

mod batch;
mod rules;

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod block_tests;
#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{ChannelPath, CoreError, EventKind, Label, MessageId, Principal, PrincipalKind, Role};

pub use batch::{batch_fingerprint, check_batch, NewTaskSpec, TaskRef};
pub use rules::{check_claimer, dependent_move, expire, transition};

/// A task's id is the id of its thread's root message, the brief.
pub type TaskId = MessageId;

/// Lease when a claim does not ask for one: 5 minutes.
pub const DEFAULT_LEASE_MS: i64 = 5 * 60_000;
/// Shortest lease a claim or heartbeat may ask for: 30 seconds.
pub const MIN_LEASE_MS: i64 = 30_000;
/// Longest lease a claim or heartbeat may ask for: 1 hour.
pub const MAX_LEASE_MS: i64 = 60 * 60_000;
/// A lease counts as ended only this long after its stated end, so a replica whose clock runs a
/// little ahead never expires another replica's fresh lease.
pub const LEASE_GRACE_MS: i64 = 5_000;
/// Expiries after which a task is blocked for a person (`expired_too_often`).
pub const MAX_EXPIRIES: u32 = 3;
/// A runner heartbeats every lease / this.
pub const HEARTBEAT_DIVISOR: i64 = 5;
/// Longest brief or note, in characters: the message limit.
pub const MAX_TASK_TEXT_CHARS: usize = crate::MAX_MESSAGE_CHARS;
/// Most labels on a task: the message limit.
pub const MAX_TASK_LABELS: usize = crate::MAX_LABELS;
/// Most dependencies of one task.
pub const MAX_DEPENDENCIES: usize = 32;
/// Most tasks in one create call.
pub const MAX_BATCH: usize = 100;
/// Most open (not final) tasks on one board, checked in the board lock at creation.
pub const MAX_OPEN_TASKS: usize = 1_000;
/// Longest key naming a task inside a batch.
pub const MAX_TASK_KEY_CHARS: usize = 64;

/// Where a task is in its life. Done, failed and cancelled are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// A dependency is not done yet.
    Waiting,
    Ready,
    Claimed,
    /// Needs someone; see [`BlockReason`].
    Blocked,
    Done,
    Failed,
    Cancelled,
}

impl TaskState {
    pub const ALL: &'static [TaskState] = &[
        TaskState::Waiting,
        TaskState::Ready,
        TaskState::Claimed,
        TaskState::Blocked,
        TaskState::Done,
        TaskState::Failed,
        TaskState::Cancelled,
    ];

    /// True for done, failed and cancelled: nothing changes the task any more.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            TaskState::Done | TaskState::Failed | TaskState::Cancelled
        )
    }

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Waiting => "waiting",
            TaskState::Ready => "ready",
            TaskState::Claimed => "claimed",
            TaskState::Blocked => "blocked",
            TaskState::Done => "done",
            TaskState::Failed => "failed",
            TaskState::Cancelled => "cancelled",
        }
    }
}

/// Why a task is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockReason {
    /// The worker asked a question.
    NeedsInput,
    /// The worker asked for approval; only a person can clear it.
    AwaitingApproval,
    /// The lease ran out [`MAX_EXPIRIES`] times.
    ExpiredTooOften,
    /// A dependency ended failed or cancelled.
    DependencyFailed,
}

impl BlockReason {
    pub const ALL: &'static [BlockReason] = &[
        BlockReason::NeedsInput,
        BlockReason::AwaitingApproval,
        BlockReason::ExpiredTooOften,
        BlockReason::DependencyFailed,
    ];

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            BlockReason::NeedsInput => "needs_input",
            BlockReason::AwaitingApproval => "awaiting_approval",
            BlockReason::ExpiredTooOften => "expired_too_often",
            BlockReason::DependencyFailed => "dependency_failed",
        }
    }
}

/// A task record. The brief is the thread's root message; this holds only the state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub channel: ChannelPath,
    pub state: TaskState,
    /// Set exactly when `state` is blocked.
    pub block_reason: Option<BlockReason>,
    pub creator: Principal,
    pub creator_kind: PrincipalKind,
    /// The only principal who may claim it, when set.
    pub assignee: Option<Principal>,
    /// Who holds (or last held) claim number `claim_epoch`. The claim is live only while
    /// `state` is claimed.
    pub claimed_by: Option<Principal>,
    /// Rises by one on every claim and on nothing else: the fencing token.
    pub claim_epoch: u64,
    /// Set exactly when `state` is claimed.
    pub lease_expires_at_ms: Option<i64>,
    /// Lease expiries since the last unblock by a person.
    pub expiries: u32,
    pub depends_on: Vec<TaskId>,
    pub labels: Vec<Label>,
    /// Rises by one on every change.
    pub revision: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl Task {
    /// The principal a lease expiry names: whoever holds (or last held) the claim, else the
    /// creator.
    pub fn holder(&self) -> &Principal {
        self.claimed_by.as_ref().unwrap_or(&self.creator)
    }
}

/// Who is acting, as the credential says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub principal: Principal,
    pub kind: PrincipalKind,
    pub role: Role,
}

/// Something an actor asks to do to a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskAction {
    Claim {
        lease_ms: i64,
    },
    Heartbeat {
        epoch: u64,
        lease_ms: i64,
    },
    Complete {
        epoch: u64,
    },
    Fail {
        epoch: u64,
    },
    /// Only `needs_input` and `awaiting_approval`; the others are the system's.
    Block {
        epoch: u64,
        reason: BlockReason,
    },
    Release {
        epoch: u64,
    },
    /// `dependencies`: the current state of each of the task's dependencies, read by the store
    /// in the same transaction. One it leaves out counts as not done.
    Unblock {
        dependencies: Vec<(TaskId, TaskState)>,
    },
    Cancel,
    Assign {
        to: Option<Principal>,
    },
}

/// The task after an action, and the event to append (none for a heartbeat or a replay).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub task: Task,
    pub event: Option<EventKind>,
}

/// Why a task action or batch was refused. Messages never repeat task text or keys.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskError {
    #[error("you may not do that to this task")]
    NotAllowed,
    #[error("the task is already claimed")]
    AlreadyClaimed,
    #[error("your claim on this task has ended or was taken over")]
    StaleClaim,
    #[error("the task is {}, which does not allow that", .state.as_str())]
    WrongState { state: TaskState },
    #[error("only a person can clear this block")]
    NeedsHuman,
    #[error("a bridge cannot claim tasks")]
    BridgeCannotClaim,
    #[error("a lease must be between 30 seconds and 1 hour")]
    BadLease,
    #[error("a worker can block a task only with needs_input or awaiting_approval")]
    BadBlockReason,
    #[error("a batch must hold at least one task")]
    EmptyBatch,
    #[error("too many {what} (max {max})")]
    TooMany { what: &'static str, max: usize },
    #[error("task {index} of the batch: a key is 1 to 64 characters of a-z, 0-9, '.', '_' or '-'")]
    BadKey { index: usize },
    #[error("task {index} of the batch reuses a key")]
    DuplicateKey { index: usize },
    #[error("task {index} of the batch depends on a key that is not in the batch")]
    UnknownKey { index: usize },
    #[error("task {index} of the batch depends on itself")]
    SelfDependency { index: usize },
    #[error("task {index} of the batch names a dependency twice")]
    DuplicateDependency { index: usize },
    #[error("the dependencies in the batch form a cycle")]
    Cycle,
    #[error(
        "task {index} of the batch depends on a task that is not on this board or ended failed or \
         cancelled"
    )]
    BadDependency { index: usize },
    #[error("a task can be assigned only to a current member of the board who may claim tasks")]
    BadAssignee,
    #[error("task {index} of the batch: {source}")]
    Invalid { index: usize, source: CoreError },
}
