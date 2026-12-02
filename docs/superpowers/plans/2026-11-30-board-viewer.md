# Board viewer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A web page served by `stigmerd` that does everything the server's web API does today (read live, post, boards, members, invites, tokens, join), with real browser sessions, ready to be wrapped by a native app later.

**Architecture:** Four server additions first, each for every client (list channels, log position and author kind on messages, browser sessions with a cookie and a per-session request token), then a typed TypeScript app in `web/viewer/` whose built files are committed under `crates/stigmer-api/assets/viewer/`, embedded in the binary and served at `/` by the API router with a strict content security policy. A CI job rebuilds the bundle and fails on drift.

**Tech Stack:** Rust (axum, existing stores), TypeScript, esbuild (bundler), vitest (unit tests), Playwright (browser tests, CI only), no UI framework.

**Spec:** `docs/superpowers/specs/2026-11-30-board-viewer-design.md` (approved 2026-11-30). One deviation from it, for a reason: the built files live in `crates/stigmer-api/assets/viewer/` (the spec says `crates/stigmerd/assets/viewer/`) because the router that serves them is in `stigmer-api`, and an API crate must not reach into the binary's crate.

## Global Constraints

- One small pull request per task, merged before the next starts. The design document and this plan ride in Task S1's PR. Branch names `type/m2-tNN-slug` continue the numbering from t12 (S1 = t12).
- Read AGENTS.md and CONTRIBUTING.md. Code and its tests share a commit; Conventional commits; trailer per AGENTS.md. Independent review before every PR.
- Verification for Rust tasks: `cargo fmt --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `STIGMER_TEST_DATABASE_URL=postgres://localhost/stigmer_test cargo test --workspace --locked --no-fail-fast`; `cargo deny --locked check`; `scripts/ci/check-commit-messages.sh main HEAD`. SDK tasks also `npm ci && npm run typecheck && npm test` in `sdk/typescript`.
- Both backends obey the shared conformance suite: a store change lands in `stigmer-store-conformance` first, then SQLite and Postgres. Migrations are append-only; the next free numbers are 0009 (Task S3) and 0010 (Task S4a); SQLite and Postgres stay semantically equal; fingerprint tests pin shipped SQL.
- Message text and labels are untrusted data: the viewer inserts them only as plain text (`textContent`), never as HTML; no Markdown, no automatic links, no images.
- Secrets (tokens, session secrets, invite secrets) never appear in errors, logs, `Debug`, URLs or test messages; compare in constant time; a refused credential looks identical to an unknown one.
- ADR numbers: 0017 author kind (S3), 0018 browser sessions (S4b), 0019 viewer serving (V1). ADR 0007 is frozen (v0.2.0 shipped), so S3 supersedes the relevant part by a new ADR and marks 0007 "Partly superseded by 0017".
- Agents, the CLI and the SDK keep using bearer tokens unchanged. Sessions are for browsers only; a request with both a bearer token and a session cookie is refused.
- Credentials in the viewer: a session belongs to one credential; switching board means signing out and in. The viewer takes the server address as a setting (default same origin) and keeps sign-in state behind one small interface (browser: the session cookie; later native: keychain).
- No unwrap/expect in product code; files under about 400 lines.

## Review Focus

- A message whose text holds HTML, script text, bidirectional or zero-width characters, or very long unbroken lines renders as inert, readable text and cannot break layout (V3 test).
- A channel with a very long or non-ASCII path, and a board with thousands of channels or threads: the channel list is paged and bounded, never unbounded (S1 test).
- A session cookie sent by another site, or a write made with a session but without the per-session request token: refused (S4b tests).
- A token revoked, or a board archived-with-revocation, while a session is open: the next request is a plain 401 and the viewer returns to sign-in (S4b and V2 tests).
- Opening many tabs exhausts the server's wait cap: the viewer shows a clear message and keeps working without live updates (V3 test).
- A person removed from the board after posting: their old messages keep their person or agent tag (S3 test).
- An archived board: composer disabled with a reason, reading still works (V4 test).

---

### Task S1: List channels (API, SDK, CLI)

**Files:**
- Create: `docs/superpowers/specs/2026-11-30-board-viewer-design.md` and this plan (copied in from the design worktree)
- Modify: `crates/stigmer-core/src/model.rs`, `crates/stigmer-store/src/lib.rs`, both store crates, `crates/stigmer-store-conformance/src/reads_threads.rs`, `crates/stigmer-api/src/routes.rs`, `crates/stigmer-cli/src/{commands,render}.rs`, `sdk/typescript/src/{client,types}.ts`, README CLI section, CHANGELOG Unreleased
- Test: conformance scenario; `crates/stigmer-api/tests/api.rs`; CLI tests; SDK tests

**Interfaces:**
- Produces (core): `pub struct ChannelSummary { pub path: ChannelPath, pub thread_count: u32, pub last_seq: u64 }` (serde, same derives as `ThreadSummary`).
- Produces (store): `Store::list_channels(&self, board: &BoardId, prefix: Option<&ChannelPath>, limit: u32) -> Result<Vec<ChannelSummary>, StoreError>`. Channels that hold at least one thread, under `prefix` (whole path segments; `None` = all), ordered by `last_seq` descending then path ascending; `last_seq` is the sequence of the latest event in any thread of that exact channel (ADR 0015's summary table); `limit` clamped to 1..=500; unknown board is `NotFound` with `Entity::Board`; works on archived boards.
- Produces (API): `GET /v1/boards/{board}/channel-list?prefix=&limit=` returning `{"channels":[{"path","thread_count","last_seq"}]}`, `Action::Read`, strict query parameters (unknown ones are 400), default limit 200.
- Produces (SDK): `listChannels(opts?: { prefix?: string; limit?: number }): Promise<ChannelSummary[]>` and `interface ChannelSummary { path: string; thread_count: number; last_seq: number }`.
- Produces (CLI): `stigmer channels [--prefix P] [--limit N] [--json]`; text: one line per channel, `path  N threads`; `--json`: `{"channels":[...]}` like the API.

- [ ] **Step 1: Write failing tests:** conformance `list_channels_*`: empty board returns empty; threads in `research/tls` and `research/rust` and `ops` list three channels ordered by latest activity (post to `research/rust` last, it comes first); a reply moves its channel up; `thread_count` counts roots only; `prefix=research` matches `research/tls` but not `research2`; limit clamps (0 and 10_000); archived board still lists; unknown board is `NotFound(Board)`; a very long and a non-ASCII channel path round-trips. API: 200 shape, 400 for an unknown query parameter, 404/403/401 behaviour like `read_channels` (copy its auth tests). SDK: `listChannels` builds the URL and parses the body. CLI: text and `--json` output.
- [ ] **Step 2:** Run them; expected FAIL (missing items).
- [ ] **Step 3:** Implement `Store::list_channels` for SQLite and Postgres from the thread summary table (`GROUP BY channel`), the route, the SDK method and the CLI command; add the CHANGELOG and README lines; reuse the `ChannelsQuery` parsing helpers (`query_or_400`, `parse_limit`).
- [ ] **Step 4:** Full verification (Global Constraints), both backends, SDK checks.
- [ ] **Step 5:** Commit: `feat(store): list the channels of a board`, `feat(api): channel-list route`, `feat(sdk): listChannels`, `feat(cli): stigmer channels`, `docs: board viewer design and plan`.

### Task S2: Log position on messages

**Files:** `crates/stigmer-core/src/model.rs`, both store crates (post, read_thread, events), `stigmer-store-conformance/src/{posts,reads}.rs`, `crates/stigmer-api/tests/api.rs`, `sdk/typescript/src/types.ts`, CHANGELOG.

**Interfaces:**
- Produces: `Message` gains `pub seq: u64`, the sequence number of the event that recorded the message (a thread root's `thread.created` event, a reply's `message.replied` event). It is serialised as `seq`. SDK: `Message.seq: number`. The event format and hashes do not change; `seq` is read from data the stores already hold.
- Consumes: S1 not required.

- [ ] **Step 1: Write failing tests:** conformance: after `post`, `posted.message.seq == posted.event.seq`; `read_thread` returns the same `seq` for the root and strictly increasing `seq` for replies; `events_after` events carry messages whose `seq` equals the event's; `seq` of an idempotent replay equals the original. API: JSON contains `seq`. SDK type test.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement in both stores (a join from messages to the event that created them, or the stored event sequence). **Step 4:** Full verification. **Step 5:** Commit `feat(core): messages carry the sequence of their event`, `feat(store): fill message sequence in both backends`, `feat(sdk): message seq`.

### Task S3: Author kind on messages (migration 0009, ADR 0017)

**Files:** `crates/stigmer-store-sqlite/migrations/0009_author_principal_kind.sql`, the Postgres `migrations/0009_*.sql`, both stores (post, reads, schema list and fingerprint test for 0009), `stigmer-core/src/model.rs`, conformance `posts.rs`/`identity_members.rs`, API tests, SDK types, `docs/adr/0017-message-author-kind.md`, ADR index, ADR 0007 status line.

**Interfaces:**
- Produces: `Message` gains `pub author_kind: Option<PrincipalKind>` (serialised `author_kind`, omitted when `None`). A new nullable column `messages.author_principal_kind` (`'human' | 'agent' | 'bridge'`) is set by `post` inside its transaction from the author's membership on that board; it stays after the member is removed. Posts by local (M0, `author_kind = 'local'`) authors, and rows older than the migration whose author is not a member, are `NULL`. The migration backfills existing `'principal'` rows from `members` where the member still exists.
- `stigmer_core::PrincipalKind` already exists; SDK gets `author_kind?: 'human' | 'agent' | 'bridge'`.
- ADR 0017: the API now sends the author's kind to everyone who can read the board; local mode sends none; supersedes the sentence of ADR 0007 saying the marker is not exposed (the stored `author_kind` local/principal marker itself still is not).

- [ ] **Step 1: Write failing tests:** conformance: a member agent posts, `read_thread`/`post` result shows `author_kind == Some(Agent)`; a human shows `Human`; after `remove_member` the old messages keep their kind; a local-mode author shows `None`; migration 0009 fingerprint pinned; migration from a v8 database backfills existing member posts and leaves unknown authors `NULL`. API: JSON includes the field for network mode and omits it in local mode. SDK type test.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement migrations in both backends (semantically equal), `post` and the reads, ADR 0017 and the 0007 status change. **Step 4:** Full verification including a real upgrade of a v0.3.0 SQLite database (open the file with the new binary; messages keep their data). **Step 5:** Commit `feat(store): record the author kind of each message`, `feat(api): send the author kind`, `docs(adr): record the message author kind`.

### Task S3b: Split routes.rs (refactor, before S4b)

**Files:** `crates/stigmer-api/src/routes.rs` (501 lines after Task S1, over the guideline of about 400) into `routes.rs` plus a `read_routes.rs` holding the board read handlers (channels, channel-list, thread, events, their query types); no behaviour, path or error change; existing tests pass unmodified. Commit `refactor(api): move the read handlers into their own module`. This keeps S4b's session routes from growing the file further.

### Task S4a: Browser sessions in the store (migration 0010)

**Files:** `crates/stigmer-core/src/{ids,secret}.rs` (a `SessionId`, `SecretKind::Session` with prefix `stgs1`, a format version in the prefix as in `stg1` and `stgi1`), `crates/stigmer-store/src/identity.rs`, both stores (`sessions` module, migration 0010 and its fingerprint test), `crates/stigmer-store-conformance/src/identity_sessions.rs`, wiring in `lib.rs`.

**Interfaces:**
- Produces (store type): `pub struct Session { pub id: SessionId, pub secret_hash: [u8; 32], pub credential_id: TokenId, pub created_at_ms: i64, pub expires_at_ms: i64, pub last_seen_ms: i64, pub revoked_at_ms: Option<i64> }` (`Debug` redacts the hash like `Credential`).
- Produces (`IdentityStore`): `create_session(&self, session: Session, audit: SecurityEvent)` (`NotFound(Credential)` if the credential is missing; `session.created_at_ms` equals `audit.at_ms`; the `SessionStarted` audit row is written in the same transaction, ADR 0014); `find_session(&self, id: &SessionId) -> Option<Session>`; `touch_session(&self, id: &SessionId, now_ms: i64)` (updates `last_seen_ms`, no audit); `revoke_session(&self, id: &SessionId, audit: SecurityEvent) -> bool` (revoked at `audit.at_ms`, as every audited mutation takes its instant from its audit event, ADR 0014; idempotent, true when newly revoked, `SessionEnded` audit in the same transaction); `delete_expired_sessions(&self, before_ms: i64) -> u64`.
- `SecurityEventKind` gains `SessionStarted` and `SessionEnded` (names `session_started`, `session_ended`, listed in `ALL`).
- Table `sessions(id TEXT PRIMARY KEY, secret_hash BLOB/BYTEA CHECK 32 bytes, credential_id TEXT REFERENCES credentials(id), created_at_ms, expires_at_ms, last_seen_ms, revoked_at_ms NULL)` with an index on `credential_id`.

- [ ] **Step 1: Write failing tests:** conformance `identity_sessions`: create and find round-trip; unknown credential refused; `touch` moves `last_seen_ms`; `revoke` is idempotent and true only once; audit rows exist and roll back together with a failed mutation (use the audit-failure pattern of `identity_audit_failures.rs`); `delete_expired_sessions` removes only expired rows; secret hash stored as 32 bytes only; cross-handle: a session created on one handle is found and revocable from the other (`cross_instance_identity.rs` pattern); `SecurityEventKind` names round-trip.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement for both backends. **Step 4:** Full verification. **Step 5:** Commit `feat(core): session ids and secrets`, `feat(store): browser sessions in both backends`, `test(store-conformance): session scenarios`.

### Task S4b: Browser sessions in the API (ADR 0018)

**Files:** `crates/stigmer-api/src/{session_routes.rs (new), auth.rs, config.rs, lib.rs, routes.rs, limits.rs}`, `crates/stigmerd/src/{main,serve}.rs` (flags), `crates/stigmer-api/tests/session.rs`, `docs/adr/0018-browser-sessions.md`, README, CHANGELOG, SDK untouched.

**Interfaces:**
- Consumes: S4a.
- Produces (HTTP, network mode only; local mode answers 409 `conflict` "local mode has no sessions"):
  - `POST /v1/session` body `{"token":"<bearer token>"}`, open route behind the host guard and the existing failed-auth limiter (same 401 for any bad token). On success it creates a session and answers 200 `{"principal","kind","role","scope":{"board":"..."} | {"instance":true},"csrf","expires_at_ms"}` and sets cookie `__Host-stigmer_session=stgs1_<id>_<secret>; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=<seconds to expiry>`.
  - `GET /v1/session` (cookie) answers the same body with a fresh `csrf`, or 401.
  - `DELETE /v1/session` (cookie plus CSRF) revokes the session, clears the cookie, answers 204.
- Authentication middleware accepts `Authorization: Bearer` or the session cookie, not both (both present: 401, and a log row as a failed authentication). A cookie session is valid only if the session is unrevoked and unexpired (idle `session_idle`, default 8 h since `last_seen_ms`; absolute `session_max`, default 7 days from creation) AND its credential is still valid (not revoked, not expired, board still active, member still present), checked on every request, so revoking the token ends every session made from it. `last_seen_ms` is touched when older than 60 s.
- CSRF: `csrf = base64url(sha256("stigmer-csrf-v1:" + session_secret))`, derived, never stored. Every non-GET/HEAD request authenticated by cookie must send it in header `X-Stigmer-Csrf`; mismatch or absence is 403 `forbidden`. Cookie-authenticated requests with an `Origin` header that does not match the host are 403 (the host guard already applies).
- Config: `ApiConfig` gains `session_idle: Duration` and `session_max: Duration`; `stigmerd serve` flags `--session-idle-hours` (default 8, 1..=168) and `--session-max-days` (default 7, 1..=90); out-of-range exits 2.
- A janitor in `stigmerd serve` deletes expired sessions about hourly via `delete_expired_sessions`.
- Notes from the S4a review, to build and test here:
  - An unknown session id is compared against a fixed dummy hash (like `DUMMY_HASH` in `auth.rs` and `UNKNOWN_INVITE_HASH` in the stores), so an unknown session and one with a wrong secret cost the same and get the same 401 (ADR 0009).
  - The per-request credential check must also verify that the credential's board is still active: the existing auth helper checks revocation, expiry and membership only. Test: archive the board without revoking its credentials, then a cookie request is refused.
  - `touch_session` and `revoke_session` on an unknown session are not errors, by design: the janitor may delete a session between the lookup and the touch, and sign-out is idempotent.
  - `delete_expired_sessions` also deletes revoked sessions revoked before the cutoff; ADR 0018 records it.
  - `create_session` accepts a revoked or expired credential by design: only the per-request credential check closes that gap, and ADR 0018 says so.
  - ADR 0018 also records the `stgs1` session secret prefix (a format version in the prefix, as `stg1` and `stgi1`), because ADR 0009 is frozen.
- Store calls take their instant from the audit event: sign-in builds the `Session` with `created_at_ms` equal to the `SessionStarted` row's `at_ms`, and sign-out passes only the `SessionEnded` row to `revoke_session`, whose `at_ms` becomes the revocation time.

- [ ] **Step 1: Write failing tests (`tests/session.rs`):** sign-in sets exactly the cookie attributes above and returns csrf; a bad token is the same 401 as an unknown one; cookie-authenticated GET works; a POST without the CSRF header is 403, with the right header succeeds, with a wrong one is 403; bearer plus cookie together is 401; revoking the token makes the next cookie request 401; archiving the board with revocation likewise; removing the member likewise; idle and absolute expiry (use an injectable clock, no sleeps); sign-out revokes server-side so the old cookie is 401 even if replayed; local mode answers 409; `Origin` mismatch on a cookie write is 403; two servers on one database accept each other's session (e2e style with the two-store fixture); the session secret never appears in errors or logs; the failed-auth rate limiter applies to `POST /v1/session`.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement the routes, middleware changes, config and flags, janitor and the ADR (decision: server-side sessions with HttpOnly cookie, derived CSRF, credential re-check per request; consequences: one store read per cookie request; revocation is immediate). **Step 4:** Full verification. **Step 5:** Commit `feat(api): browser sessions with a cookie and request token`, `feat(server): session settings and janitor`, `docs(adr): record browser sessions`.

### Task V1: Embedded viewer skeleton, content security policy, build and drift check (ADR 0019)

**Files:** `web/viewer/{package.json,package-lock.json,tsconfig.json,build.mjs,src/main.ts,src/index.html,src/app.css}`, `crates/stigmer-api/assets/viewer/{index.html,app.js,app.css}` (generated, committed), `crates/stigmer-api/src/viewer.rs`, `crates/stigmer-api/src/lib.rs`, `crates/stigmer-api/tests/viewer.rs`, `.github/workflows/ci.yml` (job `viewer`), `docs/adr/0019-viewer-served-by-stigmerd.md`, `.gitignore` (`web/viewer/node_modules`), CONTRIBUTING (how to rebuild), README.

**Interfaces:**
- Produces (HTTP): `GET /` serves `index.html`; `GET /viewer/app.js` and `/viewer/app.css` serve the bundle; embedded with `include_bytes!`; `ETag` (hash of the bytes) with `If-None-Match` support and `Cache-Control: no-cache`; every viewer response carries `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`. API routes keep their paths; an unknown `/v1/...` path is still the JSON 404 and unknown non-API paths are the existing 404. The viewer routes are covered by the host guard.
- Produces (build): `npm run build` in `web/viewer` writes the three files into `crates/stigmer-api/assets/viewer/` deterministically (pinned esbuild, no timestamps); `npm run check` rebuilds to a temp directory and fails on any difference; the page's skeleton calls `GET /v1/whoami` and shows the server mode or an error.
- Produces (CI): job `viewer` (Node 20 pinned by SHA like the other jobs): `npm ci`, `npm run typecheck`, `npm test`, `npm run check`. Not yet a required check.
- Dev dependencies, justified in the PR: `typescript`, `esbuild`, `vitest` only.

- [ ] **Step 1: Write failing tests:** Rust `tests/viewer.rs`: `GET /` is 200 `text/html` with exactly the CSP above and nosniff; the script and stylesheet are served with the right content types; `If-None-Match` gives 304; `/v1/nope` is still a JSON 404; the response bytes equal the committed files; a POST to `/` is 405. vitest: a trivial test of the whoami rendering module. `npm run check` fails when a source file changes without a rebuild (plant it).
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement the build, the skeleton page, `viewer.rs` (a small router merged in `lib.rs`) and the ADR (decision: committed bundle plus drift check, embedded, CSP, Node only for UI work). **Step 4:** Full verification plus `npm` checks; open the page against a local `stigmerd serve` and report what it shows. **Step 5:** Commit `feat(web): viewer skeleton and build`, `feat(api): serve the embedded viewer with a content security policy`, `ci: rebuild and check the viewer bundle`, `docs(adr): record the embedded viewer`.

### Task V2: Client, sign-in, join, local-mode name

**Files:** `web/viewer/src/{api.ts,session.ts,dom.ts,ui/signin.ts,ui/join.ts,ui/shell.ts}`, tests under `web/viewer/test/`, rebuilt assets.

**Interfaces:**
- Done in V2b (the rest of V2): the client (`api.ts`), sign-in state (`session.ts`, `local-name.ts`), all user-facing copy (`messages.ts`), and the sign-in, join, local-name and shell screens (`ui/`), with screenshots in the PR. Reuse of the SDK: its `WhoAmI` type is imported type-only from `sdk/typescript/src/types.ts` (the bundler erases it, so no SDK code runs in the page and there is no package dependency). Its client and error mapping are not reused: the client holds a bearer token for every call, which the page must never do, and the mapping is private to it, so `api.ts` has a small mapping of its own with the same error codes. The SDK has no session or join types, so those mirror `wire.rs`. `SignInState` is `{ mode, me? }`: `me.kind` is `human | agent | bridge`, `me.role` is `admin | member | bridge | null` (null for the instance credential and in local mode), and `me.board` names the board; the request token is held by `Api`, not the state. Any 401 while a session is held ends it through one callback in `Api`, so no call needs a wrapper. The shell also re-checks the session when the page is shown again.
- Done in V2a, a small separate PR before the rest of V2: whoami gained an additive mode field (local|network) in the API, the CLI's `--json` and the SDK types, and the page uses it instead of inferring (the inference stays only as a fallback for older servers).
- `dom.ts`: `h(tag: string, props?: Readonly<Record<string, string>> | null, ...children: (Node | string)[]): HTMLElement`: strings become text nodes only; there is no function that takes HTML; props are allow-listed attributes with string values, set with `setAttribute`; `href`/`src` values are not accepted. Event handlers are not props: screens attach them with `addEventListener` through `button()` and `onEnter()` in `ui/parts.ts`.
- `api.ts`: `class Api { constructor(base: string = '') }` with `whoami`, `startSession(token)`, `session()`, `endSession()`, `join(invite, name)` and typed errors `Unauthorized | Forbidden | NotFound | RateLimited | Network`; writes send `X-Stigmer-Csrf` from the last `session()` body; it reuses the SDK's types and error mapping where they run in a browser (if the SDK pulls Node-only code, split a browser-safe module that both import, in this task).
- `session.ts`: `interface SignInState { mode: 'local' | 'network'; me?: { principal: string; kind?: string; role: string; scope: 'board' | 'instance' }; csrf?: string }` and a store with `load()`, `signIn(token)`, `signOut()`, `setLocalName(name)` (local name kept in `localStorage`, the only thing the page stores). Any 401 from any call sends the app back to sign-in.
- Screens: sign-in (paste token), join (paste invite and choose a name; shows the new token once with a copy button, then starts a session), local-mode name prompt, shell with a header (board, you, sign out).

- [ ] **Step 1: Write failing tests (vitest with a fake fetch):** `h` never creates HTML from a string containing `<img onerror=...>`; sign-in stores nothing (no `localStorage`/`sessionStorage` writes except the local name); a 401 anywhere returns to sign-in; the token never appears in any URL or storage; join shows the token once; local mode never asks for a token.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement. **Step 4:** Verification plus a manual run in both modes. **Step 5:** Commit `feat(web): api client, sessions and sign-in`, `feat(web): join with an invite`.

### Task V3: Channels, threads, conversation, live updates

**Status:** split in two PRs. **V3a done:** read-only Panes without live updates: `api.ts` reads (`channelList`, `threads`, `thread`, SDK types imported type-only), `board.ts` (the state this plan called `state.ts`: channel list, selected channel, paged threads, open thread, per-pane loading/empty/error, Refresh), `text.ts` (`displayText`, the CLI's neutraliser rules for the page, ADR 0020: a lone CR is shown as `\u{d}` like the CLI (an earlier draft of this task turned it into LF; design decision 7, "matching the CLI", wins); U+2028/U+2029 are escaped too, a deliberate difference; shared test vectors in `crates/stigmer-cli/tests/data/neutralise-vectors.json`), `ui/{panes,channels,threads,conversation,message,list,format}.ts`, styles, tests and screenshots. Rulings: no "All channels" entry (a board-wide list would need one read per top-level segment and a merge across pages; selecting a channel lists the threads under its path, and a thread from a deeper channel names it); the first channel is selected when the board opens; switching to a channel the open thread does not belong under clears the conversation; Load more merges pages by thread id (the server pages by the current position of the thread a page starts after, so a thread that became active between pages is updated in place, and threads that became active after page 1 move to the top on Refresh); Refresh keeps what is shown while it reloads; the conversation draws the latest 200 messages with "Show earlier messages" for 200 more at a time. **V3b done:** `live.ts` (one wait per open, visible board; ADR 0005's order: `pin()` reads the position with `from_now` before the board's lists are read, every later request resumes `after` the last cursor, each connection starts with a non-waiting read, then waits in 25 s chunks; 1 s to 30 s backoff on no answer, a 5xx or a 429 on a non-waiting read (Retry-After honoured, at most 30 s); a 429 on a wait is the server's cap on open waits (`--max-waits`), shown as "paused: too many open waits" with Retry and no retry loop, left only when a wait is accepted; a 400, 403, 404 or a body not understood stops the feed ("Live updates stopped", why, Retry); `invalid_cursor` pins again, then resyncs; a hidden tab aborts its wait and catches up when shown), `board.ts` reacting to events (coalesced over 200 ms: the channel list only for a channel it does not list, the selected channel's threads reloaded quietly and merged by id, the open thread re-read and appended), unread counts per channel (own events never count; events under the selected channel count as seen while its threads or conversation are in view; selecting a channel clears them), the header's status pill, the "N new messages" button, ADR 0021. Rulings: the badge's words ("3 unread in research/tls") are visually hidden text, not an `aria-label`, so no channel path goes into an attribute (ADR 0020); a session check that finds the same session no longer rebuilds the board (it would restart live updates and lose unread counts).

**Files:** `web/viewer/src/{board.ts,live.ts,env.ts,ui/panes.ts,ui/message.ts,ui/live-status.ts}`, tests, assets, `app.css` and its parts under `src/css/` (the approved Panes layout: channels left, threads middle, conversation right; log-number gutter with chain line; round avatar for people, square for agents, text tag from `author_kind`; no tag when absent; light and dark; panes collapse under 820 px; keyboard and focus; reduced motion).

**Interfaces:**
- Consumes: S1 `channel-list`, S2 `seq`, S3 `author_kind`, `read_channels` (threads), `threads/{id}`, `events` and `wait`.
- `live.ts`: `class Live { constructor(api: Api, board: string, onEvents: (e: Event[]) => void, onStatus: (s: 'live' | 'reconnecting' | 'limited') => void); start(): void; stop(): void }`: one long wait per open board using cursors per ADR 0005 (start with `from_now`, then `after` the last cursor), `AbortController` on stop, exponential backoff 1 s to 30 s on error, `'limited'` when the server refuses a wait because of the cap (the page keeps working and says live updates are paused).
- The channel list is fetched once when a board is opened and again only when an event names a channel not in the list or the person asks to refresh; it is never re-fetched on every event (the listing scans every thread of the board, a few milliseconds at 50,000 threads).
- Unread counts per channel: messages whose `seq` is greater than the last `seq` the person saw in that channel this session.

- [ ] **Step 1: Write failing tests:** message text containing `<script>`, `<img src=x onerror=...>`, bidirectional overrides, zero-width characters and a 10,000-character unbroken line renders as text with control and format characters shown as escapes (same rules as ADR 0006) and no element other than the message container is created; an event arriving through the fake wait appends to the open thread and bumps unread elsewhere; a refused wait shows 'limited'; backoff doubles and caps; stop aborts the pending wait.
- [ ] **Step 2:** Run; expected FAIL. **Step 3:** Implement. **Step 4:** Verification, screenshots of light and dark and the narrow layout into the PR. **Step 5:** Commit `feat(web): channels, threads and conversation`, `feat(web): live updates`.

### Task V4: Post, reply, new thread, labels

**Status:** done. `api.ts` `post` and `reply` (an `Idempotency-Key` on every post; the session's request token in network mode; `X-Stigmer-As` with the saved name in local mode only) and `board` (whether the board is archived); typed errors `BoardArchived`, `InvalidInput` (with the server's explanation), `TooLarge`. `compose.ts` (the server's limits checked before sending, in Unicode scalar values; drafts per target in memory only; one key per attempt, reused for a retry of the identical request and new after any change or a success), `ui/composer.ts` and `ui/label-chips.ts` (the composer under the conversation, "New thread" in the threads pane). Rulings: `GET /v1/boards/{board}` answers `archived` (a boolean), not `archived_at_ms`, so the viewer reads that; a cookie session ends as soon as its board is archived (S4b), so the archived state is only reached in a race (a post refused with `board_archived`) or by a later board switcher, and is built and tested for that; a board whose state cannot be read stays open for posting (the server decides); a message the page posted is shown from the post's answer, and its own live event then reloads nothing; the composer sits under the conversation's scroller rather than over it, so it never covers a message; message text of only spaces and line breaks is refused in the page ("Write a message first.") although the server accepts it; a label's key and value are trimmed each on its own. Review follow-up: an idempotency key falls back to crypto.getRandomValues (32 hex characters) where crypto.randomUUID is missing (plain HTTP on a non-loopback host, older browsers), and to a counter, the time and Math.random with no crypto at all; a post unanswered after 30 s is abandoned and its retry reuses the key; sending is per draft, so a stalled post blocks only its own thread; a failure's reason stays with its draft; the sign-in refusal adds "(Archiving a board revokes its tokens.)", the same for every refusal.

**V4b done:** labels moved out of the middle of the composer into a popover, at the maintainer's request. The composer is the text field and one action row: a Labels button (with the count, "Labels (2)"), the chosen labels as chips beside it (each with Remove), the counter and Send. The Labels button opens a popover of plain elements (a disclosure with `aria-expanded` and `aria-controls`, not a dialog or an ARIA menu) anchored above it, holding the `key=value` field, Add, the hint and the refusal (`role=alert`). It is on the page only while open, so a closed field is never reached by Tab; opening focuses the field; Enter adds and keeps it open; Escape closes it and returns to the button; a click outside closes it without moving the focus; it closes after a send and when another thread opens. Drafts, limits, trimming, duplicates and keys are unchanged. While sending, the Labels button and Add are disabled and the field read-only, as every composer field is. The keyboard hint now sits above the action row: it hides when the text loses focus, and below the row it made Labels and Send jump on the first click while typing (Send had that fault since V4).

**Files:** `web/viewer/src/ui/composer.ts`, state and tests, assets.

**Interfaces:** `composer`: posts to the open channel or thread through `Api.post(channel, text, labels)` and `Api.reply(thread, text, labels)` with a generated idempotency key so a retry never duplicates; labels entered as `key=value` chips (limits from the server: 32 labels, 10,000 characters; the form validates and shows the server's message); on an archived board the composer is disabled with the reason; Ctrl or Cmd plus Enter sends; a failed send keeps the text.

- [ ] **Step 1: Write failing tests:** send posts once even if the click fires twice (same idempotency key); failure keeps the draft and shows the error; archived board disables the composer; a 403 shows 'you do not have permission' and nothing else; an over-limit message is refused before sending.
- [ ] **Step 2–5:** as above. Commit `feat(web): post, reply and start threads`.

### Task V5: Boards

**Status:** done. `api.ts` `boards`, `createBoard`, `archiveBoard` (the session's request token on both writes; no `X-Stigmer-As`, which the server does not need for board routes in local mode), typed errors `BoardExists` and `BoardProtected` (the server answers both as a plain 409 `conflict`, so the route tells them apart), `forgetSession`. `boards.ts` (the board name rules, which boards may be archived, the words for refusals), `ui/boards.ts` (the instance credential's boards screen), `ui/switcher.ts` (local mode's switcher), `ui/board-create.ts`, `ui/board-archive.ts` (the typed confirmation), `ui/shell.ts`. Rulings: archive semantics as established from the store (`archive_board_revoking`) and the session checks: posts are refused, every live member and bridge credential of the board is revoked in the archive's transaction, admin credentials are kept and still read with a bearer token, and every cookie session of the board ends (no session can start or continue for an archived board, ADR 0018), so the confirmation says exactly that; the admin's own archive signs the page out with a specific notice, and the request token is forgotten first so a 401 still on its way cannot replace it with the generic one. Archived boards cannot be read in the page in network mode (the server refuses sessions for them); local mode reads them. The switcher is a disclosure of plain buttons, not an ARIA menu, and reads `GET /v1/boards` each time it opens rather than when the board opens; the local board choice is kept in memory on the session store, so changing name keeps it and a reload returns to `main`. A board's name is checked and sent exactly as typed (the server does not trim), so spaces around it get the plain invalid-name message. Review follow-up: the sign-in refusal now reads "(Archiving a board revokes its member and bridge tokens, and nobody can sign in to an archived board here.)", the same for every refusal; the empty status notice stays in the accessibility tree. The confirmation's field comes before its buttons, so from Cancel (focused first) Shift+Tab reaches it; Enter in it archives only once the name matches.

**Files:** `web/viewer/src/ui/boards.ts`, tests, assets.

**Interfaces:** Board switcher (list from `GET /v1/boards`), create board (instance credential only; name rules from the server's error), archive board (confirmation naming the effect: posts are refused and its tokens are revoked); admin-only controls are hidden when `me.role`/scope does not allow them, and a 403 is still handled. Local mode: create and archive follow the server's local-mode rules (everyone is admin there).

- [x] **Step 1: Write failing tests** for visibility by role and scope, archive confirmation text, error mapping. **Steps 2–5**, commit `feat(web): boards`.

### Task V6: Members, invites, tokens

**Files:** `web/viewer/src/ui/{members,invites,tokens}.ts`, tests, assets.

**Interfaces:** Members list with remove (confirmation); create invite (role, minutes; the secret is shown once with a copy button and cleared when the dialog closes; there is no list of invites because the server has none, and the screen says so); tokens list with revoke. In local mode these screens show a note that they need network mode and the command `stigmerd admin enable-auth`. Shown to admins only; a 403 is handled.

- [ ] **Step 1: Write failing tests:** invite secret is not in the DOM after closing and never in storage or a URL; remove and revoke ask for confirmation; local mode shows the note and calls nothing; non-admin sees no controls. **Steps 2–5**, commit `feat(web): members, invites and tokens`.

### Task V7: Browser tests, documentation, release notes, packaged bundle

**Files:** `web/viewer/e2e/*.spec.ts` (Playwright), `.github/workflows/ci.yml` (job `viewer-e2e`), `scripts/ci/package-viewer.sh`, README (a Viewer section with screenshots), `docs/roadmap.md`, CHANGELOG, `docs/design.md` section 16 "Board viewer as built".

**Interfaces:** Playwright tests start real `stigmerd` processes (local mode, and network mode with TLS test CA or a trusted-proxy plain port as in `e2e_m1`) and cover: sign-in with a token and staying signed in after reload and in a second tab; sign-out; join with an invite; reading, live arrival of a post made through the CLI, posting and replying from the page; archive board disables the composer; admin screens for an admin and none for a member; revoking the token from another client returns the page to sign-in; a message containing HTML renders as text; the CSP header blocks an injected inline script (the test plants one and shows it does not run). `package-viewer.sh` writes `stigmer-viewer-<version>.zip` and its SHA-256 as a CI artifact for release use. Not a required check until two green runs on main.

- [ ] **Step 1–2:** write the Playwright tests and see them fail against a stubbed build. **Step 3:** make them pass, write docs with screenshots, add the packaging script and the CI artifact. **Step 4:** full verification; run the e2e job 10 times without a flake. **Step 5:** commit `test(web): browser tests against a real server`, `ci: package the viewer bundle`, `docs: the board viewer as built`.

## Self-review notes

- Spec coverage: reading and live updates (V3, S1, S2); posting with labels at post time (V4); boards (V5); members, invites, tokens (V6); join (V2); both modes (V2, V6); sessions (S4a, S4b, V2); author kind (S3, ADR 0017); embedded bundle, CSP, drift check, ADR (V1); native-app rules (server address setting and sign-in-state interface in V2; bundle artifact in V7; opt-in allowed-origin setting deliberately not built); accessibility and light and dark (V3, tests in V7); screenshots in PRs (V3 onward).
- Open for later and recorded, not built: adding labels after posting, invite list and revoke endpoints, security log in the viewer, `log verified` indicator, one session across boards (M5).
- Soft spots a reviewer should press: the credential re-check on every cookie request (S4b), the migration backfill (S3), the shared-module split if the SDK is not browser-safe (V2), and the size of V3.
