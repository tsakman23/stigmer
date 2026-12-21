//! `GET /tasks` (a filtered, paged listing) and `GET /tasks/{id}`.

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use stigmer_core::task::{Task, TaskId, TaskState};
use stigmer_core::{parse_labels, ChannelPath, MessageId, Principal};
use stigmer_store::{Entity, IdentityStore, Store, StoreError, TaskFilter, TaskStore};

use super::create::TasksResponse;
use super::{refused, task_id};

use crate::authz::{Action, Authenticated, Authorize};
use crate::error::ApiError;
use crate::routes::{authorize_board, parse_limit, path_or_400, query_or_400, AppState};

const DEFAULT_LIST_LIMIT: u32 = 100;

/// Tasks oldest first. Query: `state` and `label` (`k=v`) may repeat (a task matches any of
/// the states and all of the labels), `channel` is a prefix, `for` an assignee, `limit`
/// (default 100, clamped to 1..=200 like the other read routes' limits) and `after` (the last task id of the previous page). Any other
/// parameter is refused, so a misspelled filter never silently lists everything.
pub(super) async fn list<S: Store + IdentityStore + TaskStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Vec<(String, String)>>, QueryRejection>,
) -> Result<Json<TasksResponse>, ApiError> {
    let board = authorize_board(&state, &who, Action::Read, &path_or_400(path)?).await?;
    let filter = filter(query_or_400(
        query,
        "state, channel, label, for, limit and after",
    )?)?;
    let tasks = match state.store.list_tasks(&board, &filter).await {
        // `after` is a paging parameter: one that names no task of the board is a bad request.
        Err(StoreError::NotFound {
            entity: Entity::Task,
            ..
        }) => return Err(bad_after()),
        other => other?,
    };
    Ok(Json(TasksResponse { tasks }))
}

fn filter(params: Vec<(String, String)>) -> Result<TaskFilter, ApiError> {
    let mut filter = TaskFilter {
        limit: DEFAULT_LIST_LIMIT,
        ..TaskFilter::default()
    };
    let mut labels = Vec::new();
    for (name, value) in params {
        match name.as_str() {
            "state" => filter.states.push(state(&value)?),
            "channel" => filter.channel_prefix = Some(ChannelPath::new(&value).map_err(refused)?),
            "label" => labels.push(value),
            "for" => filter.assignee = Some(Principal::new(&value).map_err(refused)?),
            "limit" => filter.limit = parse_limit(Some(&value), DEFAULT_LIST_LIMIT)?,
            "after" => filter.after = Some(after(&value)?),
            _ => {
                return Err(ApiError::invalid_input(
                    "unknown query parameter; use state, channel, label, for, limit or after",
                ))
            }
        }
    }
    filter.labels = parse_labels(&labels).map_err(refused)?;
    Ok(filter)
}

fn after(raw: &str) -> Result<TaskId, ApiError> {
    MessageId::new(raw).map_err(|_| bad_after())
}

fn bad_after() -> ApiError {
    ApiError::invalid_input("after must be the id of a task on this board")
}

fn state(raw: &str) -> Result<TaskState, ApiError> {
    TaskState::ALL
        .iter()
        .copied()
        .find(|s| s.as_str() == raw)
        .ok_or_else(|| {
            ApiError::invalid_input(
                "state must be waiting, ready, claimed, blocked, done, failed or cancelled",
            )
        })
}

pub(super) async fn one<S: Store + IdentityStore + TaskStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Task>, ApiError> {
    let (board, id) = path_or_400(path)?;
    let board = authorize_board(&state, &who, Action::Read, &board).await?;
    let task = state.store.get_task(&board, &task_id(&id)?).await?;
    Ok(Json(task))
}
