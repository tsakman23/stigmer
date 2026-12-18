//! Browser sessions on every request (ADR 0018): the cookie, the checks that make a session
//! valid, and the request token that guards cookie writes.
//!
//! A session is valid only while it is unrevoked, used within the idle limit, younger than the
//! absolute limit, and while the credential it was started from would still authenticate (not
//! revoked, not expired, its member still on the board) and that credential's board is still
//! active. All of it is checked on every request, so ending any of them ends the session at once.
//! Nothing here logs, echoes or stores the cookie value, its secret or the request token.

use std::fmt;
use std::hint::black_box;
use std::time::Duration;

use axum::http::header::{COOKIE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use stigmer_core::{
    hash_secret, hashes_match, parse_session_secret, secrets_match, ErrorCode, SessionId, TokenId,
};
use stigmer_store::{Credential, CredentialScope, IdentityStore, Session, Store, StoreError};

use crate::auth::{credential_caller, still_authenticated};
use crate::authz::Authenticated;
use crate::config::ApiConfig;
use crate::error::ApiError;

/// The cookie that carries a session: `stgs1_<id>_<secret>`. The `__Host-` prefix makes browsers
/// accept it only when set by this host with `Secure`, `Path=/` and no `Domain`, so a sibling
/// subdomain cannot plant a cookie of the same name. The unprefixed `stigmer_session` is ignored.
pub(crate) const SESSION_COOKIE: &str = "__Host-stigmer_session";
/// The header a cookie-authenticated write carries its request token in.
pub(crate) const CSRF_HEADER: &str = "x-stigmer-csrf";
/// Hashed in front of the session secret to derive the request token; versioned like the prefix.
const CSRF_CONTEXT: &str = "stigmer-csrf-v1:";
/// `last_seen_ms` is written at most this often per session or bearer token.
pub(crate) const TOUCH_AFTER_MS: i64 = 60_000;
/// Compared against when a session id is unknown, so a miss costs the same hash work as a wrong
/// secret (ADR 0009).
const UNKNOWN_SESSION_HASH: [u8; 32] = [0xa5; 32];

/// The session a request was authenticated by, put in the request extensions next to its
/// `Authenticated`. `Debug` redacts the request token.
#[derive(Clone)]
pub(crate) struct CookieSession {
    pub(crate) id: SessionId,
    /// The request token derived from the session secret.
    pub(crate) csrf: String,
    pub(crate) expires_at_ms: i64,
    /// The credential the session was started from.
    credential_id: TokenId,
    /// When the session was last stamped as used, before this request.
    last_seen_ms: i64,
}

impl fmt::Debug for CookieSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CookieSession")
            .field("id", &self.id)
            .field("csrf", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("credential_id", &self.credential_id)
            .field("last_seen_ms", &self.last_seen_ms)
            .finish()
    }
}

/// The request token of a session: base64url(sha256("stigmer-csrf-v1:" + secret)), never stored.
pub(crate) fn csrf_token(secret: &str) -> String {
    URL_SAFE_NO_PAD.encode(hash_secret(&format!("{CSRF_CONTEXT}{secret}")))
}

/// The value of the session cookie, if the request sent one (empty or malformed included).
pub(crate) fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name.trim() == SESSION_COOKIE).then(|| value.trim())
        })
}

/// A `Duration` in ms, saturating.
pub(crate) fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// Unrevoked, before its stored expiry and the configured absolute limit, and used within the
/// idle limit, at `now_ms`.
fn session_live(session: &Session, config: &ApiConfig, now_ms: i64) -> bool {
    session.revoked_at_ms.is_none()
        && now_ms < session.expires_at_ms
        && now_ms
            < session
                .created_at_ms
                .saturating_add(millis(config.session_max))
        && now_ms
            < session
                .last_seen_ms
                .saturating_add(millis(config.session_idle))
}

/// Whether the board a credential is scoped to is still active (exists and is not archived).
/// The instance credential has no board and always is.
async fn board_active<S: Store>(store: &S, scope: &CredentialScope) -> Result<bool, StoreError> {
    let Some(board) = scope.board() else {
        return Ok(true);
    };
    match store.get_board(board).await {
        Ok(info) => Ok(info.archived_at_ms.is_none()),
        Err(StoreError::NotFound { .. }) => Ok(false),
        Err(err) => Err(err),
    }
}

/// The caller `credential` stands for when a session may use it: the bearer checks
/// (`credential_caller`) and its board still active.
pub(crate) async fn session_credential_caller<S: Store + IdentityStore>(
    store: &S,
    credential: &Credential,
    now_ms: i64,
) -> Result<Option<Authenticated>, StoreError> {
    let Some(who) = credential_caller(store, credential, now_ms).await? else {
        return Ok(None);
    };
    Ok(board_active(store, &who.scope).await?.then_some(who))
}

/// The caller behind a live `session`, or `None` when its credential no longer qualifies.
async fn session_owner<S: Store + IdentityStore>(
    store: &S,
    session: &Session,
    now_ms: i64,
) -> Result<Option<Authenticated>, StoreError> {
    match store.find_credential(&session.credential_id).await? {
        Some(credential) => session_credential_caller(store, &credential, now_ms).await,
        None => Ok(None),
    }
}

/// True when `secret` belongs to `found`. Exactly one hash comparison either way: an unknown
/// session is compared against `UNKNOWN_SESSION_HASH`, so it costs what a wrong secret costs.
fn secret_matches(found: Option<&Session>, secret: &str) -> bool {
    secret_matches_with(found, secret, secrets_match)
}

/// `secret_matches` with the comparison passed in, so a test can count the comparisons and see
/// the hash each one was against.
fn secret_matches_with(
    found: Option<&Session>,
    secret: &str,
    compare: impl FnOnce(&str, &[u8; 32]) -> bool,
) -> bool {
    let stored = found.map_or(&UNKNOWN_SESSION_HASH, |s| &s.secret_hash);
    black_box(compare(secret, stored)) && found.is_some()
}

/// The caller and session a cookie value stands for, or `None` for any reason to refuse it.
/// Only storage failures are errors. Writes nothing: a request that passes every check is
/// stamped as use afterwards (`record_use`).
pub(crate) async fn session_caller<S: Store + IdentityStore>(
    store: &S,
    config: &ApiConfig,
    raw: &str,
    now_ms: i64,
) -> Result<Option<(Authenticated, CookieSession)>, StoreError> {
    let Ok((id, secret)) = parse_session_secret(raw) else {
        return Ok(None);
    };
    let found = store.find_session(&id).await?;
    if !secret_matches(found.as_ref(), &secret) {
        return Ok(None);
    }
    let Some(session) = found.filter(|s| session_live(s, config, now_ms)) else {
        return Ok(None);
    };
    let Some(who) = session_owner(store, &session, now_ms).await? else {
        return Ok(None);
    };
    let cookie = CookieSession {
        id,
        csrf: csrf_token(&secret),
        expires_at_ms: session.expires_at_ms,
        credential_id: session.credential_id,
        last_seen_ms: session.last_seen_ms,
    };
    Ok(Some((who, cookie)))
}

/// Stamps an accepted cookie request as use of its session and credential, when the last stamp
/// is a minute old or more. Called only after every check on the request passed, so a refused
/// request never keeps a session alive. Its error is the caller's to report: it does not fail
/// the request (ADR 0024).
pub(crate) async fn record_use<S: IdentityStore>(
    store: &S,
    session: &CookieSession,
    now_ms: i64,
) -> Result<(), StoreError> {
    if now_ms.saturating_sub(session.last_seen_ms) >= TOUCH_AFTER_MS {
        store.touch_session(&session.id, now_ms).await?;
        // If this fails after the session stamp succeeded, the credential is stamped again only
        // a minute later, with the session: harmless, its last use just lags.
        store
            .touch_credential(&session.credential_id, now_ms)
            .await?;
    }
    Ok(())
}

/// Whether `who`, authenticated earlier in this request, would still be now. For a cookie
/// request (`session` given) the session and its credential are checked again as on every
/// request; otherwise as `still_authenticated`.
pub(crate) async fn still_signed_in<S: Store + IdentityStore>(
    store: &S,
    config: &ApiConfig,
    who: &Authenticated,
    session: Option<&SessionId>,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let Some(id) = session else {
        return still_authenticated(store, who, now_ms).await;
    };
    match store.find_session(id).await? {
        Some(found) if session_live(&found, config, now_ms) => {
            Ok(session_owner(store, &found, now_ms).await?.is_some())
        }
        _ => Ok(false),
    }
}

/// For a request authenticated by cookie: 403 when it sends an `Origin` that does not name the
/// request's own host (any method), and for a write (anything but GET and HEAD) without the
/// session's request token in `X-Stigmer-Csrf`.
pub(crate) fn check_cookie_request(
    method: &Method,
    headers: &HeaderMap,
    session: &CookieSession,
) -> Result<(), ApiError> {
    if !origin_is_host(headers) {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "origin does not match the host",
        ));
    }
    if method == Method::GET || method == Method::HEAD {
        return Ok(());
    }
    let sent = headers.get(CSRF_HEADER).and_then(|v| v.to_str().ok());
    // Compared as hashes, in constant time.
    let matches =
        sent.is_some_and(|token| hashes_match(&hash_secret(token), &hash_secret(&session.csrf)));
    if matches {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::Forbidden,
            "missing or wrong request token",
        ))
    }
}

/// True when there is no `Origin`, or its authority is the `Host` (any case).
fn origin_is_host(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let host = headers.get(HOST).and_then(|v| v.to_str().ok());
    let authority = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, authority)| authority);
    match (authority, host) {
        (Some(authority), Some(host)) => authority.eq_ignore_ascii_case(host),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
