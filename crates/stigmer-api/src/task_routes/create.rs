//! `POST /tasks`: create a batch of tasks, honouring `Idempotency-Key` like a post.

use std::collections::HashSet;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use stigmer_core::task::{NewTaskSpec, Task, TaskError, TaskRef};
use stigmer_core::{ChannelPath, CoreError, IdempotencyKey, MessageId, Principal};
use stigmer_store::{IdentityStore, Store, TaskStore};

use super::{actor, json_body, labels, refused, LabelInput};
use crate::admin_routes::now;
use crate::authz::{Action, Authenticated, Authorize};
use crate::error::ApiError;
use crate::routes::{authorize_board, idempotency_key, path_or_400, AppState};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CreateRequest {
    tasks: Vec<TaskInput>,
}

/// One task of a batch. `needs` names a task of the batch by its `key`, or an existing task by
/// its id; a key of the batch wins if both could match.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskInput {
    key: Option<String>,
    channel: String,
    text: String,
    #[serde(default)]
    labels: Vec<LabelInput>,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(rename = "for")]
    assignee: Option<String>,
}

#[derive(Serialize)]
pub(super) struct TasksResponse {
    pub(super) tasks: Vec<Task>,
}

/// 201 with the tasks in batch order. A retry with the same key and batch answers the same
/// tasks as they are now (and 201 again: the store does not say whether it replayed).
pub(super) async fn create<S: Store + IdentityStore + TaskStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<(StatusCode, Json<TasksResponse>), ApiError> {
    let board = authorize_board(&state, &who, Action::TaskCreate, &path_or_400(path)?).await?;
    let actor = actor(&state, &who, &headers)?;
    let key = idempotency_key(&headers)?
        .map(|raw| IdempotencyKey::new(&raw))
        .transpose()
        .map_err(refused)?;
    let req: CreateRequest = json_body(body, false)?;
    let specs = specs(req.tasks)?;
    let tasks = state
        .store
        .create_tasks(&board, &actor, specs, key, now(&state))
        .await?;
    Ok((StatusCode::CREATED, Json(TasksResponse { tasks })))
}

fn specs(inputs: Vec<TaskInput>) -> Result<Vec<NewTaskSpec>, ApiError> {
    let keys: HashSet<String> = inputs.iter().filter_map(|t| t.key.clone()).collect();
    inputs
        .into_iter()
        .enumerate()
        .map(|(index, input)| {
            spec(input, &keys).map_err(|source| TaskError::Invalid { index, source }.into())
        })
        .collect()
}

fn spec(input: TaskInput, keys: &HashSet<String>) -> Result<NewTaskSpec, CoreError> {
    let depends_on = input
        .needs
        .into_iter()
        .map(|need| {
            if keys.contains(&need) {
                return TaskRef::Key(need);
            }
            // Not a key of the batch: an id, else a key the batch check reports as unknown.
            match MessageId::new(&need) {
                Ok(id) => TaskRef::Id(id),
                Err(_) => TaskRef::Key(need),
            }
        })
        .collect();
    Ok(NewTaskSpec {
        key: input.key,
        channel: ChannelPath::new(&input.channel)?,
        text: input.text,
        labels: labels(input.labels)?,
        depends_on,
        assignee: input.assignee.as_deref().map(Principal::new).transpose()?,
    })
}
