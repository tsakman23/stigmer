//! Board read handlers: channels, the channel list, a thread and the events feed.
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
    parse_labels, ChannelListResponse, ChannelPath, ChannelsResponse, Cursor, EventFilter,
    EventsResponse, Page, Thread, CHANNEL_LIST_DEFAULT_LIMIT, MAX_WAIT_SECS,
};
use stigmer_store::{IdentityStore, Store};

use crate::authz::{Action, Authenticated, Authorize};
use crate::error::ApiError;
use crate::routes::{
    authorize_board, message_id, parse_limit, path_or_400, query_or_400, AppState,
};
use crate::session_auth::{still_signed_in, CookieSession};
use crate::wait::{acquire_wait_slot, read_events, Read, WaitRequest};

const DEFAULT_CHANNEL_LIMIT: u32 = 50;
const DEFAULT_EVENTS_LIMIT: u32 = 100;

// The parameters each read route takes, as a refusal lists them; a test keeps each in step with
// its query struct.
const CHANNELS_TAKES: &str = "prefix, limit and before";
const CHANNEL_LIST_TAKES: &str = "prefix and limit";
const EVENTS_TAKES: &str = "after, from_now, channel, thread, label, timeout_s and limit";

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
    let q = query_or_400(query, CHANNELS_TAKES)?;
    let prefix = q
        .prefix
        .as_deref()
        .ok_or_else(|| ApiError::invalid_input("prefix is required"))?;
    let prefix = ChannelPath::new(prefix)?;
    let before = q
        .before
        .as_deref()
        .map(|raw| message_id(raw, "before"))
        .transpose()?;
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
    let q = query_or_400(query, CHANNEL_LIST_TAKES)?;
    let prefix = q.prefix.as_deref().map(ChannelPath::new).transpose()?;
    let limit = parse_limit(q.limit.as_deref(), CHANNEL_LIST_DEFAULT_LIMIT)?;
    let channels = state
        .store
        .list_channels(&board, prefix.as_ref(), limit)
        .await?;
    Ok(Json(ChannelListResponse { channels }))
}

async fn read_thread<S: Store, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Thread>, ApiError> {
    let (board, id) = path_or_400(path)?;
    let board = authorize_board(&state, &who, Action::Read, &board).await?;
    let id = message_id(&id, "thread id")?;
    let thread = state.store.read_thread(&board, &id).await?;
    Ok(Json(thread))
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
        Some(_) => Err(ApiError::invalid_input("from_now must be true or false")),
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
    let q = query_or_400(query, EVENTS_TAKES)?;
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
                .map_err(|_| ApiError::invalid_cursor())
        })
        .transpose()?;
    let filter = EventFilter {
        channel_prefix: q.channel.as_deref().map(ChannelPath::new).transpose()?,
        thread: q
            .thread
            .as_deref()
            .map(|raw| message_id(raw, "thread"))
            .transpose()?,
        label: match q.label {
            Some(raw) => parse_labels(&[raw])?.into_iter().next(),
            None => None,
        },
    };
    let limit = parse_limit(q.limit.as_deref(), DEFAULT_EVENTS_LIMIT)?;
    let timeout_s = match q.timeout_s.as_deref() {
        None => 0,
        Some(s) => s.parse::<u64>().map_err(|_| {
            ApiError::invalid_input("timeout_s must be a whole number of seconds, 0 or more")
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;

    /// The fields `Q` accepts, read from serde's refusal of an unknown one.
    fn fields<Q: DeserializeOwned>() -> Vec<String> {
        let err = serde_json::from_value::<Q>(serde_json::json!({"zz_unknown": "1"}))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        let expected = err.split("expected").nth(1).unwrap_or_default();
        expected
            .split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    fn listed(takes: &str) -> Vec<String> {
        takes
            .replace(" and ", ", ")
            .split(", ")
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn each_refusal_lists_exactly_the_parameters_its_route_takes() {
        assert_eq!(listed(CHANNELS_TAKES), fields::<ChannelsQuery>());
        assert_eq!(listed(CHANNEL_LIST_TAKES), fields::<ChannelListQuery>());
        assert_eq!(listed(EVENTS_TAKES), fields::<EventsQuery>());
    }
}
