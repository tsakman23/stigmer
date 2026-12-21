//! Board read handlers: channels, the channel list, a thread (in pages) and the events feed.
//!
//! They answer in the same order as every board route (see `routes`): 404, then 403, then
//! anything about the request itself.

use std::time::Duration;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use serde::Deserialize;
use stigmer_core::{
    parse_labels, ChannelListResponse, ChannelPath, ChannelsResponse, Cursor, ErrorCode,
    EventFilter, EventsResponse, MessageId, Page, ThreadPage, ThreadPageRequest, ThreadPosition,
    CHANNEL_LIST_DEFAULT_LIMIT, MAX_WAIT_SECS, THREAD_PAGE_DEFAULT_LIMIT,
};
use stigmer_store::{IdentityStore, Store};

use crate::authz::{Action, Authenticated, Authorize};
use crate::error::ApiError;
use crate::routes::{authorize_board, parse_limit, path_or_400, query_or_400, AppState};
use crate::session_auth::{still_signed_in, CookieSession};
use crate::wait::{acquire_wait_slot, read_events, Read, WaitRequest};

const DEFAULT_CHANNEL_LIMIT: u32 = 50;
const DEFAULT_EVENTS_LIMIT: u32 = 100;

/// Routes behind the authentication middleware.
pub(crate) fn authenticated<S: Store + IdentityStore, A: Authorize>() -> Router<AppState<S, A>> {
    Router::new()
        .route("/v1/boards/{board}/channels", get(read_channels::<S, A>))
        .route(
            "/v1/boards/{board}/channel-list",
            get(list_channels::<S, A>),
        )
        .route("/v1/boards/{board}/events", get(read_events_route::<S, A>))
        .route("/v1/boards/{board}/threads/{id}", get(read_thread::<S, A>))
}

// Unknown parameters are rejected: a misspelled `after` or `from_now` must fail loudly, not
// silently replay history.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelsQuery {
    prefix: Option<String>,
    limit: Option<String>,
    before: Option<String>,
}

async fn read_channels<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<ChannelsQuery>, QueryRejection>,
) -> Result<Json<ChannelsResponse>, ApiError> {
    let board = authorize_board(&state, &who, Action::Read, &path_or_400(path)?).await?;
    let q = query_or_400(query)?;
    let prefix = q
        .prefix
        .as_deref()
        .ok_or_else(|| ApiError::invalid_input("prefix is required"))?;
    let prefix = ChannelPath::new(prefix)?;
    let before = q.before.as_deref().map(MessageId::new).transpose()?;
    let limit = parse_limit(q.limit.as_deref(), DEFAULT_CHANNEL_LIMIT)?;
    let threads = state
        .store
        .read_channel(&board, &prefix, Page { limit, before })
        .await?;
    Ok(Json(ChannelsResponse { threads }))
}

// Strict like `ChannelsQuery`: a misspelled `prefix` must fail, not list every channel.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelListQuery {
    prefix: Option<String>,
    limit: Option<String>,
}

async fn list_channels<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<ChannelListQuery>, QueryRejection>,
) -> Result<Json<ChannelListResponse>, ApiError> {
    let board = authorize_board(&state, &who, Action::Read, &path_or_400(path)?).await?;
    let q = query_or_400(query)?;
    let prefix = q.prefix.as_deref().map(ChannelPath::new).transpose()?;
    let limit = parse_limit(q.limit.as_deref(), CHANNEL_LIST_DEFAULT_LIMIT)?;
    let channels = state
        .store
        .list_channels(&board, prefix.as_ref(), limit)
        .await?;
    Ok(Json(ChannelListResponse { channels }))
}

// Strict like the others: a misspelled `after` must fail, not silently read the first page.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThreadQuery {
    limit: Option<String>,
    after: Option<String>,
    before: Option<String>,
    latest: Option<String>,
}

/// Where a thread page starts: at most one of `after`, `before` and `latest=true` (ADR 0025).
/// The messages never echo the request.
fn thread_position(q: ThreadQuery) -> Result<ThreadPosition, ApiError> {
    let latest = match q.latest.as_deref() {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return Err(ApiError::invalid_input("latest must be true or false")),
    };
    // A cursor that does not decode: the same answer the events feed gives, without the input.
    let cursor = |raw: String| {
        serde_json::from_value::<Cursor>(serde_json::Value::String(raw))
            .map_err(|_| ApiError::new(ErrorCode::InvalidCursor, "invalid cursor"))
    };
    match (q.after, q.before, latest) {
        (None, None, false) => Ok(ThreadPosition::First),
        (Some(after), None, false) => Ok(ThreadPosition::After(cursor(after)?)),
        (None, Some(before), false) => Ok(ThreadPosition::Before(cursor(before)?)),
        (None, None, true) => Ok(ThreadPosition::Latest),
        _ => Err(ApiError::invalid_input(
            "after, before and latest=true are mutually exclusive; pass at most one",
        )),
    }
}

async fn read_thread<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<ThreadQuery>, QueryRejection>,
) -> Result<Json<ThreadPage>, ApiError> {
    let (board, id) = path_or_400(path)?;
    let board = authorize_board(&state, &who, Action::Read, &board).await?;
    let id = MessageId::new(&id)?;
    let q = query_or_400(query)?;
    let limit = parse_limit(q.limit.as_deref(), THREAD_PAGE_DEFAULT_LIMIT)?;
    let position = thread_position(q)?;
    let page = state
        .store
        .read_thread_page(&board, &id, ThreadPageRequest { limit, position })
        .await?;
    Ok(Json(page))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventsQuery {
    after: Option<String>,
    from_now: Option<String>,
    channel: Option<String>,
    thread: Option<String>,
    label: Option<String>,
    timeout_s: Option<String>,
    limit: Option<String>,
}

/// Parses the `from_now` flag: absent or `false` is off, `true` is on.
fn parse_from_now(raw: Option<&str>) -> Result<bool, ApiError> {
    match raw {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(other) => Err(ApiError::invalid_input(format!(
            "from_now must be true or false, got {other:?}"
        ))),
    }
}

async fn read_events_route<S: Store + IdentityStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    session: Option<Extension<CookieSession>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<EventsQuery>, QueryRejection>,
) -> Result<Json<EventsResponse>, ApiError> {
    let board = authorize_board(&state, &who, Action::Read, &path_or_400(path)?).await?;
    let q = query_or_400(query)?;
    let from_now = parse_from_now(q.from_now.as_deref())?;
    if from_now && q.after.is_some() {
        return Err(ApiError::invalid_input(
            "from_now and after are mutually exclusive; pass one or the other",
        ));
    }
    let after = q
        .after
        .map(|raw| {
            serde_json::from_value::<Cursor>(serde_json::Value::String(raw))
                .map_err(|e| ApiError::new(ErrorCode::InvalidCursor, e.to_string()))
        })
        .transpose()?;
    let filter = EventFilter {
        channel_prefix: q.channel.as_deref().map(ChannelPath::new).transpose()?,
        thread: q.thread.as_deref().map(MessageId::new).transpose()?,
        label: match q.label {
            Some(raw) => parse_labels(&[raw])?.into_iter().next(),
            None => None,
        },
    };
    let limit = parse_limit(q.limit.as_deref(), DEFAULT_EVENTS_LIMIT)?;
    let timeout_s = match q.timeout_s.as_deref() {
        None => 0,
        Some(s) => s.parse::<u64>().map_err(|_| {
            ApiError::invalid_input(format!("timeout_s must be a number, got {s:?}"))
        })?,
    };
    let timeout = Duration::from_secs(timeout_s.min(MAX_WAIT_SECS));
    let _slot = acquire_wait_slot(&state.waits, &who, timeout)?;
    // `from_now` is `after=<head>`, with the head read once here; on an empty board it is no
    // cursor at all, since nothing existed to skip.
    let after = if from_now {
        state.store.head(&board).await?
    } else {
        after
    };
    let (store, config, caller) = (&*state.store, &*state.config, &who);
    let session = session.as_ref().map(|Extension(s)| &s.id);
    let read = read_events(
        store,
        state.shutdown.clone(),
        WaitRequest {
            board: &board,
            after,
            filter: &filter,
            limit,
            timeout,
        },
        move || still_signed_in(store, config, caller, session, (config.clock)()),
    )
    .await?;
    match read {
        Read::Events(response) => Ok(Json(response)),
        // The same 401 as any refused credential.
        Read::NoLongerAllowed => Err(ApiError::unauthorized()),
    }
}
