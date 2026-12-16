//! `POST /tasks/{id}/{action}`: heartbeat, complete, fail, block, release, unblock, cancel or
//! assign. Body fields: `epoch` (the claim epoch, for the holder's actions), `note` (posted as
//! a reply in the task's thread, with the limits of a message; every action but heartbeat),
//! `reason` (block: `needs_input` or `awaiting_approval`), `lease_seconds` (heartbeat) and
//! `to` (assign: a principal name, or null to clear). A field the action does not take is
//! refused, so a misspelled request never half-applies.

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use serde::{Deserialize, Deserializer};
use stigmer_core::task::{Actor, BlockReason, Task, TaskAction, TaskError, TaskId};
use stigmer_core::{BoardId, Principal, Role};
use stigmer_store::{
    IdentityStore, Mode, NewNote, SecurityEvent, SecurityEventKind, Store, TaskChange, TaskStore,
};

use super::{actor, json_body, lease_ms, refused, task_id};
use crate::admin_routes::{now, ClientSource};
use crate::audit::Audit;
use crate::authz::{Action, Authenticated, Authorize};
use crate::error::ApiError;
use crate::ratelimit::Source;
use crate::routes::{authorize_board, path_or_400, AppState};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ActRequest {
    epoch: Option<u64>,
    note: Option<String>,
    reason: Option<String>,
    lease_seconds: Option<u64>,
    /// Absent is `None`; `null` is `Some(None)` (clear the assignee).
    #[serde(default, deserialize_with = "present")]
    to: Option<Option<String>>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Heartbeat,
    Complete,
    Fail,
    Block,
    Release,
    Unblock,
    Cancel,
    Assign,
}

impl Verb {
    fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "heartbeat" => Verb::Heartbeat,
            "complete" => Verb::Complete,
            "fail" => Verb::Fail,
            "block" => Verb::Block,
            "release" => Verb::Release,
            "unblock" => Verb::Unblock,
            "cancel" => Verb::Cancel,
            "assign" => Verb::Assign,
            _ => return None,
        })
    }

    /// The holder's actions need the right to claim (never a bridge); the others are open to
    /// anyone who may create tasks, and the task rules decide (creator, admin, person).
    fn authz(self) -> Action {
        if self.is_holder() {
            Action::TaskClaim
        } else {
            Action::TaskCreate
        }
    }

    /// The actions of the worker holding the claim, which present its epoch.
    fn is_holder(self) -> bool {
        match self {
            Verb::Heartbeat | Verb::Complete | Verb::Fail | Verb::Block | Verb::Release => true,
            Verb::Unblock | Verb::Cancel | Verb::Assign => false,
        }
    }

    /// The security log row an admin's change to a task that is not theirs writes (ADR 0014).
    fn audited(self) -> Option<SecurityEventKind> {
        match self {
            Verb::Unblock => Some(SecurityEventKind::TaskUnblocked),
            Verb::Cancel => Some(SecurityEventKind::TaskCancelled),
            Verb::Assign => Some(SecurityEventKind::TaskReassigned),
            _ => None,
        }
    }
}

/// 200 with the task as it is after the action (a heartbeat or a replay changes nothing else).
pub(super) async fn act<S: Store + IdentityStore + TaskStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    ClientSource(source): ClientSource,
    path: Result<Path<(String, String, String)>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Task>, ApiError> {
    let (board, id, verb) = path_or_400(path)?;
    // An unknown action is an unknown route, before anything about the board.
    let verb = Verb::parse(&verb).ok_or_else(|| ApiError::not_found("no such route"))?;
    let board = authorize_board(&state, &who, verb.authz(), &board).await?;
    let actor = actor(&state, &who, &headers)?;
    let id = task_id(&id)?;
    let req: ActRequest = json_body(body, true)?;
    let (action, note) = action(verb, req)?;
    let audit = match verb.audited() {
        Some(kind) if needs_audit(state.config.mode, &actor) => {
            audit_row(&state, &board, &id, &actor, kind, source).await?
        }
        _ => None,
    };
    let change = TaskChange {
        action,
        note,
        audit,
    };
    let task = state
        .store
        .act(&board, &id, &actor, change, now(&state))
        .await?;
    Ok(Json(task))
}

/// Only network mode keeps a security log of who did what; in local mode every caller is the
/// admin.
fn needs_audit(mode: Mode, actor: &Actor) -> bool {
    mode == Mode::Network && actor.role == Role::Admin
}

/// The row for an admin acting on a task they did not create; none for their own task. The
/// creator never changes, so reading it before the write is safe.
async fn audit_row<S: TaskStore, A>(
    state: &AppState<S, A>,
    board: &BoardId,
    id: &TaskId,
    actor: &Actor,
    kind: SecurityEventKind,
    source: Source,
) -> Result<Option<SecurityEvent>, ApiError> {
    let task = state.store.get_task(board, id).await?;
    if task.creator == actor.principal {
        return Ok(None);
    }
    let audit = Audit {
        at_ms: now(state),
        source,
        by: &actor.principal,
    };
    Ok(Some(audit.task_changed(kind, board, id)))
}

fn action(verb: Verb, req: ActRequest) -> Result<(TaskAction, Option<NewNote>), ApiError> {
    let ActRequest {
        epoch,
        note,
        reason,
        lease_seconds,
        to,
    } = req;
    only(
        verb,
        "lease_seconds",
        lease_seconds.is_some(),
        Verb::Heartbeat,
    )?;
    only(verb, "reason", reason.is_some(), Verb::Block)?;
    only(verb, "to", to.is_some(), Verb::Assign)?;
    if !verb.is_holder() && epoch.is_some() {
        return Err(ApiError::invalid_input(
            "epoch does not apply to this action",
        ));
    }
    if verb == Verb::Heartbeat && note.is_some() {
        return Err(ApiError::invalid_input("a heartbeat takes no note"));
    }
    let epoch = || epoch.ok_or_else(|| ApiError::invalid_input("epoch is required"));
    let action = match verb {
        Verb::Heartbeat => TaskAction::Heartbeat {
            epoch: epoch()?,
            lease_ms: lease_ms(lease_seconds)?,
        },
        Verb::Complete => TaskAction::Complete { epoch: epoch()? },
        Verb::Fail => TaskAction::Fail { epoch: epoch()? },
        Verb::Release => TaskAction::Release { epoch: epoch()? },
        Verb::Block => TaskAction::Block {
            epoch: epoch()?,
            reason: block_reason(reason.as_deref())?,
        },
        // The store fills in the dependencies' states.
        Verb::Unblock => TaskAction::Unblock {
            dependencies: Vec::new(),
        },
        Verb::Cancel => TaskAction::Cancel,
        Verb::Assign => {
            let to =
                to.ok_or_else(|| ApiError::invalid_input("to is required (a name or null)"))?;
            TaskAction::Assign {
                to: to
                    .as_deref()
                    .map(Principal::new)
                    .transpose()
                    .map_err(refused)?,
            }
        }
    };
    let note = note
        .map(|text| NewNote::new(text, Vec::new()))
        .transpose()
        .map_err(refused)?;
    Ok((action, note))
}

/// Refuses `field` unless the action is `owner`.
fn only(verb: Verb, field: &str, sent: bool, owner: Verb) -> Result<(), ApiError> {
    if sent && verb != owner {
        return Err(ApiError::invalid_input(format!(
            "{field} does not apply to this action"
        )));
    }
    Ok(())
}

/// A worker may block only with `needs_input` or `awaiting_approval`; the other reasons are the
/// system's and never come from a client.
fn block_reason(raw: Option<&str>) -> Result<BlockReason, ApiError> {
    match raw {
        Some("needs_input") => Ok(BlockReason::NeedsInput),
        Some("awaiting_approval") => Ok(BlockReason::AwaitingApproval),
        _ => Err(TaskError::BadBlockReason.into()),
    }
}
