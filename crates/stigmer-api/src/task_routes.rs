//! Task routes (ADR 0023): create a batch, list, read one, claim the next (optionally waiting
//! for one) and act on a task.
//!
//! Every route answers in the board-route order (see `routes`): 404 for a board the caller may
//! not see, 403 from the authorizer, then the request's own errors. The JSON of a task is
//! `stigmer_core::task::Task`: its state and who holds it, never its brief, which is read through
//! the thread routes (the task id is the thread id). Task text, labels and notes are untrusted
//! data: no answer here repeats them, valid or not. Times come from the server clock
//! (`config.clock`), as for the security log.

mod act;
mod claim;
mod create;
mod read;

#[cfg(test)]
mod claim_tests;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::Router;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::error::Category;
use stigmer_core::task::{Actor, TaskError, TaskId, DEFAULT_LEASE_MS, MAX_LEASE_MS, MIN_LEASE_MS};
use stigmer_core::{CoreError, Label, MessageId};
use stigmer_store::{IdentityStore, Store, TaskStore};

use crate::admin_routes::body_bytes;
use crate::authz::{task_actor, Authenticated, Authorize};
use crate::error::{plain_core, ApiError, NO_SUCH_TASK};
use crate::routes::{author, AppState};

/// Routes behind the authentication middleware.
pub(crate) fn authenticated<S: Store + IdentityStore + TaskStore, A: Authorize>(
) -> Router<AppState<S, A>> {
    Router::new()
        .route(
            "/v1/boards/{board}/tasks",
            post(create::create::<S, A>).get(read::list::<S, A>),
        )
        .route("/v1/boards/{board}/tasks/claim", post(claim::claim::<S, A>))
        .route("/v1/boards/{board}/tasks/{id}", get(read::one::<S, A>))
        .route(
            "/v1/boards/{board}/tasks/{id}/{action}",
            post(act::act::<S, A>),
        )
}

/// A label as a request sends it; checked by `Label::new` into a plain refusal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelInput {
    key: String,
    value: String,
}

fn labels(raw: Vec<LabelInput>) -> Result<Vec<Label>, CoreError> {
    raw.into_iter()
        .map(|l| Label::new(&l.key, &l.value))
        .collect()
}

/// Who the request acts as. In local mode writes need `X-Stigmer-As`, as a post does.
fn actor<S, A>(
    state: &AppState<S, A>,
    who: &Authenticated,
    headers: &HeaderMap,
) -> Result<Actor, ApiError> {
    let mode = state.config.mode;
    Ok(task_actor(mode, who, author(mode, who, headers)?)?)
}

/// A task id from the path; one that cannot be an id is as unknown as any other.
fn task_id(raw: &str) -> Result<TaskId, ApiError> {
    MessageId::new(raw).map_err(|_| ApiError::not_found(NO_SUCH_TASK))
}

/// A lease in seconds as a request asks for it: the default when absent, else 30 s to 1 h.
fn lease_ms(seconds: Option<u64>) -> Result<i64, ApiError> {
    let Some(seconds) = seconds else {
        return Ok(DEFAULT_LEASE_MS);
    };
    match i64::try_from(seconds)
        .ok()
        .and_then(|s| s.checked_mul(1000))
    {
        Some(ms) if (MIN_LEASE_MS..=MAX_LEASE_MS).contains(&ms) => Ok(ms),
        _ => Err(TaskError::BadLease.into()),
    }
}

/// The JSON body, or a refusal that says where it went wrong but not what was sent (serde's own
/// messages quote the offending value, which may be task text). An empty body is `T::default()`
/// when `empty_ok`.
fn json_body<T: DeserializeOwned + Default>(
    body: Result<Bytes, BytesRejection>,
    empty_ok: bool,
) -> Result<T, ApiError> {
    let bytes = body_bytes(body)?;
    if empty_ok && bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(&bytes).map_err(|e| {
        let what = match e.classify() {
            Category::Data => "a field is missing, unknown or of the wrong type",
            Category::Syntax | Category::Eof | Category::Io => "not valid JSON",
        };
        ApiError::invalid_input(format!(
            "invalid body: {what} (line {}, column {})",
            e.line(),
            e.column()
        ))
    })
}

/// A `CoreError` from checking request input, answered without the input.
fn refused(err: CoreError) -> ApiError {
    plain_core(&err)
}
