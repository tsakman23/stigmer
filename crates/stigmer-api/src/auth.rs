//! Authentication: who is calling, established once per request by a middleware.
//!
//! Local mode trusts `X-Stigmer-As`. Network mode verifies `Authorization: Bearer <token>`:
//! parse, look up by id, compare the secret's hash in constant time, check expiry, revocation and
//! membership, then stamp the credential as seen. Every failure is the same 401. Nothing here
//! logs, echoes or stores the presented token. The stamp is best-effort (ADR 0024): a failed one
//! does not fail the request and is reported in one warning line a minute at most.
//!
//! A browser may instead send the session cookie of ADR 0018 (see `session_auth`); a request
//! with both a bearer token and the cookie is refused. Cookie writes must also carry the
//! session's request token.
//!
//! Failed authentications are limited per source address, checked before any credential is
//! looked at, and written to the security log at most once a minute per source.

use std::future::Future;
use std::hint::black_box;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::HeaderMap;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use stigmer_core::{
    parse_secret, parse_session_secret, secrets_match, PrincipalKind, Role, SecretKind, SessionId,
    TokenId,
};
use stigmer_store::{
    Credential, CredentialScope, IdentityStore, Mode, SecurityEvent, SecurityEventKind, Store,
    StoreError,
};

use crate::authz::{Authenticated, Authorize};
use crate::config::Warn;
use crate::error::ApiError;
use crate::ipnet::IpNet;
use crate::ratelimit::{Logged, Source};
use crate::routes::{reader, AppState};
use crate::session_auth::{
    check_cookie_request, record_use, session_caller, session_cookie, CookieSession, TOUCH_AFTER_MS,
};

/// The address of the connection a request came in on, inserted by the server as a request
/// extension. Network mode requires it: rate limiting and the security log are keyed by source,
/// so a request without it is a server misconfiguration and is answered 500. Local mode does
/// not use it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerAddr(pub IpAddr);

/// Reports a missing peer address once per router (one router per server process).
#[derive(Clone)]
pub(crate) struct PeerGuard {
    warned: Arc<AtomicBool>,
    warn: Warn,
}

impl PeerGuard {
    pub(crate) fn new(warn: Warn) -> Self {
        Self {
            warned: Arc::new(AtomicBool::new(false)),
            warn,
        }
    }
}

/// Middleware for network mode: 500 `internal` unless the request carries a `PeerAddr`.
/// Failing closed keeps clients from sharing one rate-limit bucket by accident.
pub(crate) async fn require_peer(
    State(guard): State<PeerGuard>,
    request: Request,
    next: Next,
) -> Response {
    if request.extensions().get::<PeerAddr>().is_some() {
        return next.run(request).await;
    }
    if !guard.warned.swap(true, Ordering::Relaxed) {
        (guard.warn)("request without a peer address refused; the server must set PeerAddr");
    }
    ApiError::internal().into_response()
}

/// Compared against when a token or session id is unknown, so a miss costs the same hash work
/// as a wrong secret (ADR 0009, ADR 0018).
pub(crate) const DUMMY_HASH: [u8; 32] = [0x5a; 32];

/// Middleware on the board routes: puts the caller's `Authenticated` (and, for a cookie, its
/// `CookieSession`) in the request extensions, or answers 429 or 401 (network mode), 403 (a
/// cookie request from another origin, or a cookie write without its request token) or 400 (a malformed
/// `X-Stigmer-As` in local mode).
pub(crate) async fn authenticate<S: Store + IdentityStore, A: Authorize>(
    State(state): State<AppState<S, A>>,
    mut request: Request,
    next: Next,
) -> Response {
    let caller = match state.config.mode {
        Mode::Local => local_caller(request.headers()).map(|who| (who, None)),
        Mode::Network => {
            let peer = request.extensions().get::<PeerAddr>().map(|p| p.0);
            let source = client_source(peer, request.headers(), &state.config.trusted_proxies);
            network_caller(&state, source, request.headers()).await
        }
    };
    let (who, session) = match caller {
        Ok(caller) => caller,
        Err(err) => return err.into_response(),
    };
    if let Some(session) = session {
        if let Err(err) = check_cookie_request(request.method(), request.headers(), &session) {
            return err.into_response();
        }
        let now = (state.config.clock)();
        if let Err(err) = record_use(&*state.store, &session, now).await {
            state.stamp_failed(&err, now);
        }
        request.extensions_mut().insert(session);
    }
    request.extensions_mut().insert(who);
    next.run(request).await
}

/// Local mode: the `X-Stigmer-As` principal (else `anonymous`), trusted as the instance admin.
fn local_caller(headers: &HeaderMap) -> Result<Authenticated, ApiError> {
    Ok(Authenticated {
        principal: reader(headers)?,
        kind: PrincipalKind::Agent,
        scope: CredentialScope::Instance,
        role: Some(Role::Admin),
        credential: None,
    })
}

/// Network mode: the caller of a bearer token or a session cookie, limited as `limited` says.
/// A request with both an `Authorization` header and the session cookie is refused like a bad
/// token.
async fn network_caller<S: Store + IdentityStore, A: Authorize>(
    state: &AppState<S, A>,
    source: Source,
    headers: &HeaderMap,
) -> Result<(Authenticated, Option<CookieSession>), ApiError> {
    let now = (state.config.clock)();
    let parsed = bearer(headers).and_then(|raw| parse_secret(SecretKind::Token, raw).ok());
    let token = parsed.as_ref().map(|(id, _)| id.clone());
    let cookie = session_cookie(headers);
    let refused = match (&token, cookie) {
        (None, Some(raw)) => {
            let session = parse_session_secret(raw).ok().map(|(id, _)| id);
            session_failed_event(now, source, session.as_ref())
        }
        _ => auth_failed_event(now, source, token.as_ref()),
    };
    let store = &*state.store;
    let attempt = async {
        let caller = match cookie {
            None => verify(store, parsed, now, |err| state.stamp_failed(err, now))
                .await?
                .map(|who| (who, None)),
            Some(_) if headers.contains_key(AUTHORIZATION) => None,
            Some(raw) => session_caller(store, &state.config, raw, now)
                .await?
                .map(|(who, session)| (who, Some(session))),
        };
        Ok(caller.ok_or(refused))
    };
    limited(state, source, now, attempt).await
}

/// Runs one authentication `attempt` under the failed-authentication limit: 429 when the source
/// has no failures left (the attempt does not run), else the attempt's value (its reserved
/// failure refunded), else 401 with the attempt's refusal row written to the security log at
/// most once a minute per source (the failure kept). An error from the attempt keeps the
/// failure too, conservatively.
pub(crate) async fn limited<S: IdentityStore, A, T>(
    state: &AppState<S, A>,
    source: Source,
    now: i64,
    attempt: impl Future<Output = Result<Result<T, SecurityEvent>, ApiError>>,
) -> Result<T, ApiError> {
    if let Err(retry_after) = state.auth_failures.reserve(source, now) {
        if state
            .auth_failures
            .should_log(source, Logged::RateLimited, now)
        {
            state
                .audit_best_effort(rate_limited_event(now, source))
                .await;
        }
        return Err(ApiError::rate_limited(retry_after));
    }
    // The reservation is kept by a failure (and by a storage error, conservatively).
    let refused = match attempt.await? {
        Ok(value) => {
            state.auth_failures.refund(source, now);
            return Ok(value);
        }
        Err(refused) => refused,
    };
    if state
        .auth_failures
        .should_log(source, Logged::AuthFailed, now)
    {
        state.audit_best_effort(refused).await;
    }
    Err(ApiError::unauthorized())
}

/// A failed authentication: the source and, when the token parsed, its public id.
pub(crate) fn auth_failed_event(
    at_ms: i64,
    source: Source,
    token: Option<&TokenId>,
) -> SecurityEvent {
    let detail = match token {
        Some(id) => format!("source={source} token={id}"),
        None => format!("source={source}"),
    };
    security_event(at_ms, SecurityEventKind::AuthFailed, detail)
}

/// A failed authentication by session cookie: the source and, when the cookie parsed, the
/// session's public id.
fn session_failed_event(at_ms: i64, source: Source, session: Option<&SessionId>) -> SecurityEvent {
    let detail = match session {
        Some(id) => format!("source={source} session={id}"),
        None => format!("source={source} session=-"),
    };
    security_event(at_ms, SecurityEventKind::AuthFailed, detail)
}

/// A request refused by the failed-authentication limit.
fn rate_limited_event(at_ms: i64, source: Source) -> SecurityEvent {
    security_event(
        at_ms,
        SecurityEventKind::RateLimited,
        format!("source={source}"),
    )
}

fn security_event(at_ms: i64, kind: SecurityEventKind, detail: String) -> SecurityEvent {
    SecurityEvent {
        at_ms,
        kind,
        board: None,
        principal: None,
        detail,
    }
}

/// The client a request is attributed to.
///
/// The peer itself, unless the peer is a trusted proxy: then `X-Forwarded-For` is walked from
/// the right, skipping hops that are trusted proxies too, and the first other hop is the client.
/// Hops to its left were written by the client and are never believed. A hop that is not an
/// address ends the walk at the last trusted hop. No peer at all is the shared unknown source.
pub(crate) fn client_source(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted: &[IpNet],
) -> Source {
    let Some(peer) = peer.map(|ip| ip.to_canonical()) else {
        return Source::Unknown;
    };
    let is_trusted = |ip: IpAddr| trusted.iter().any(|net| net.contains(ip));
    if !is_trusted(peer) {
        return Source::Ip(peer);
    }
    let mut client = peer;
    let lines: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    for hop in lines.iter().rev().flat_map(|line| line.rsplit(',')) {
        let Ok(ip) = hop.trim().parse::<IpAddr>() else {
            break;
        };
        client = ip.to_canonical();
        if !is_trusted(client) {
            break;
        }
    }
    Source::Ip(client)
}

/// The token of an `Authorization: Bearer <token>` header (scheme in any case), if any.
fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

/// Neither revoked nor expired at `now_ms`.
fn live(credential: &Credential, now_ms: i64) -> bool {
    credential.revoked_at_ms.is_none() && now_ms < credential.expires_at_ms
}

/// Whether `who`, authenticated earlier in this request, would still be now: its credential is
/// stored, neither revoked nor expired, and for a board credential its principal is still a
/// member. A caller without a credential (local mode) always is. The secret was checked when the
/// request was authenticated and is not needed again.
pub(crate) async fn still_authenticated<S: IdentityStore>(
    store: &S,
    who: &Authenticated,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let Some(id) = &who.credential else {
        return Ok(true);
    };
    match store.find_credential(id).await? {
        Some(credential) => Ok(credential_caller(store, &credential, now_ms)
            .await?
            .is_some()),
        None => Ok(false),
    }
}

/// The caller a stored credential stands for at `now_ms`, or `None` when it is revoked,
/// expired or, for a board credential, its principal is no longer a member. Its secret is the
/// caller's to check first. Only storage failures are errors.
pub(crate) async fn credential_caller<S: IdentityStore>(
    store: &S,
    credential: &Credential,
    now_ms: i64,
) -> Result<Option<Authenticated>, StoreError> {
    if !live(credential, now_ms) {
        return Ok(None);
    }
    let (kind, role) = match &credential.scope {
        // The instance admin is a person, not a board member.
        CredentialScope::Instance => (PrincipalKind::Human, None),
        CredentialScope::Board(board) => {
            match store.get_member(board, &credential.principal).await {
                Ok(Some(member)) => (member.kind, Some(member.role)),
                Ok(None) | Err(StoreError::NotFound { .. }) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
    };
    Ok(Some(Authenticated {
        principal: credential.principal.clone(),
        kind,
        scope: credential.scope.clone(),
        role,
        credential: Some(credential.id.clone()),
    }))
}

/// The stored credential a parsed token names when its secret matches, compared in constant
/// time; an unknown id is compared against `DUMMY_HASH` so it costs the same. Says nothing
/// about expiry, revocation or membership.
pub(crate) async fn token_credential<S: IdentityStore>(
    store: &S,
    parsed: Option<(TokenId, String)>,
) -> Result<Option<Credential>, StoreError> {
    let Some((id, secret)) = parsed else {
        return Ok(None);
    };
    let Some(credential) = store.find_credential(&id).await? else {
        black_box(secrets_match(&secret, &DUMMY_HASH));
        return Ok(None);
    };
    Ok(secrets_match(&secret, &credential.secret_hash).then_some(credential))
}

/// The caller a parsed token stands for, or `None` for any reason to refuse it; stamps the
/// credential as seen when its last stamp is a minute old or more, as sessions do, so a busy
/// agent does not write a row per request. Only storage failures are errors; a failed stamp is
/// not one: it goes to `stamp_failed` and the caller is still returned (ADR 0024).
async fn verify<S: IdentityStore>(
    store: &S,
    parsed: Option<(TokenId, String)>,
    now_ms: i64,
    stamp_failed: impl FnOnce(&StoreError),
) -> Result<Option<Authenticated>, ApiError> {
    let Some(credential) = token_credential(store, parsed).await? else {
        return Ok(None);
    };
    let Some(who) = credential_caller(store, &credential, now_ms).await? else {
        return Ok(None);
    };
    if credential
        .last_seen_ms
        .is_none_or(|seen| now_ms.saturating_sub(seen) >= TOUCH_AFTER_MS)
    {
        if let Err(err) = store.touch_credential(&credential.id, now_ms).await {
            stamp_failed(&err);
        }
    }
    Ok(Some(who))
}

/// How often failed last-use stamps are reported, at most.
const STAMP_REPORT_MS: i64 = 60_000;

/// Failed last-use stamps since the last report, and when that report was: one per router, so
/// one per server process (ADR 0024).
pub(crate) struct StampFailures {
    failed: AtomicU64,
    reported_at_ms: AtomicI64,
}

impl StampFailures {
    pub(crate) fn new() -> Self {
        Self {
            failed: AtomicU64::new(0),
            reported_at_ms: AtomicI64::new(i64::MIN),
        }
    }

    /// Counts one failed stamp; returns the line to report when the last report is a minute old
    /// or more, or later than now (the clock stepped back: reported, so a backward step during
    /// an outage cannot hide failures). The line names the error's kind and a count only: no
    /// credential, no secret.
    fn record(&self, err: &StoreError, now_ms: i64) -> Option<String> {
        self.failed.fetch_add(1, Ordering::Relaxed);
        let last = self.reported_at_ms.load(Ordering::Relaxed);
        if (0..STAMP_REPORT_MS).contains(&now_ms.saturating_sub(last))
            || self
                .reported_at_ms
                .compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return None;
        }
        let failed = self.failed.swap(0, Ordering::Relaxed);
        let kind = match err {
            StoreError::NotFound { .. } => "credential not found",
            StoreError::Backend(_) => "storage error",
            _ => "unexpected error",
        };
        Some(format!(
            "recording last use failed ({kind}); {failed} failed since the last report; the requests were served"
        ))
    }
}

impl<S, A> AppState<S, A> {
    /// Reports a failed last-use stamp through `config.warn`, at most once a minute; the request
    /// that hit it goes on as authenticated (ADR 0024).
    pub(crate) fn stamp_failed(&self, err: &StoreError, now_ms: i64) {
        if let Some(line) = self.stamp_failures.record(err, now_ms) {
            (self.config.warn)(&line);
        }
    }
}

#[cfg(test)]
mod tests;
