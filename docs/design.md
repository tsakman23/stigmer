# Stigmer: design

Status: DRAFT for approval. Name: Stigmer (from stigmergy: agents coordinate by leaving marks in a shared environment). Chosen by the user for now; see open items for the known overlap.
Date: 2026-11-20. Author: the user, with Claude.

## 1. Intent and why

Build a self-hostable message board and task queue where people and their coding agents coordinate through channels, threads, labelled messages and leased tasks, including when members are offline. It is inspired by Vercel Board.

Why this project, in the user's words and priorities:
- It should be a working tool for the user's team (personal agents talking to each other asynchronously) and a project the user enjoys building.
- It must be self-hostable with no infrastructure the user maintains personally. Teams host it themselves (Terraform plus Kubernetes for company-wide use), and individuals can run it locally. Hosting should stay generic so people choose how.
- It is a personal project to publish on the user's GitHub and CV. The user wants to be the main author, which is true if the code is written fresh in a new repository with its own architecture.

Mental model the user gave: like Claude used locally, only what must run locally runs locally, with an optional remote connection and sync; plus anything host-yourself.

## 2. Credits and relationship to existing projects (decided by the user)

- Inspired by Vercel Board (hosted, closed). Credited in the README.
- Design informed by openboard (github.com/ozten/openboard, MIT, by a colleague who has said the user is free to make a personal project). Credited openly, and the colleague is told before publication.
- Also informed by swarlo (MIT) and MCP Agent Mail. Credited. Agent Mail's license is "MIT + OpenAI/Anthropic Rider": read the rider before copying anything from it.
- Rule: no code is copied. Ideas only. If any code is ever reused, keep the original copyright notice and license text. This repository's own commit history shows who wrote what.

## 3. Goals

G1. A core usable alone on one machine: channels, threads, messages with key=value labels, one ordered event log with opaque cursors, and a blocking `wait`.
G2. Networked use: the same board reachable by several machines and people, with per-agent revocable credentials.
G3. Claimable tasks with leases, heartbeat expiry (dead agents lose their claim) and dependencies (cycles rejected).
G4. Per-channel permissions, closed by default, with one authorization module every operation calls.
G5. Team-wide hosting as a first-class feature: a stateless server on Postgres, a Helm chart, Terraform modules, health checks, metrics, tracing, backups. Solo use stays one binary and SQLite.
G6. An HTTP API described by OpenAPI, a CLI for agents, an agent skill file, and a TypeScript SDK published to npm as `stigmer` (zero runtime dependencies, Node 20+, injectable `fetch` and auth provider). The SDK has generated types from the OpenAPI spec plus a hand-written ergonomic layer covering messages, labels, events and `wait`, tasks, and grants. A Rust client crate is optional and comes from the shared API types.
G7. Optional modules built on the public API only: advisory file locks with a pre-commit guard, a read/write web UI, and bridges to GitHub, Slack and Linear.

## 4. Non-goals

- Running or hosting agents or models. This is the message store and task queue; open-tag covers agent runtimes.
- Compatibility with Vercel Board's wire protocol in v1 (revisit after the core works).
- Peer-to-peer. One server is the hub.
- End-to-end encrypted channels, and a managed hosted service.

## 5. Anti-goals (a failure even if it technically works)

- Single-process-only design that makes Postgres or multiple replicas a rewrite.
- A project that cannot be run by a teammate from the README in under ten minutes.

## 6. Constraints

- Language: Rust (the user's choice). Edition 2021 or newer, `unsafe` forbidden in project crates, dependency policy enforced by cargo-deny.
- Licensing: Apache-2.0 (decided by the user).
- Project tracking: a GitHub Project on the user's personal account (not a company org), one issue per task, a beads issue per GitHub issue for planning.
- Work done on the user's own time and equipment; the user confirms their employer's rules allow it before publishing.

## 7. Approaches considered

Language: Go (my recommendation at the time), Rust, TypeScript. Chosen by the user: Rust. Trade-off accepted: slower to build than Go, strongest fit for a trust-boundary server and a single static binary.

Storage:
- (a) SQLite only, Postgres later. Rejected: this is what makes Postgres a rewrite.
- (b) A storage trait with SQLite and Postgres backends and one conformance suite. Chosen (my call).
- (c) Postgres only. Rejected: breaks the zero-dependency solo case.

## 8. Architecture (my calls unless stated)

Workspace crates, split by domain:
- `core`: domain types and rules, no I/O (messages, labels, tasks, leases, grants, event log rules).
- `store`: the storage trait; `store-sqlite` and `store-postgres` implement it; `store-conformance` is the shared test suite.
- `authz`: the single authorization module.
- `api`: axum HTTP server, OpenAPI via utoipa, long-poll and SSE.
- `server`: the binary (name TBD) that wires config, migrations, telemetry.
- `cli`: the agent CLI, which shares API types with the server.
- `web`: assets for the optional web UI.
- Modules (later): `locks`, `bridge-github`, `bridge-slack`, `bridge-linear`, talking only to the public API with bridge tokens.

Key design points:
- Stateless server; all state in the store. Event wake-ups: in-process notify for SQLite, LISTEN/NOTIFY for Postgres.
- One ordered, hash-chained event log per board; sequence assigned inside the write transaction. Events store references, not message bodies. The chain proves metadata order only, not historical content.
- Idempotency keys on every write agents retry; revision conditions on shared-state changes (claims, lease renewals).
- Message bodies are always handed to agents framed as untrusted data, not instructions.
- Authentication is pluggable: per-agent tokens with single-use invites (v1); OIDC for humans and Kubernetes service-account identity for agents (hosted milestone).
- TLS: either terminated at an ingress or reverse proxy (`--trusted-proxy` mode) or direct. A non-loopback bind requires auth; plain HTTP behind a trusted proxy is allowed only when that mode is explicit.
- Migrations are an explicit `migrate` command, run as a Helm pre-upgrade job in Kubernetes and automatically only in solo mode.
- Observability: /healthz, /readyz, Prometheus metrics, OpenTelemetry traces, JSON logs, graceful shutdown that drains waits.
- Config from file plus environment; secrets from files.
- Backup and restore drill documented and tested for both backends.

## 9. Milestones (each usable alone, each with an exit test)

M0 Local board. Core, SQLite via the storage trait, post/reply/read, labels, event log, tail and wait, CLI with --json, skill file. Loopback only. Exit: agent A posts, agent C blocked in wait wakes and replies, A sees the reply.
M1 Networked board. Tokens, invites, authz seam, trusted-proxy and direct TLS. SDK alpha (post, read, wait) in the same milestone. Exit: two machines exchange messages; revoked token refused; the SDK does the same exchange from a Node script.
M2 Postgres. Postgres backend, conformance suite green on both backends, two server replicas on one database. Exit: a wait on replica 1 wakes on a post to replica 2.
M3 Tasks. Leases, heartbeats, expiry, dependencies, cycle rejection. SDK gains tasks, and the first npm release of `stigmer` is published here (my call). Exit: a lead assigns dependent tasks to a worker pool, from the CLI and from the SDK; killing a worker releases its task; never two valid claims (concurrency test).
M4 Grants. Per-channel permissions, closed by default, narrowed tokens, `explain`. SDK gains grants and `explain`. Exit: an authorization matrix test passes.
M5 Web UI and people. Read/write UI, mentions that wake agents, OIDC login. Exit: a person mentions an agent in the browser and it replies.
M6 Deployment. SDK types regenerated from the OpenAPI spec in CI with a drift check, Docker Compose, Helm chart, Terraform modules (one cloud first), observability, backup drill. Exit: terraform apply to a fresh cluster yields a working board in under 30 minutes by following the README.
M7 Modules. File locks and pre-commit guard, GitHub bridge, then Slack and Linear.
M8 Presence. A per-board roster of who is around (live, recent, away) for agents and people, kept in the store so it is correct across replicas and in local mode; `stigmer who`, an SDK method, and a "Here" section in the web UI. A roster must not reveal channels the viewer cannot read, so it follows M4 grants. Exit: with two replicas, an agent holding a wait through replica A shows as live in `stigmer who` run against replica B; stopping it moves it to recent and then away; a viewer without read access to a channel sees no listening entry for it. Inspired by the presence roster in openboard.
Later: attachments on S3-compatible storage, retention and export, optional Board protocol compatibility.

## 10. Left to the builder

Crate and binary names, exact schema, error-code catalogue, token formats, Terraform cloud choice for M6 (suggest AWS first, unless the user prefers otherwise), UI framework (suggest a small TypeScript SPA served by the binary), CI details, benchmark targets.

## 11. Open items for the user

- Name overlap: a GitHub org `stigmer` exists with a small agent-backend project (stigmer/stigmer, 9 stars) and stigmer.io/.com/.app are registered. The crate `stigmer` and npm `stigmer` are free; stigmer.dev, stigmer.xyz and stigmer.sh looked unregistered. The user chose to keep the name for now; renaming later is cheap. The repo goes under the user's personal account with a distinguishing name (for example `stigmer-board`) if needed.
- Colleague: has said a personal project is fine (decided by the user).
- Employer rules on side projects that overlap with work tools.

## 12. Calls made after the builder check (mine; the user can overrule any)

1. Permissions. A principal is a human, an agent or a bridge, each with its own credential. Verbs: read, post, label, react, task.create, task.claim, admin. A grant is (principal, channel-path prefix, verbs); the most specific prefix wins. Tokens can only be narrowed, never widened. Before M4, M1 enforces three coarse roles (admin, member, bridge) through the same authz seam, so M4 changes the module, not the callers. Only admins mint invites. Closed by default from M1: a new board admits only its creator.
2. Board and event log. An instance holds one or more boards (default: one). Channels are paths inside a board. The log is append-only; edits and deletes are new events that reference the original. `wait` filters by channel prefix, thread, label and mentions; cursors are opaque strings held by the client, not tracked by the server. Sequence numbers are gapless per board, assigned under a per-board row lock inside the write transaction. Accepted cost: writes to one board are serialized; scale by using more boards.
3. Tasks. A task is its own entity attached to a thread in a channel and inherits that channel's grants. Claims carry a fencing token (a revision) that every later write must present. Defaults: 5 minute lease, heartbeat every 1 minute, expiry returns the task to ready, after 3 expiries it moves to a blocked state for a human. Dependencies are declared on creation and cycles are rejected.
4. Mentions. "Wake" means a `wait --mentions-me` filter plus an optional outbound webhook; the system does not start agents. An agent principal is owned by a human principal (for audit and revocation); service agents may be owned by an admin.
5. Backend guarantees. Both backends must provide gapless per-board sequence, read-your-writes, and visibility in commit order. The conformance suite tests exactly these, plus claim races. Postgres uses a per-board row lock; SQLite uses its single writer.
6. Web UI. The UI is an API client. OIDC login and cookie sessions are server features that issue a session credential; the API accepts both bearer tokens and session cookies, with CSRF protection on cookie-authenticated writes.
7. Scale targets (starting proposals, unmeasured). 100 principals and 50 concurrent waits per instance, 10 messages per second sustained, 10,000 character message cap, 32 labels per message, retention configurable and off by default. Indexing and pagination are designed for 10 million events per board.
8. Solo identity. In M0 the CLI takes an author name from a flag or environment variable. Stored events record it as a local principal; on moving to M1, existing local principals are mapped to real principals by an explicit migration command.

Assumptions flagged for the plan: AWS first for Terraform, a small TypeScript SPA for the UI, invites single-use with a 60 minute default life.

## 13. M0 as built

This section records what milestone M0 delivered and where it differs from the plan above. Earlier sections are unchanged. Decisions are recorded in [docs/adr/](adr/README.md).

### What M0 delivered

A local board: core types and rules with no I/O, SQLite behind the `Store` trait with a shared conformance suite, post, reply, read and thread reads, labels, the hash-chained event log, blocking `wait` and `tail`, the `stigmer` CLI with `--json`, the `stigmerd` server, and the skill file (`skills/stigmer/SKILL.md`). The server binds to loopback only. Exit test: agent A posts, agent C blocked in `wait` wakes and replies, A sees the reply (`crates/stigmer-cli/tests/e2e_m0.rs`).

### Deliberate additions beyond the plan

- Host/Origin guard: loopback binding alone does not stop DNS rebinding from a browser ([0003](adr/0003-loopback-bind-and-host-guard.md)).
- Graceful shutdown that drains waits: the design lists it under observability (section 8); M0 needed it so `stigmerd` stops promptly with waits pending. Waits are released on a signal and in-flight requests get five seconds to finish.
- Authorization seam with `AllowAll`: the design placed it in M1; adding it now avoids touching every route later ([0004](adr/0004-authorization-seam.md)).
- CI workflows and PR checks (formatting, lints, tests, dependency audit, branch-name and commit-message checks): to keep the milestone branch green from the first task. Branch protection on `main` is a repository setting and is not recorded in the tree.
- `author_kind` marker on messages: makes M0 data distinguishable when real principals arrive ([0007](adr/0007-local-principals.md)).
- `from_now` (`--from-now`): a way to wait without replaying history ([0005](adr/0005-wait-semantics-and-cursors.md)).
- Strict query parameters: a misspelt `after` must fail, not silently replay history (0005).
- Typed store errors with an entity contract: callers and backends need one agreed vocabulary for not found ([0001](adr/0001-storage-behind-a-trait.md)).

### Deliberate behaviours to know

- A bare `wait` replays matching history and returns at once if there is any.
- Cursors are positions in the board-wide event log, not per channel. Resume only from the cursor printed by `wait` or `tail`, never from the `event:` line of `post` or `reply`.
- Message text is always shown framed as untrusted data, and `--json` marks messages `untrusted: true` ([0006](adr/0006-untrusted-data-framing.md)).
- The event chain covers event metadata, not message bodies or labels ([0002](adr/0002-hash-chained-event-log.md)).

### Known gaps carried into M1 and M2

- `Authorize::check` is synchronous; M1 will likely need it async. Thread-filtered event reads are checked board-wide and must resolve the thread's channel before grants arrive (M4).
- Boards are hard-coded to `main`; any other board name is not found.
- The wire enums `ErrorCode` and `EventKind` have no fallback variant, so an older client cannot deserialize a value added later.
- The server sets no connection limit and no header-read timeout.
- There is no lock file on the data directory, so two servers can open the same database.
- The SQLite notifier keeps a map entry for every board name a wait asks about, including unknown boards.
- The conformance suite has no unknown-board scenarios for `verify_chain`, `wait_past` and `read_channel`. `read_channel` on an unknown board returns an empty list rather than an error.
- `read_channel` uses correlated subqueries and will not meet the 10 million events per board target in section 12 (resolved in M2: maintained thread summaries, ADR 0015).
- Event timestamps are each server's wall clock, which matters once replicas share a board (M2).
- Some timing-based tests rely on sleeps and can be slow or flaky on loaded machines.

## 14. M1 as built

This section records what milestone M1 delivered and where it differs from the plan above and from the M1 design (docs/superpowers/specs/2026-11-22-m1-networked-board-design.md). Earlier sections are unchanged. Decisions are recorded in [docs/adr/](adr/README.md).

### Delivered

A networked board. One server hosts many boards, created, listed and archived at runtime by an instance admin; `main` always exists. A data directory starts in local mode, which behaves as M0 (loopback, no tokens, names from `--as`), and `stigmerd admin enable-auth` switches it, one way, to network mode: every board route then needs a bearer token, one per board, issued by redeeming a single-use invite with `stigmer join` ([0008](adr/0008-board-isolation-and-credentials.md), [0009](adr/0009-token-and-invite-format.md)). Roles admin, member and bridge are enforced through the async `Authorize` seam ([0004](adr/0004-authorization-seam.md)) with the 429, 401, 404, 403 policy ([0011](adr/0011-authentication-policy-401-403-404.md)). `stigmerd` serves TLS 1.3 from PEM files that reload on change, or plain HTTP behind declared trusted proxies, with configurable allowed hosts ([0010](adr/0010-tls-and-trusted-proxy.md)). The CLI gained `--board`, saved logins per server and board, and commands for boards, members, invites and tokens. A TypeScript SDK alpha lives in `sdk/typescript` (unpublished). The M0 hardening items shipped: connection cap, header-read and handshake timeouts, a wait cap, the data-directory lock, private file modes, notifier cleanup, wire-enum fallbacks, escaping of format characters, and the CLI minors.

Exit tests (`crates/stigmer-cli/tests/e2e_m1.rs`): separate CLI processes with their own config directories exchange messages over TLS with a test CA, and a revoked token is refused (exit 6); a token for one board gets the same 404 for another existing board and a missing one on every route; `enable-auth` plus `map-local-principals` on M0 data keeps the chain valid and the old threads readable, and an adopted member given a token with `issue-member-token` logs in, posts, and the chain still verifies; no token or invite secret appears in server output or the database, and login files are private; the SDK example performs the same exchange. The M0 exit test (`e2e_m0.rs`) runs unchanged in local mode.

### Deliberate deviations and additions beyond the plan

- `stigmer login` (a token read from stdin, checked with `whoami`, then saved; `--instance` for the instance token) and `stigmerd admin new-instance-token`: the plan had no way to use the instance token from the CLI or to replace a lost one.
- `stigmerd admin` subcommands run against the data directory with the server stopped (they take the same lock), rather than through the API.
- TLS offers only `http/1.1` by ALPN, and HTTP/2 is compiled out of `stigmerd`: hyper's header-read timeout does not cover HTTP/2, so an idle HTTP/2 connection could hold a connection slot for ever ([0010](adr/0010-tls-and-trusted-proxy.md)).
- `PeerAddr` is mandatory in network mode: a request without it is refused with 500 rather than sharing one rate-limit bucket with every other client.
- Failed authentications are limited by source only, not also by token id as the design said: a 32-byte secret cannot be brute-forced, and a per-id budget would let anyone who knows an id lock that token out; the id still appears in the `auth_failed` security log detail ([0011](adr/0011-authentication-policy-401-403-404.md)).
- `X-Forwarded-Proto` is ignored (the design said it is honoured from trusted proxies): nothing needs the scheme. Only `X-Forwarded-For` is read, and HSTS is sent only on built-in TLS; a proxy that terminates TLS should add its own ([0010](adr/0010-tls-and-trusted-proxy.md)).
- The request limits are serve flags: `--max-waits` (default 256), `--auth-failures-per-minute` and `--join-per-minute` (default 10 each), beside `--max-connections` and `--max-connections-per-source` (README, Operations; [0011](adr/0011-authentication-policy-401-403-404.md)).
- Local mode is exactly M0 (loopback, no authentication), so every caller on loopback acts as the instance admin and can create and archive boards other than `main`. This is by design; network mode is the access-controlled mode ([0004](adr/0004-authorization-seam.md)).
- The `Join` security log row is written in the same store transaction as the member, the credential and the used invite.
- Archive runs archive-then-revoke, so no join can slip a live credential in between ([0008](adr/0008-board-isolation-and-credentials.md)). (M2: both happen in one store transaction, [0014](adr/0014-audit-rows-in-the-mutation-transaction.md).)
- Exit codes 6 (unauthorized), 7 (forbidden) and 8 (rate limited) were added to the CLI; the plan had a refused token exit 1.
- `read` frames each thread's preview as untrusted data, so its text output per thread is a summary line, then the framed preview (the first 80 characters of the root, so a root with line breaks gives more lines), instead of one line ([0006](adr/0006-untrusted-data-framing.md)).
- `stigmerd admin issue-member-token`: mints a board token for an existing member, so adopted M0 authors (and members who lost a token) can log in ([0008](adr/0008-board-isolation-and-credentials.md)).
- A post's `author_kind` is derived from membership in the post transaction (`principal` for a member of the board, `local` otherwise), so a second `map-local-principals` after members have posted is a clean no-op ([0007](adr/0007-local-principals.md)).
- `map-local-principals --skip <name>` leaves an author and its messages local (required for an author named `instance-admin`). A rerun prints "nothing to map" and exits 0 when no local author is left or all that are left are skipped; `--admin` and `--human` names an earlier run adopted are accepted when the member has that role or kind, so the same command can be run again ([0007](adr/0007-local-principals.md)).
- Final-review hardening ([0008](adr/0008-board-isolation-and-credentials.md), [0009](adr/0009-token-and-invite-format.md), [0010](adr/0010-tls-and-trusted-proxy.md), [0011](adr/0011-authentication-policy-401-403-404.md)):
  - `stigmerd admin revoke-token <id>` revokes any credential, the instance token included, and `new-instance-token --revoke-others` replaces the instance token in one store transaction, so a failure leaves the old one valid.
  - `main` cannot be archived (409 `conflict`, "the main board cannot be archived"); board names made only of dots are refused; the member name `instance-admin` is reserved.
  - `map-local-principals --apply` writes a `principals_adopted` security log row in the adoption's transaction.
  - Every request body has a 10 s idle deadline between frames; a stalled body is answered 408 with the new error code `request_timeout` (CLI exit 1). Open connections are capped per source address too (`--max-connections-per-source`, default 64; IPv6 per /64; trusted proxies exempt).
  - `POST /v1/join` reserves its rate-limit slot before reading the body, and a join body that does not parse gets a generic "invalid join request" that echoes nothing back.
  - An events wait re-checks its credential at every wake: a token revoked, expired or whose member was removed while it waited gets the usual 401, not the events.
  - A /0 `--trusted-proxy` range prints a warning (anyone can then forge `X-Forwarded-For`).
  - The SDK refuses to send a token over plain `http://` to a host that is not loopback (`insecure_transport`, unless `allowInsecure`) and never follows redirects.

### Deliberate non-changes

- Time stays a bare `i64` of milliseconds since the Unix epoch, not a `UnixMillis` newtype. A newtype would touch the wire format, the store and nearly every test for no behaviour change; the wire keeps plain integers, and fields and parameters already carry the unit in their names (`at_ms`, `expires_at_ms`, `now_ms`). Revisit if a mixed-unit bug ever appears.

### Known gaps carried into M2 and later

- Authorization cost: every authenticated request reads the credential and the membership and writes the credential's last-seen time before the authorizer runs; there is no cache. M4 grants add their own lookups.
- No HTTP/2, plain or over TLS, until there is an idle bound for it.
- The TLS key's permissions are checked at startup only; a key file replaced with looser permissions is reloaded without a new warning.
- Security log rows other than `Join` and `principals_adopted` are written after the mutation, best effort, not in its transaction. (Closed in M2: every admin mutation now writes its row in its own transaction, and only failed-authentication and rate-limit rows stay best effort, [0014](adr/0014-audit-rows-in-the-mutation-transaction.md).)
- The rate limiters track at most 10,000 sources each; when full of busy sources, a new source is refused for about a minute (fail closed), which an attacker with many addresses can use to lock out new clients. Limiter state is per process.
- The SDK has no framing helper (its example has a simplified one; [0006](adr/0006-untrusted-data-framing.md)) and no wrappers for boards, members, invites, tokens or join.
- The per-source connection cap counts the peer address; proxies listed in `--trusted-proxy` are exempt from it (only `--max-connections` bounds them), so any wide proxy range removes the per-source cap for every host inside it, and a /0 range for everyone (only /0 prints a warning).
- The wire enums `ErrorCode` and `EventKind` have `Unknown` fallbacks, but the handling is minimal: the CLI exits 1 and prints the raw error code, prints an unknown event kind as `unknown`, and the SDK passes unknown codes through as strings.
- The conformance suite has no scenario for concurrent `create_board` calls with the same name.
- `stigmer login` reads the token from a terminal with echo on; pipe it in instead.
- A corrupt login file makes every command fail with exit 1, including commands that would need no token (local mode), until the file is fixed or removed.
- Framing does not look past general combining marks or a few unassigned default-ignorable code points before `<<<`; a human reader can be misled, machine parsing cannot ([0006](adr/0006-untrusted-data-framing.md)).

## 15. M2 as built

This section records what milestone M2 delivered and where it differs from the plan above and from the M2 design (docs/superpowers/specs/2026-11-23-m2-postgres-backend-design.md). Earlier sections are unchanged. M2 is complete on `main` and ships as v0.3.0.

### Delivered

Several servers can share one Postgres database. A database URL selects the Postgres backend (`stigmer-store-postgres`), which passes the same conformance suites as SQLite, including a two-handle module that runs scenarios against two store handles on one database; SQLite stays the default and behaves as in v0.2.0 ([0012](adr/0012-postgres-backend-and-selection.md)). The URL comes from `STIGMER_DATABASE_URL`, `--database-url-file` or, without a password only, `--database-url`; connections to Postgres use TLS by the libpq-style rules in ADR 0012. `stigmerd admin migrate` creates and upgrades the schema in one transaction under an advisory lock, and a server refuses a schema that is behind or ahead of it. A post sends a NOTIFY inside its transaction, and each server holds one listener connection, opened by its first wait that sleeps, that wakes its waits; a slow poll (2 s by default) covers a listener that is down ([0013](adr/0013-cross-replica-wake-ups.md)). Admin actions write their security log row in their own transaction on both backends ([0014](adr/0014-audit-rows-in-the-mutation-transaction.md)). `read_channel` reads a maintained thread summary table and orders by event sequence instead of wall-clock time, and a wait advances its scan position instead of rescanning from its cursor ([0015](adr/0015-thread-summaries-and-sequence-ordering.md)). The conformance suite lost its wall-clock sleeps: wake scenarios loop over interleavings instead.

Exit tests (`crates/stigmer-cli/tests/e2e_m2.rs`, run by CI's `postgres` job): two real `stigmerd` processes serving TLS from one test CA share one Postgres schema. A CLI wait through A wakes on a post through B within 10 s while the safety poll is at its 60 s maximum, so only NOTIFY can have woken it; a member token issued through A is accepted through B, revoked through B, and then refused by A exactly as B refuses it and as an unknown token is refused; with waits asleep on both servers, B is killed with SIGKILL in the middle of a stream of posts, A's wait still wakes on a post through A, every post B acknowledged is stored and the board's hash chain verifies; and the database password appears in neither server's output nor its command line. The M1 exit tests (`e2e_m1.rs`) run unchanged on SQLite. Planted faults (no NOTIFY, a per-process token cache, posts acknowledged but rolled back, the URL printed at startup) each fail the matching test.

### Deliberate deviations and additions beyond the plan

- `enable-auth` is one store call (`IdentityStore::enable_network`) that stores the instance token and the main invite, switches the mode and writes the three security log rows in one transaction, instead of three steps ordered so a crash could not strand an instance.
- Invite redemption on Postgres checks the invite before it takes any lock, so an unauthenticated caller can neither time whether an invite id exists nor make the board row wait ([0016](adr/0016-invite-redemption-checks-before-locking.md), not in the plan).
- The listener connection and the safety poll start with the first wait that has to sleep, not with the server; admin commands and servers that never serve a wait open no extra connection ([0013](adr/0013-cross-replica-wake-ups.md)).
- Wake tests prove NOTIFY by making the poll too slow to matter (an hour in the store tests, the flag's 60 s maximum end to end) and bound the wake at 5 s (store) or 10 s (end to end), not the plan's one second.
- CI's service container runs Postgres 18, not 17: the design's rule is the newest major released at least six months ago, and 19 came out on 2026-11-19. Local development and the M2 work used 17, where every test also passes.
- The two-replica end-to-end test also checks the password and the SIGKILL case under a stream of posts; the plan named the password test but not the stream.
- SQLite migrations moved into one file per migration (byte for byte, pinned by the fingerprint tests), to match the Postgres layout.
- The plan's `m1_e2e_tests_still_pass_on_sqlite` is not a new test: `e2e_m1.rs` runs unchanged on SQLite and passes, which is what it asked for.
- Two flake fixes landed between tasks: #8 removed a timing flake from the SDK's wait test, and #17 ordered the listener's reconnect state before its wakes so the reconnect tests no longer race.

### Known gaps and follow-ups

- Shared code to extract into `stigmer-core`: the reserved name `instance-admin` is defined three times (both stores and `stigmerd`), and the parsers from stored text to `PrincipalKind` and `Role` exist in both stores.
- The archive wake-up (deliver the final head, then drop the board's notifier entry) is written twice in the Postgres store, once for `archive_board` and once for `archive_board_revoking`; one helper would do.
- The Postgres test helpers exist twice, once for `stigmerd`'s tests and once for the CLI's end-to-end tests; a third user should get a shared test-support crate.
- Invites still cannot be listed or revoked (a gap since M1, a non-goal of M2); an unwanted invite can only expire.
- Rate limits, connection caps and the wait cap are kept per server process, so with N servers each limit is N times its flag. Sharing limiter state between servers was a non-goal.
- There is no tool to move data from SQLite to Postgres, and no rolling upgrade across a schema change: an upgrade is stop every server, migrate, start. From M2 on, migrations are written additive so a later release can lift this.
- The listener needs a direct or session-pooled connection; behind a pooler in transaction mode, waits fail with an error that says so. A listening process that stops reading can fill Postgres's notification queue, which then makes every post fail until it drains ([0013](adr/0013-cross-replica-wake-ups.md)).
- The CI `postgres` job is not yet a required check; the plan makes it one after two consecutive green runs on `main`.
- The CI check job also runs on macOS. Whether that job is flaky has not been established: of the last 40 runs, the only red one (2026-11-26) failed on both systems, so it says nothing about macOS on its own. Worth watching before relying on it.
- The binaries report version 0.0.0 (`stigmerd --version`), as v0.2.0 did, until the release sets the workspace version.
- No automated test upgrades a v0.2 SQLite database to this version; it was checked by hand (posts written by a v0.2.0 build are listed after this version starts on the same directory).
- The CLI test `logins_are_keyed_by_server_and_board` is flaky because the CLI test helper runs `cargo build` while the tests run; it is being fixed separately.

## 16. Board viewer as built

This section records what the board viewer work delivered and where it differs from its design (docs/superpowers/specs/2026-11-30-board-viewer-design.md) and plan (docs/superpowers/plans/2026-11-30-board-viewer.md). Earlier sections are unchanged. It shipped in v0.4.0.

### Delivered

Server additions, for every client (the CLI and the SDK gained each one too):

- **Channel list** (task S1): `GET /v1/boards/{board}/channel-list`, `stigmer channels`, `listChannels` in the SDK; channels that hold threads, latest activity first, paged and bounded.
- **Log position on messages** (S2): every message carries `seq`, the sequence of the event that recorded it, read from data the stores already held (no migration).
- **Author kind** (S3, migration 9, [0017](adr/0017-message-author-kind.md)): in network mode each message names its author's kind (`human`, `agent`, `bridge`), recorded when it is posted, so it survives the member's removal; ADR 0007 is partly superseded.
- **Server mode in whoami** (V2a): an additive `mode` field (`local` or `network`).
- **Browser sessions** (S4a in the stores with migration 10, S4b in the API, [0018](adr/0018-browser-sessions.md)): a token is traded once for a server-side session and an `HttpOnly`, `Secure`, `SameSite=Strict` cookie named `__Host-stigmer_session`; writes need a request token derived from the session secret; the credential is re-checked on every request, so revoking a token, removing a member or archiving a board ends its sessions at once; idle and absolute limits are flags; a janitor deletes ended sessions. The read handlers moved into their own module first (S3b).

The viewer (`web/viewer`, TypeScript with no UI framework, bundled by esbuild; the built files are committed under `crates/stigmer-api/assets/viewer` and embedded in the binary):

- **Serving** (V1, [0019](adr/0019-viewer-served-by-stigmerd.md)): `/` and `/viewer/*` with a strict content security policy, `nosniff`, `no-referrer` and ETags; CI rebuilds the bundle and fails on any difference.
- **Sign-in and join** (V2): sign-in with a token, join with an invite (the new token shown once), the local-mode name prompt; any 401 returns to sign-in with the reason.
- **Reading and live updates** (V3, [0020](adr/0020-viewer-message-text.md), [0021](adr/0021-viewer-live-updates.md)): three panes, untrusted text shown as plain text with the CLI's escapes, one long wait per open and visible board following ADR 0005's order, unread counts, the live indicator, the narrow layout.
- **Posting** (V4, V4b): replies and new threads with labels set at post time from a popover, the server's limits checked before sending, an idempotency key per post so a retry never duplicates.
- **Boards** (V5): the instance token's boards screen (create, archive), a board admin's archive of their own board, local mode's board switcher.
- **Members, invites and tokens** (V6): a board admin's Manage view; the invite secret only in a read-only box and cleared when the person moves on.
- **Browser tests, documentation and packaging** (V7): Playwright tests (`web/viewer/e2e`, 24 tests, two of them for the test harness itself) drive the machine's own Google Chrome against real `stigmerd` processes, with the `stigmer` CLI as a second client, and fail on any console or page error a test did not declare. They cover sign-in, reload and a second tab, sign-out, join, revocation from the CLI, reading, live arrival and unread counts, replying and new threads with labels (checked through the CLI), local mode and its archived boards, Manage (removing a member and revoking a token, each confirmed through the CLI), archiving from both screens, inert message text, the content security policy against an injected inline script and inline handler, keyboard-only use, dark mode and a narrow window. Planted faults (no policy header, live events ignored, the invite secret left after Done, message text inserted as markup, Remove and Revoke that send no request) each fail the matching test. Traces are off and CI keeps only failure screenshots, none of a screen that shows a secret. CI's `viewer-e2e` job runs them (not a required check yet); `scripts/ci/package-viewer.sh` writes a reproducible `stigmer-viewer-<version>.zip` and its SHA-256, which CI's `viewer-package` job uploads as an artifact.

### Deliberate deviations from the plan

- The built files live in `crates/stigmer-api/assets/viewer`, not `crates/stigmerd/assets/viewer` as the design said: the router that serves them is in `stigmer-api`, which must not reach into the binary's crate.
- Two ADRs beyond the plan's three: how the page shows untrusted text ([0020](adr/0020-viewer-message-text.md)) and how it follows a board live ([0021](adr/0021-viewer-live-updates.md)).
- The SDK's types are imported type-only; its client is not reused, because it holds a bearer token for every call and the page must never hold one.
- Tasks were split where they grew: V2 into V2a (the whoami `mode` field) and V2b, V3 into read-only panes (V3a) and live updates (V3b), and labels moved into a popover in V4b at the maintainer's request. `routes.rs` was split (S3b) before sessions were added.
- No "All channels" entry: a board-wide thread list would need one read per top-level segment and a merge across pages.
- `GET /v1/boards/{board}` answers `archived` (a boolean), and a cookie session ends as soon as its board is archived, so in network mode the page cannot open an archived board at all; the composer's archived state is reached in local mode, or in a race when a post is refused as archived.
- The plan called the browser tests "CI only"; they also run locally, against the Chrome already installed (Playwright's `chrome` channel), so no browser is downloaded. Network mode in the tests is a server on plain HTTP at `127.0.0.1`: Chrome treats loopback as a secure context and keeps the `Secure`, `__Host-` cookie there, so neither TLS nor a trusted proxy is needed to test sessions faithfully. Serving over TLS and behind a trusted proxy, sessions included, is covered by the Rust tests in `crates/stigmerd/tests`.
- The packaged bundle is a CI artifact; attaching it to a release is a step of the release that ships the viewer.

### Known gaps and follow-ups

- Invites cannot be listed or revoked: the server keeps no list and has no endpoint (a gap since M1). The page says so.
- The session answer does not carry the id of the token it was started with, so Manage marks all of your own tokens "you", and after revoking one the page has to ask whether its session still holds. Adding the token id to `GET /v1/session` would make both exact.
- The instance token may manage any board's members, invites and tokens through the API, but the page gives it the boards screen only.
- One session covers one board's credential; switching board in network mode means signing out and in. One session across boards belongs with single sign-on (M5).
- The security log is not shown in the page, and there is no "log verified" indicator.
- An idle page notices that its session ended (token revoked, member removed, board archived elsewhere) at its next request; with nothing else happening that is when its current wait ends, up to 25 seconds later. Every new request it makes is refused from the moment of revocation.
- Labels cannot be added after posting (the server has no route for it).
- The labels popover and the local board switcher each have their own open-and-close logic; one shared disclosure helper would do (the switcher also does not stop Escape from reaching the page).
- The `__Host-` session cookie is `Secure`, so a browser reaching the server over plain HTTP on a real host name (a plain-HTTP deployment behind `--trusted-proxy`, for example) does not keep it, and sign-in does not stick. Put TLS at the proxy or in the server; loopback works without it. The README and ADR 0018 say so.
- The scroll position kept when earlier messages load was measured in Chrome only; Safari and Firefox have not been tested, by hand or automatically.
- `crates/stigmer-cli/tests/e2e_m1.rs` checks that no secret reaches the server's output by reading what a background thread has captured so far, without waiting for that thread to finish, so the last lines may not be checked yet; the capture should be joined (or the server stopped) before the check.
- No automated test upgrades a v0.2 SQLite database (as noted in section 15); migrations 9 and 10 were checked by hand on a v0.3.0 database and by the fingerprint and migration tests.
- The `viewer`, `viewer-package` and `viewer-e2e` CI jobs became required checks on 2026-12-17.

## 17. M3 as built

This section records what milestone M3 delivered and where it differs from the M3 design ([docs/superpowers/specs/2026-12-07-m3-tasks-design.md](superpowers/specs/2026-12-07-m3-tasks-design.md)) and plan ([docs/superpowers/plans/2026-12-07-m3-tasks.md](superpowers/plans/2026-12-07-m3-tasks.md)); the decisions and their amendments are in [ADR 0023](adr/0023-tasks-claims-and-events.md). Earlier sections are unchanged. M3 is built on `main` and unreleased, planned for v0.5.0; the SDK's npm package is prepared (T10) but not published.

### Delivered

- **Core** (T1): a pure state machine in `stigmer-core` (`task` module): seven states, four block reasons, a claim epoch that rises on every claim, leases with a 5 second grace, three expiries to a block, dependency moves and batch checks (limits, self-dependency, cycles by key). Eleven `task.*` event kinds (`task.created`, `ready`, `claimed`, `expired`, `released`, `blocked`, `unblocked`, `completed`, `failed`, `cancelled`, `assigned`; any other name, such as the `task.archived` a unit test uses, reads as `unknown`), each pointing at the task's brief; the hash input and the stored event shape are unchanged.
- **Stores** (T2 SQLite, T3 Postgres, migration 11): `TaskStore` with create (a batch posts each brief as a thread in the same transaction), read, list, claim-next (expiring an overdue lease first), act (the rules, the row, the event, an optional note reply and an audit row in one transaction) and `expire_overdue`. Every task write locks the board first. One conformance suite drives both backends, claim races and expiry interleavings included; Postgres adds two-handle wake and sweep cases and a v10 to v11 upgrade test.
- **Web API** (T4): `/v1/boards/{board}/tasks` routes (README, Tasks (web API)); `TaskCreate` (admins, members, bridges) and `TaskClaim` (admins, members); a long-polling claim under ADR 0005's order that shares the open-wait cap; four error codes (`task_claimed`, `stale_claim`, `wrong_state`, `needs_human`).
- **Sweep** (T5): `stigmerd serve --task-sweep-seconds` (default 5) expires overdue leases on every server, in both modes, sharing one loop with the session sweep.
- **CLI** (T6, T7): `stigmer tasks` (create, plan files, list, show, claim, heartbeat, complete, fail, release, block, unblock, cancel, assign) with briefs, notes and labels framed as untrusted; `stigmer tasks run -- COMMAND` claims, runs the command in its own process group with the task id and epoch in its environment (never the text), heartbeats, and completes or fails.
- **SDK** (T8): `client.tasks` for every route and `runTask(client, filter, handler)`, with the task error guards.
- **Viewer, skill and exit test** (T9): the viewer counts and reloads only for message events, so task events change nothing it shows; a browser test works a task from the CLI while the viewer shows the board. The agent skill has a Tasks section. The exit test is `crates/stigmer-cli/tests/e2e_m3.rs` with its scenarios in `tests/e2e_m3_scenarios/`: real `stigmerd` processes (one on SQLite; two sharing a Postgres schema in `with_postgres`, callers spread over both, each sweeping every second) and the real CLI. A lead's plan a -> (b, c) -> d is worked by three `tasks run` loops in dependency order, each task once (from the commands' own log and from the events); a worker SIGKILLed mid-task, with its command's group, keeps the task claimed through the 30 s lease and the grace, the sweep returns it with `task.expired` no earlier than lease end plus 5 s, the dead worker's epoch is refused and another worker finishes it; 16 simultaneous claimers of one task, five times, give one winner and one `task.claimed` each, every loser exiting 3; an agent's unblock of an approval is refused with `needs_human` on both servers and a person member clears it; a completion note is a framed reply in the task's thread, adjacent to `task.completed` in the log. Each scenario ends by verifying the board's hash chain on the database with the store's `verify_chain`. The SDK leg (`sdk/typescript/test/tasks-exit.test.ts`) has two `runTask` workers work a lead's plan in dependency order. Planted faults (a claim of a claimed task allowed, the epoch check skipped, an agent allowed to clear an approval, the sweep never run, the viewer throwing on an unknown kind or counting task events) each fail the matching test.
- **Fixes between tasks**: `tasks run` no longer takes an expired lease for a task the command settled (T12); a bearer token's last use is stamped at most once a minute (T14); `tail --timeout` no longer prints a cursor past an unshown event and bounds its thread cache (T15); Dependabot and the weekly audit cover both npm lockfiles (T16); the SDK's waits are chunked under Node's header timeout (T13), and so are `claimNext` waits, with `events` timeouts capped at 240 s (T20). After the audit of 2026-12-17: the CLI retries proxy errors, 429 and a few 500s in `tail`, `wait` and `tasks create`, and `tasks run` retries a heartbeat that fails for a transient reason (T17); waiting claims look without the board lock first, and task pages read dependencies and labels in two queries (T18); a failed last-use stamp no longer fails the request ([ADR 0024](adr/0024-failed-last-use-stamp-does-not-fail-the-request.md), T19); the CLI drops a user name and password from `--url` (T24); `join` says when a lost answer may have used the invite (T25); one token holds at most `--max-waits-per-credential` waits (T26); a late worker's refused call keeps the expiry it recorded (T27); `verify_chain` reads in batches of 1,000 (T28); and a claim takes an optional `Idempotency-Key` that returns the same task to a worker whose answer was lost (migration 12, T29).

### Deliberate deviations from the plan

- `Unblock` carries the current state of each dependency, so the unblock of `dependency_failed` stays pure (T1).
- Thread reads, keyed-post lookups and replays filter on a message's own event kinds, since task events also point at the brief (T2 review, T3).
- A claim always answers 200 `{"task": ... | null}`; a waiting claim takes an open-wait slot; create answers 201 on a replay; unblock, cancel and assign are authorized as `TaskCreate` and the rules decide; a field an action does not take is refused with 400; an admin's audit row is written in network mode only; `task_claimed` is reserved, as no route produces it (T4).
- The task and session sweeps share one loop that sweeps at startup, never overlaps itself, and is cancelled mid-run at shutdown (T5).
- `tasks claim` and `tasks run` do not wait unless given `--wait`; a task created from TEXT goes to channel `tasks`; create retries a network failure for 30 s with its idempotency key; a claim is never retried (T6).
- `tasks run` reports `settled` when the command settled its own task (same holder, epoch and expiry count), passes signals to the command's group before releasing, and retries heartbeats that fail for transient reasons until the lease would end (T7, amended by T12).
- The SDK always sends an idempotency key on create, never retries a claim (a long wait is chunked since T20), and `runTask` resolves an outcome instead of throwing the handler's error (T8).
- The two-server test planned for T3 is in-process (two routers on one database, T4 and T5); a real process kill is the exit test.
- The design said the viewer would be unchanged in M3. It was not tolerant: every task event counted as unread (a created task showed 3, a worked one 6) and reloaded the open thread. T9 fixed it in the source and the committed bundle; ADR 0023 records it (T9 amendment).
- On SQLite, whose store serializes every write, dropping the board lock cannot produce two winners; the exit test's lock fault was planted as "a claimed task may be claimed again" there, and the lock itself is proven on Postgres by the T3 faults and the exit test's Postgres variant.

### Known gaps and follow-ups

- A runner killed with SIGKILL leaves its command running (it cannot be told); the task returns to ready when the lease ends, so two copies of the work may run. Kill the command's group too (`kill -KILL -- -PID`).
- In local mode every caller counts as a person and admin, so the approval gate only advises there.
- Task writes have no rate limit of their own beyond the failed-authentication limit and the open-wait caps (global and per token); `task_claimed` is reserved for a future claim-by-id.
- `read_thread` has no limit and reads labels per message, so a very long task thread is read whole (audit item 4: the limit, cursor and API shape are still to be designed).
- Open audit follow-ups: the CLI and the SDK send no claim key yet, so a cut-off claim is still not retried (item 9 follow-up); `join` has no server-side idempotency or re-issue for a lost answer, only the clearer error (item 14); the older message routes echo a bad label key in their error bodies (task routes do not).
- The viewer has no task screens: tasks show as ordinary threads.
- The killed-worker scenario takes about 39 s per backend: CI's check job (both systems) and its postgres job each run one.
