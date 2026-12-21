//! Route handlers: thin glue that resolves the board, authorizes, then calls the store.
//!
//! Every board route answers in the same order: 401 (from the authentication middleware), then
//! 404 when the board is outside the credential's scope or does not exist, then 403 when the
//! authorizer refuses, and only then anything about the request itself.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::Deserialize;
use stigmer_core::{
    BoardId, BoardInfo, ChannelPath, ErrorCode, MessageId, NewMessage, Posted, Principal, Target,
};
use stigmer_store::{
    CredentialScope, IdentityStore, Mode, SecurityEvent, Store, StoreError, TaskStore,
};
use tokio::sync::watch;

use crate::admin_routes::{self, body_bytes};
use crate::auth::{authenticate, require_peer, PeerGuard, StampFailures};
use crate::authz::{Action, Authenticated, Authorize, Scope};
use crate::body_deadline::limit_body_idle;
use crate::config::ApiConfig;
use crate::error::ApiError;
use crate::host_guard::{require_allowed_host, AllowedHosts};
use crate::join_routes;
use crate::ratelimit::FailureLimiter;
use crate::read_routes;
use crate::session_routes;
use crate::task_routes;
use crate::viewer;
use crate::wait::WaitSlots;

/// Largest accepted request body.
const MAX_BODY_BYTES: usize = 256 * 1024;
const ANONYMOUS: &str = "anonymous";

pub(crate) struct AppState<S, A> {
    pub(crate) store: Arc<S>,
    pub(crate) authz: A,
    pub(crate) shutdown: watch::Receiver<bool>,
    pub(crate) config: Arc<ApiConfig>,
    pub(crate) auth_failures: Arc<FailureLimiter>,
    /// Join attempts per source: its own budget, separate from failed authentications.
    pub(crate) joins: Arc<FailureLimiter>,
    pub(crate) waits: Arc<WaitSlots>,
    /// Failed last-use stamps, reported at most once a minute (ADR 0024).
    pub(crate) stamp_failures: Arc<StampFailures>,
}

// Manual impl: deriving would demand `S: Clone`, and the store sits behind an `Arc`.
impl<S, A: Clone> Clone for AppState<S, A> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            authz: self.authz.clone(),
            shutdown: self.shutdown.clone(),
            config: Arc::clone(&self.config),
            auth_failures: Arc::clone(&self.auth_failures),
            joins: Arc::clone(&self.joins),
            waits: Arc::clone(&self.waits),
            stamp_failures: Arc::clone(&self.stamp_failures),
        }
    }
}

/// Builds the board's HTTP router. Flipping `shutdown` to `true` ends every pending wait.
///
/// `config.mode` decides authentication; pass `AllowAll` in local mode and `RoleAuthorize` in
/// network mode.
pub fn router<S: Store + IdentityStore + TaskStore, A: Authorize>(
    store: Arc<S>,
    authz: A,
    shutdown: watch::Receiver<bool>,
    config: ApiConfig,
) -> Router {
    let allowed_hosts = AllowedHosts::new(&config.allowed_hosts);
    let body_read_timeout = config.limits.body_read_timeout;
    let peer_guard =
        (config.mode == Mode::Network).then(|| PeerGuard::new(Arc::clone(&config.warn)));
    let state = AppState {
        store,
        authz,
        shutdown,
        auth_failures: Arc::new(FailureLimiter::new(
            config.limits.auth_failures_per_minute,
            config.limits.max_tracked_sources,
        )),
        joins: Arc::new(FailureLimiter::new(
            config.limits.join_per_minute,
            config.limits.max_tracked_sources,
        )),
        waits: Arc::new(WaitSlots::new(
            config.limits.max_waits,
            config.limits.max_waits_per_credential,
        )),
        stamp_failures: Arc::new(StampFailures::new()),
        config: Arc::new(config),
    };
    let board_routes = Router::new()
        .merge(admin_routes::authenticated::<S, A>())
        .merge(join_routes::authenticated::<S, A>())
        .merge(read_routes::authenticated::<S, A>())
        .merge(session_routes::authenticated::<S, A>())
        .merge(task_routes::authenticated::<S, A>())
        .route("/v1/boards/{board}/messages", post(post_message::<S, A>))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            authenticate::<S, A>,
        ));
    // The admin routes (boards, members, invites, tokens, whoami) and `GET`/`DELETE /v1/session`
    // join the authenticated group; `POST /v1/join` and `POST /v1/session` are the open routes
    // besides health, behind the host guard and each with its rate limit. The viewer's page and
    // files (ADR 0019) are open too, behind the same guards.
    // Request order: in network mode a request without the peer address is refused first (500);
    // then the host guard refuses foreign Host/Origin first; then, on board
    // routes only, the authentication layer answers 429 -> 401; then each handler answers 404
    // (board not visible) -> 403 (authorizer) -> the request's own errors. Health checks are
    // open, and the unknown-route 404 and wrong-method 405 fallbacks are unauthenticated by
    // design: they reveal only the public shape of the routes.
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz::<S, A>))
        .merge(board_routes)
        .merge(join_routes::open::<S, A>())
        .merge(session_routes::open::<S, A>())
        .merge(viewer::routes())
        .fallback(unknown_route)
        .method_not_allowed_fallback(wrong_method)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(axum::middleware::from_fn_with_state(
            body_read_timeout,
            limit_body_idle,
        ))
        .layer(axum::middleware::from_fn_with_state(
            allowed_hosts,
            require_allowed_host,
        ))
        .with_state(state);
    // Outermost in network mode: without the peer address nothing else can be judged.
    match peer_guard {
        Some(guard) => app.layer(axum::middleware::from_fn_with_state(guard, require_peer)),
        None => app,
    }
}

impl<S: IdentityStore, A> AppState<S, A> {
    /// Appends `event`, which records no mutation (a failed authentication, a rate-limited
    /// request), to the security log. A failed write does not fail the request: it is reported
    /// through `config.warn` with the event's kind, board and principal only (never its detail,
    /// which may name a source). Mutations never come here: the store writes their rows in the
    /// mutation's own transaction.
    pub(crate) async fn audit_best_effort(&self, event: SecurityEvent) {
        let line = format!(
            "security log write failed: kind={} board={} principal={}",
            event.kind,
            event.board.as_ref().map_or("-", BoardId::as_str),
            event.principal.as_deref().unwrap_or("-"),
        );
        if self.store.log_security(event).await.is_err() {
            (self.config.warn)(&line);
        }
    }
}

async fn unknown_route() -> ApiError {
    ApiError::not_found("no such route")
}

async fn wrong_method() -> ApiError {
    ApiError::new(ErrorCode::MethodNotAllowed, "method not allowed")
}

async fn healthz() -> &'static str {
    "ok"
}

async fn readyz<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
) -> (StatusCode, &'static str) {
    match state.store.head(&BoardId::main()).await {
        Ok(_) => (StatusCode::OK, "ok"),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "store unavailable"),
    }
}

/// The board named in the path, if the caller may know it exists.
///
/// A board credential only ever sees its own board: any other name, existing or not, is the same
/// 404 without the store being asked. The instance credential and local mode see every board
/// the store has.
pub(crate) async fn visible_board<S: Store>(
    store: &S,
    who: &Authenticated,
    raw: &str,
) -> Result<BoardId, ApiError> {
    visible_board_info(store, who, raw)
        .await
        .map(|(board, _)| board)
}

/// Like `visible_board`, and also the board's info when resolving it had to read it (the
/// instance credential and local mode), so the caller need not look it up again.
pub(crate) async fn visible_board_info<S: Store>(
    store: &S,
    who: &Authenticated,
    raw: &str,
) -> Result<(BoardId, Option<BoardInfo>), ApiError> {
    let no_such_board = || ApiError::not_found("no such board");
    let board = BoardId::new(raw).map_err(|_| no_such_board())?;
    match &who.scope {
        CredentialScope::Board(own) if *own == board => Ok((board, None)),
        CredentialScope::Board(_) => Err(no_such_board()),
        CredentialScope::Instance => match store.get_board(&board).await {
            Ok(info) => Ok((board, Some(info))),
            Err(StoreError::NotFound { .. }) => Err(no_such_board()),
            Err(err) => Err(err.into()),
        },
    }
}

/// The board as an authorization scope. M1 never narrows a check to a channel.
pub(crate) fn board_scope(board: &BoardId) -> Scope<'_> {
    Scope::Board {
        board,
        channel: None,
    }
}

/// Resolves the path's board for `who` and checks `action` on it: 404, then 403.
pub(crate) async fn authorize_board<S: Store, A: Authorize>(
    state: &AppState<S, A>,
    who: &Authenticated,
    action: Action,
    raw: &str,
) -> Result<BoardId, ApiError> {
    let board = visible_board(&*state.store, who, raw).await?;
    state.authz.check(who, action, &board_scope(&board)).await?;
    Ok(board)
}

fn principal_header(headers: &HeaderMap) -> Result<Option<Principal>, ApiError> {
    let Some(value) = headers.get("x-stigmer-as") else {
        return Ok(None);
    };
    let raw = value
        .to_str()
        .map_err(|_| ApiError::invalid_input("X-Stigmer-As is not valid text"))?;
    Ok(Some(Principal::new(raw)?))
}

/// The caller of a read in local mode: the `X-Stigmer-As` principal, else `anonymous`.
pub(crate) fn reader(headers: &HeaderMap) -> Result<Principal, ApiError> {
    match principal_header(headers)? {
        Some(who) => Ok(who),
        None => Ok(Principal::new(ANONYMOUS)?),
    }
}

/// The author of a post. In network mode it is the credential's principal and `X-Stigmer-As`
/// is ignored; in local mode the header is required.
pub(crate) fn author(
    mode: Mode,
    who: &Authenticated,
    headers: &HeaderMap,
) -> Result<Principal, ApiError> {
    match mode {
        Mode::Network => Ok(who.principal.clone()),
        Mode::Local => principal_header(headers)?
            .ok_or_else(|| ApiError::invalid_input("X-Stigmer-As header is required")),
    }
}

/// The query, or a refusal that lists the route's parameters (`takes`). Axum's own text names
/// an unknown parameter as sent, so it is never passed on.
pub(crate) fn query_or_400<T>(
    query: Result<Query<T>, QueryRejection>,
    takes: &str,
) -> Result<T, ApiError> {
    query.map(|Query(q)| q).map_err(|_| {
        ApiError::invalid_input(format!(
            "invalid query: a parameter is unknown, repeated or malformed; this route takes {takes}"
        ))
    })
}

pub(crate) fn path_or_400<T>(path: Result<Path<T>, PathRejection>) -> Result<T, ApiError> {
    path.map(|Path(p)| p)
        .map_err(|_| ApiError::invalid_input("invalid request path"))
}

pub(crate) fn parse_limit(raw: Option<&str>, default: u32) -> Result<u32, ApiError> {
    match raw {
        None => Ok(default),
        Some(s) => s
            .parse()
            .map_err(|_| ApiError::invalid_input("limit must be a whole number, 0 or more")),
    }
}

/// A message id from a query parameter or a body field named `field`.
pub(crate) fn message_id(raw: &str, field: &str) -> Result<MessageId, ApiError> {
    MessageId::new(raw).map_err(|_| {
        ApiError::invalid_input(format!(
            "{field} must be a message id (msg_ and 24 lowercase hex digits)"
        ))
    })
}

/// The `Idempotency-Key` header as sent, if any; checking it is the caller's job.
pub(crate) fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    headers
        .get("idempotency-key")
        .map(|v| {
            v.to_str()
                .map(str::to_owned)
                .map_err(|_| ApiError::invalid_input("Idempotency-Key is not valid text"))
        })
        .transpose()
}

/// `PostRequest` with its fields unchecked, so each bad one is refused by name and never repeated
/// (the checked types' serde errors quote the value).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostInput {
    channel: Option<String>,
    thread: Option<String>,
    text: String,
    #[serde(default)]
    labels: Vec<task_routes::LabelInput>,
}

async fn post_message<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<(StatusCode, Json<Posted>), ApiError> {
    let board = authorize_board(&state, &who, Action::Post, &path_or_400(path)?).await?;
    let author = author(state.config.mode, &who, &headers)?;
    let key = idempotency_key(&headers)?;
    let bytes = body_bytes(body)?;
    let req: PostInput = serde_json::from_slice(&bytes).map_err(|e| ApiError::bad_json(&e))?;
    let target = match (req.channel, req.thread) {
        (Some(channel), None) => Target::NewThread {
            channel: ChannelPath::new(&channel)?,
        },
        (None, Some(thread)) => Target::Reply {
            thread: message_id(&thread, "thread")?,
        },
        _ => {
            return Err(ApiError::invalid_input(
                "exactly one of channel or thread is required",
            ))
        }
    };
    let labels = task_routes::labels(req.labels)?;
    let msg = NewMessage::new(board, target, author, req.text, labels, key)?;
    let posted = state.store.post(msg).await?;
    let status = if posted.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(posted)))
}
