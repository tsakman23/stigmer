# 0018. Browser sessions

Status: Accepted; partly superseded by [0024](0024-failed-last-use-stamp-does-not-fail-the-request.md) (a failed last-use stamp no longer fails the request)
Date: 2026-12-01

## Context

The board viewer (docs/superpowers/specs/2026-11-30-board-viewer-design.md, decision 5) lets a
person sign in once with their token and stay signed in, as on any website, across reloads and
tabs until they sign out or the session ends. Until now every request carried a bearer token. A
page that kept the token in script-readable storage would hand it to any script that ever ran in
the page, and a token lives 90 days. The browser therefore needs something it holds without
scripts seeing it, that the server can end at any time, and that a third-party site cannot use.

The options were a token in `localStorage` sent as a bearer header (readable by scripts, and
revocable only by revoking the token itself), a self-contained signed cookie (cannot be ended
before it expires without a server-side list anyway), or a server-side session named by an opaque
cookie. Cookies are sent by the browser on its own, so a cookie session also needs protection
against requests another site makes the browser send (cross-site request forgery).

Agents, the CLI and the SDK keep using bearer tokens; nothing here changes them.

## Decision

**Server-side sessions behind an HttpOnly cookie.** `POST /v1/session` with `{"token": "..."}`
checks the token exactly as a bearer token is checked, and its board must still be active. It
stores a session (migration 10, `sessions`; only the sha256 of its secret) and answers with the
cookie

`__Host-stigmer_session=stgs1_<id>_<secret>; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=<seconds to expiry>`

and the body `{principal, kind, role, scope: {"board": ...} | {"instance": true}, csrf,
expires_at_ms}`. `GET /v1/session` answers the same body for the cookie's session;
`DELETE /v1/session` ends it on the server and clears the cookie (204). Network mode only: local
mode answers 409 `local mode has no sessions` on all three. A session belongs to one credential.
Responses that carry the request token or a cookie are `Cache-Control: no-store`, and no CORS
headers are sent: the API is same-origin for browsers.

- **The `__Host-` cookie name.** Browsers accept a cookie whose name starts with `__Host-` only
  when it is set with `Secure`, `Path=/` and no `Domain`, by the host itself. Without the prefix,
  a page on a sibling subdomain (`evil.example.com` next to `board.example.com`) could set a
  `stigmer_session` cookie for the parent domain and plant a session of its choosing in the
  browser (session fixation). The server reads only `__Host-stigmer_session` and ignores the
  unprefixed name.

- **The `stgs1` prefix.** A session secret has the shape of a token and an invite (16 hex id, 43
  base64url secret, [0009](0009-token-and-invite-format.md)) behind its own prefix `stgs1_`, with
  the format version in the prefix as in `stg1` and `stgi1`. A session secret is never accepted
  as a token or an invite, or the other way round. 0009 is frozen (v0.2.0 shipped), so the new
  kind is recorded here.
- **Every request re-checks everything.** A cookie request is accepted only if the session is
  unrevoked, used within the idle limit (`--session-idle-hours`, default 8, since the last
  request), younger than the absolute limit (`--session-max-days`, default 7, from sign-in;
  checked against both the stored expiry and the current setting), and if the credential it was
  started from would still authenticate (not revoked, not expired, its member still on the board)
  and that credential's board is still active. The credential checks are the bearer checks
  themselves (`credential_caller`), plus the board check, which bearer tokens do not make: archiving
  a board through the API revokes its tokens anyway. A wait in progress re-checks the session the
  same way when it wakes. `last_seen_ms` (of the session and its credential) is written at most
  once a minute, and only for a request that passed every check, the Origin and request token
  included: a refused request does not keep a session alive.
- **The session never outlives its credential.** Its expiry is the absolute limit or the
  credential's own expiry, whichever is first, and `Max-Age` counts to it.
- **`create_session` accepts a revoked or expired credential by design.** The store does not judge
  credentials ([0008](0008-board-isolation-and-credentials.md)); sign-in checks the credential just
  before creating the session, and a credential revoked between the two is caught by the check on
  the next request. The per-request check is what closes the gap. A credential that no longer
  exists when the session is inserted fails the sign-in like a bad token: the same 401, counted
  and logged as a failed authentication.
- **Same 401, same cost.** Every refusal is the plain 401 of
  [0011](0011-authentication-policy-401-403-404.md). An unknown session id is compared against a
  fixed dummy hash, so it costs what a wrong secret costs. `POST /v1/session` goes through the
  failed-authentication limit and log exactly like a bad bearer token (counted before the body is
  read, refunded on success). Cookie failures count against the same limit.
- **Bearer or cookie, not both.** A request with an `Authorization` header and the session cookie
  is a failed authentication (401, logged).
- **Request token (CSRF).** `csrf = base64url(sha256("stigmer-csrf-v1:" + session secret))`,
  derived on demand and never stored. Every cookie-authenticated request other than GET and HEAD
  must send it in `X-Stigmer-Csrf` (compared in constant time), and every cookie-authenticated
  request that sends an `Origin`, reads included, must name the request's own `Host` in it;
  otherwise 403 `forbidden`. This is on top of
  `SameSite=Strict` and the Host/Origin guard of [0003](0003-loopback-bind-and-host-guard.md).
- **Audit.** Sign-in writes `session_started` and sign-out `session_ended` in the same transaction
  as the change ([0014](0014-audit-rows-in-the-mutation-transaction.md)): the session's
  `created_at_ms` is the started row's instant and the revocation time is the ended row's. Rows
  carry the source, the board, the principal and the public ids of the session and its token,
  never the secret, the cookie or the request token.
- **Unknown sessions are not errors** for `touch_session` and `revoke_session`: the janitor may
  delete a session between a request's lookup and its touch, and signing out is idempotent.
- **Janitor.** `stigmerd serve` in network mode calls `delete_expired_sessions(now)` at start and
  then hourly, until shutdown. It deletes sessions past their stored expiry and sessions revoked
  before now. A session that only idled out stays until its absolute expiry; it is refused all
  the same.

## Consequences

- A person signs in once per browser and the token is never kept in the page. Revoking the token,
  removing the member or archiving the board ends every session made from it on the next request;
  signing out ends one session at once and a replayed cookie is refused.
- Each cookie request costs one more store read than a bearer request (the session row) besides
  the credential and member lookups, and a write about once a minute per session. Bearer requests
  cost what they did.
- Sessions live in the database, so with Postgres every server sharing it accepts every session,
  and a sign-out or revocation on one server ends the session on all of them.
- Behind a TLS-terminating proxy ([0010](0010-tls-and-trusted-proxy.md)) the proxy must forward
  the original `Host`, as the Origin check compares against it: the host and port in a cookie
  request's `Origin` must equal `Host` exactly (letter case aside), and default ports are not
  normalised, so `Origin: https://x` with `Host: x:443` is refused.
- The cookie is `Secure` with the `__Host-` prefix, so browsers keep it only over HTTPS (or on
  `localhost`): a trusted-proxy deployment that browsers reach over plain HTTP on a real host name
  will not keep it, and needs TLS at the proxy. Bearer clients are unaffected.
- The viewer is the first client. Single sign-on (M5) can reuse the table, the cookie and the
  request token, and only change how a session is started and what it may span (today one
  credential, so one board or the instance).
