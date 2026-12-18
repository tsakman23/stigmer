//! Browser sign-in, the current session and sign-out (ADR 0018).
//!
//! `POST /v1/session` trades a bearer token for a session cookie. It is open (no
//! authentication middleware), behind the host guard and the failed-authentication limit, and
//! every refused token is the same 401 as a bad bearer token. `GET` and `DELETE /v1/session`
//! sit behind the authentication middleware and need the cookie: the middleware has already
//! checked the session, and for `DELETE` its request token. Local mode has no sessions: all
//! three answer 409.

use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::http::header::{CACHE_CONTROL, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use stigmer_core::{
    generate_session_secret, parse_secret, BoardId, ErrorCode, Principal, PrincipalKind, Role,
    SecretKind,
};
use stigmer_store::{IdentityStore, Mode, SecurityEventKind, Session, Store, StoreError};

use crate::admin_routes::{body_bytes, now, ClientSource};
use crate::audit::session_event;
use crate::auth::{auth_failed_event, limited, token_credential};
use crate::authz::{Authenticated, Authorize};
use crate::error::ApiError;
use crate::routes::AppState;
use crate::session_auth::{
    csrf_token, millis, session_credential_caller, CookieSession, SESSION_COOKIE,
};

/// The attributes of every session cookie: sent to this server only, over HTTPS only, never to
/// scripts, never on a request another site starts.
const COOKIE_ATTRIBUTES: &str = "Path=/; HttpOnly; Secure; SameSite=Strict";

/// `GET` and `DELETE /v1/session`, behind the authentication middleware.
pub(crate) fn authenticated<S: Store + IdentityStore, A: Authorize>() -> Router<AppState<S, A>> {
    Router::new().route("/v1/session", get(current::<S, A>).delete(sign_out::<S, A>))
}

/// `POST /v1/session`, which takes no cookie or token header.
pub(crate) fn open<S: Store + IdentityStore, A: Authorize>() -> Router<AppState<S, A>> {
    Router::new().route("/v1/session", post(sign_in::<S, A>))
}

/// A sign-in request. No `Debug`: it holds a token.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignIn {
    token: String,
}

/// What a session is for: one board, or the whole instance.
#[derive(Serialize)]
#[serde(untagged)]
enum SessionScope {
    Board { board: BoardId },
    Instance { instance: bool },
}

/// The body of a sign-in and of `GET /v1/session`. No `Debug`: it holds the request token.
#[derive(Serialize)]
struct SessionBody {
    principal: Principal,
    kind: PrincipalKind,
    /// The caller's role on its board; null for the instance credential.
    role: Option<Role>,
    scope: SessionScope,
    csrf: String,
    expires_at_ms: i64,
}

impl SessionBody {
    fn new(who: &Authenticated, csrf: String, expires_at_ms: i64) -> Self {
        Self {
            principal: who.principal.clone(),
            kind: who.kind,
            role: who.role,
            scope: match who.scope.board() {
                Some(board) => SessionScope::Board {
                    board: board.clone(),
                },
                None => SessionScope::Instance { instance: true },
            },
            csrf,
            expires_at_ms,
        }
    }
}

fn require_network<S, A>(state: &AppState<S, A>) -> Result<(), ApiError> {
    match state.config.mode {
        Mode::Network => Ok(()),
        Mode::Local => Err(ApiError::new(
            ErrorCode::Conflict,
            "local mode has no sessions",
        )),
    }
}

/// A response that must not be cached (it carries the request token or a cookie).
fn no_store(
    status: StatusCode,
    cookie: Option<HeaderValue>,
    body: Option<SessionBody>,
) -> Response {
    let mut response = match body {
        Some(body) => (status, Json(body)).into_response(),
        None => status.into_response(),
    };
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Some(cookie) = cookie {
        headers.insert(SET_COOKIE, cookie);
    }
    response
}

/// The `Set-Cookie` value for `value` living `max_age_s` seconds, marked sensitive.
fn cookie_header(value: &str, max_age_s: i64) -> Result<HeaderValue, ApiError> {
    let mut header = HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={value}; {COOKIE_ATTRIBUTES}; Max-Age={max_age_s}"
    ))
    .map_err(|_| ApiError::internal())?;
    header.set_sensitive(true);
    Ok(header)
}

/// Starts a session from the token in the body: 200 with the session and its cookie.
///
/// The token must authenticate as a bearer token would, and its board must still be active. The
/// attempt is counted against the source's failed-authentication budget before the body is
/// read, refunded on success. The session lives until the configured limit or the credential's
/// own expiry, whichever is first, and is logged as `session_started` in the same transaction.
/// A credential that disappears between the check and the insert is refused like a bad token.
async fn sign_in<S: Store + IdentityStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    ClientSource(source): ClientSource,
    request: Request,
) -> Result<Response, ApiError> {
    require_network(&state)?;
    let at_ms = now(&state);
    let store = &*state.store;
    let attempt = async {
        let bytes = body_bytes(Bytes::from_request(request, &state).await)?;
        // One generic message: a swapped field would otherwise echo the token.
        let req: SignIn = serde_json::from_slice(&bytes)
            .map_err(|_| ApiError::invalid_input("invalid session request"))?;
        let parsed = parse_secret(SecretKind::Token, &req.token).ok();
        let refused = auth_failed_event(at_ms, source, parsed.as_ref().map(|(id, _)| id));
        let Some(credential) = token_credential(store, parsed).await? else {
            return Ok(Err(refused));
        };
        let Some(who) = session_credential_caller(store, &credential, at_ms).await? else {
            return Ok(Err(refused));
        };
        let secret = generate_session_secret().map_err(|_| ApiError::internal())?;
        let expires_at_ms = at_ms
            .saturating_add(millis(state.config.session_max))
            .min(credential.expires_at_ms);
        let audit = session_event(
            SecurityEventKind::SessionStarted,
            &who,
            &secret.id,
            at_ms,
            source,
        );
        let session = Session {
            id: secret.id.clone(),
            secret_hash: secret.hash,
            credential_id: credential.id.clone(),
            created_at_ms: at_ms,
            expires_at_ms,
            last_seen_ms: at_ms,
            revoked_at_ms: None,
        };
        match store.create_session(session, audit).await {
            Ok(()) => {}
            // The credential went away after the check above: refused like any bad token.
            Err(StoreError::NotFound { .. }) => return Ok(Err(refused)),
            Err(err) => return Err(err.into()),
        }
        // Best-effort: the session is committed, so a failed stamp must not fail sign-in (ADR 0024).
        if let Err(err) = store.touch_credential(&credential.id, at_ms).await {
            state.stamp_failed(&err, at_ms);
        }
        Ok(Ok((who, secret, expires_at_ms)))
    };
    let (who, secret, expires_at_ms) = limited(&state, source, at_ms, attempt).await?;
    let max_age_s = expires_at_ms.saturating_sub(at_ms) / 1000;
    let cookie = cookie_header(&secret.full, max_age_s)?;
    let body = SessionBody::new(&who, csrf_token(&secret.secret), expires_at_ms);
    Ok(no_store(StatusCode::OK, Some(cookie), Some(body)))
}

/// The session the cookie stands for, with its request token; 401 without a cookie session.
async fn current<S: Store + IdentityStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    Extension(who): Extension<Authenticated>,
    session: Option<Extension<CookieSession>>,
) -> Result<Response, ApiError> {
    require_network(&state)?;
    let Some(Extension(session)) = session else {
        return Err(ApiError::unauthorized());
    };
    let body = SessionBody::new(&who, session.csrf, session.expires_at_ms);
    Ok(no_store(StatusCode::OK, None, Some(body)))
}

/// Ends the cookie's session on the server, logged as `session_ended` in the same transaction,
/// and clears the cookie: 204. The middleware has checked the request token.
async fn sign_out<S: Store + IdentityStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    ClientSource(source): ClientSource,
    Extension(who): Extension<Authenticated>,
    session: Option<Extension<CookieSession>>,
) -> Result<Response, ApiError> {
    require_network(&state)?;
    let Some(Extension(session)) = session else {
        return Err(ApiError::unauthorized());
    };
    let audit = session_event(
        SecurityEventKind::SessionEnded,
        &who,
        &session.id,
        now(&state),
        source,
    );
    // False only when another request ended it meanwhile: signed out either way.
    state.store.revoke_session(&session.id, audit).await?;
    let cleared = cookie_header("", 0)?;
    Ok(no_store(StatusCode::NO_CONTENT, Some(cleared), None))
}
