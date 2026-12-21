//! `POST /tasks/claim`: claim the oldest ready task that matches, waiting for one if asked.
//!
//! The wait follows ADR 0005, as the events long poll does: each pass reads the board's head
//! BEFORE it tries to claim, and if nothing was claimable it waits for the head to move past
//! that head. A task that becomes claimable after the head was read records an event above it
//! (`task.created`, `task.ready`, `task.released`, `task.expired`, `task.unblocked`,
//! `task.assigned`), so the wait returns at once and the next pass sees it; reading the head
//! after the attempt instead would let that event slip between the two and the wait sleep past
//! it. Each attempt is one store call in its own transaction; nothing is held while waiting.
//! The deadline is fixed once; a wake that claims nothing does not extend it.

use std::future::Future;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use stigmer_core::task::{Actor, Task};
use stigmer_core::{BoardId, ChannelPath, Cursor, IdempotencyKey, MAX_WAIT_SECS};
use stigmer_store::{IdentityStore, Store, StoreError, TaskFilter, TaskStore};
use tokio::sync::watch;
use tokio::time::Instant;

use super::{actor, json_body, labels, lease_ms, refused, LabelInput};
use crate::authz::{Action, Authenticated, Authorize};
use crate::config::Clock;
use crate::error::ApiError;
use crate::routes::{authorize_board, idempotency_key, path_or_400, AppState};
use crate::session_auth::{still_signed_in, CookieSession};
use crate::wait::{acquire_wait_slot, shutdown_changed};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ClaimRequest {
    #[serde(default)]
    filter: ClaimFilter,
    lease_seconds: Option<u64>,
    wait_seconds: Option<u64>,
}

/// Which tasks to consider; a plain filter, not a permission.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ClaimFilter {
    channel: Option<String>,
    #[serde(default)]
    labels: Vec<LabelInput>,
}

/// Always 200 with this shape, like the events read: `task` is null when nothing was claimable
/// within the wait (or the server is shutting down).
#[derive(Serialize)]
pub(super) struct ClaimResponse {
    task: Option<Task>,
}

/// A body may be empty (claim anything, default lease, no wait). An optional `Idempotency-Key`
/// names this claim attempt: asked again by the same caller while that claim's lease lives, it
/// answers the same task, unchanged (ADR 0023), so a client whose answer was cut off can retry. `wait_seconds` is capped at
/// `MAX_WAIT_SECS` like `timeout_s`; a request that may wait takes one of the open-wait slots
/// the events read uses, else 429.
pub(super) async fn claim<S: Store + IdentityStore + TaskStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    session: Option<Extension<CookieSession>>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<ClaimResponse>, ApiError> {
    let board = authorize_board(&state, &who, Action::TaskClaim, &path_or_400(path)?).await?;
    let actor = actor(&state, &who, &headers)?;
    let key = idempotency_key(&headers)?
        .map(|raw| IdempotencyKey::new(&raw))
        .transpose()
        .map_err(refused)?;
    let req: ClaimRequest = json_body(body, true)?;
    let filter = TaskFilter {
        channel_prefix: req
            .filter
            .channel
            .as_deref()
            .map(ChannelPath::new)
            .transpose()
            .map_err(refused)?,
        labels: labels(req.filter.labels).map_err(refused)?,
        ..TaskFilter::default()
    };
    let lease_ms = lease_ms(req.lease_seconds)?;
    let timeout = Duration::from_secs(req.wait_seconds.unwrap_or(0).min(MAX_WAIT_SECS));
    let _slot = acquire_wait_slot(&state.waits, &who, timeout)?;
    let (store, config, caller) = (&*state.store, &*state.config, &who);
    let session = session.as_ref().map(|Extension(s)| &s.id);
    let queue = StoreQueue {
        store,
        board: &board,
        actor: &actor,
        filter: &filter,
        lease_ms,
        key: key.as_ref(),
        clock: &config.clock,
    };
    let claimed = claim_waiting(&queue, state.shutdown.clone(), timeout, move || {
        still_signed_in(store, config, caller, session, (config.clock)())
    })
    .await?;
    match claimed {
        Claimed::Done(task) => Ok(Json(ClaimResponse {
            task: task.map(|t| *t),
        })),
        // The same 401 as any refused credential.
        Claimed::NoLongerAllowed => Err(ApiError::unauthorized()),
    }
}

/// What a claim wait works on: the board's head, one claim attempt, and the wait for the head
/// to move. A trait so the loop's order can be tested against a queue that races it.
pub(crate) trait Queue: Sync {
    fn head(&self) -> impl Future<Output = Result<Option<Cursor>, StoreError>> + Send;
    fn try_claim(&self) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send;
    fn wait_past(
        &self,
        after: Option<&Cursor>,
        timeout: Duration,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
}

struct StoreQueue<'a, S> {
    store: &'a S,
    board: &'a BoardId,
    actor: &'a Actor,
    filter: &'a TaskFilter,
    lease_ms: i64,
    /// Asked again at every attempt of a wait: a replay answers on the first.
    key: Option<&'a IdempotencyKey>,
    clock: &'a Clock,
}

impl<S: TaskStore> Queue for StoreQueue<'_, S> {
    fn head(&self) -> impl Future<Output = Result<Option<Cursor>, StoreError>> + Send {
        self.store.head(self.board)
    }

    fn try_claim(&self) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        let now_ms = (self.clock)();
        self.store.claim_next(
            self.board,
            self.actor,
            self.filter,
            self.lease_ms,
            now_ms,
            self.key,
        )
    }

    fn wait_past(
        &self,
        after: Option<&Cursor>,
        timeout: Duration,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        self.store.wait_past(self.board, after, timeout)
    }
}

#[derive(Debug)]
pub(crate) enum Claimed {
    /// The claimed task (boxed: it is large), or none within the wait.
    Done(Option<Box<Task>>),
    /// The caller stopped being allowed while the claim waited (`still_allowed` said no).
    NoLongerAllowed,
}

/// Tries to claim; with `timeout > 0` and nothing claimable, waits for the head to move and
/// tries again until the deadline or shutdown. After every wake `still_allowed` is asked before
/// the next attempt, so a credential revoked while the request waited claims nothing. Dropping
/// the future cancels the wait, so a client disconnect needs no cleanup.
pub(crate) async fn claim_waiting<Q, F, Fut>(
    queue: &Q,
    mut shutdown: watch::Receiver<bool>,
    timeout: Duration,
    mut still_allowed: F,
) -> Result<Claimed, StoreError>
where
    Q: Queue,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool, StoreError>>,
{
    let deadline = Instant::now() + timeout;
    loop {
        // The head first: see the module docs for why it must come before the attempt.
        let head = queue.head().await?;
        if let Some(task) = queue.try_claim().await? {
            return Ok(Claimed::Done(Some(Box::new(task))));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || *shutdown.borrow() {
            return Ok(Claimed::Done(None));
        }
        let shutting_down = tokio::select! {
            woke = queue.wait_past(head.as_ref(), remaining) => { woke?; false }
            () = shutdown_changed(&mut shutdown) => *shutdown.borrow(),
        };
        // The server is going away: answer at once rather than claim a task nobody will work.
        if shutting_down {
            return Ok(Claimed::Done(None));
        }
        if !still_allowed().await? {
            return Ok(Claimed::NoLongerAllowed);
        }
    }
}
