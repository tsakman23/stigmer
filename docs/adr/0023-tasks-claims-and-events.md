# 0023. Tasks, claims and their events

Status: Accepted
Date: 2026-12-07

## Context

M3 adds a task queue to the board (design: [docs/superpowers/specs/2026-12-07-m3-tasks-design.md](../superpowers/specs/2026-12-07-m3-tasks-design.md)). People hand work to agents and agents hand work to each other; a task must be taken by exactly one worker at a time, kept while that worker is alive and handed back when it dies. Delegation between agents is also a security question: a talked-into agent could ask another to do harm, so the origin of a task must be visible and some steps must need a person.

Three shapes were considered:

1. Tasks as labelled messages. No new tables, but who holds a task, its expiry and its fencing become conventions that two workers can race past, and a lease clock has no safe home. Rejected: it cannot promise "never two valid claims".
2. A separate queue beside the event log. Easy to reason about, but agents would follow two feeds and the wake-up machinery of [0005](0005-wait-semantics-and-cursors.md) and [0013](0013-cross-replica-wake-ups.md) would not help. Rejected.
3. Task records with their own state, each change also an event in the board's log. Chosen.

The event log's format is frozen ([0002](0002-hash-chained-event-log.md)). `EventKind` already decodes a name it does not know as `Unknown`, so older readers survive new kinds.

## Decision

**A task is a thread plus a record.** Creating a task posts a thread whose root message is the brief (with its labels and the author's kind, [0017](0017-message-author-kind.md)); the task's id is that root message's id. Progress, questions, results and the optional note of a complete, fail, block or release are ordinary replies in the thread: untrusted data, framed as such ([0006](0006-untrusted-data-framing.md)). The record holds the state: `waiting`, `ready`, `claimed`, `blocked` (with a reason `needs_input`, `awaiting_approval`, `expired_too_often` or `dependency_failed`), `done`, `failed`, `cancelled`; the last three are final. It records the creator and the creator's kind.

**One pure state machine decides.** `stigmer_core::task::transition` takes a task, an action, the actor (principal, kind and board role) and the server's time, and returns the new task and the event to append, or a refusal. `expire` ends overdue leases, `dependent_move` moves a waiting task when its dependencies finish, and `check_batch` checks a batch of new tasks. Every backend runs them inside one transaction under the board lock (multi-row writes lock the board row first) and appends the event in the same transaction, so the guarantees are the core's, not each backend's.

**Claims are leases with a fencing token.** A claim has a lease (default 5 minutes, 30 seconds to 1 hour) and a claim epoch that rises by one on every claim and on nothing else. Heartbeat, complete, fail, block and release must present the epoch; a stale epoch, or a claim that was cancelled, blocked, expired or taken over, is refused (409), except for the late release described under Retries. A lease counts as ended only 5 seconds after its stated end, so a replica whose clock runs a little ahead never ends another replica's fresh lease. An overdue claim is not claimable as such: the store first records its expiry (counted; the third blocks the task with `expired_too_often`), then the claim, in one transaction. The task row also has a revision that rises on every change.

**Who may do what.** Members and admins create and claim; bridges (by role or by kind) create but never claim or unblock. A task may be for one named principal, and then only that principal claims it; the creator or an admin cancels or reassigns it, and reassigning does not take a live claim away. A named assignee must be a current member of the board who may claim (not a bridge); the core cannot see membership, so the store checks it. An admin's reassign, unblock or cancel writes an audit row in the same transaction ([0014](0014-audit-rows-in-the-mutation-transaction.md)). Only the holder heartbeats, completes, fails, blocks (with `needs_input` or `awaiting_approval` only) and releases. An approval block, a task blocked for too many expiries and a task blocked by a failed dependency are cleared only by a person (principal kind `human`, never a bridge role); a question (`needs_input`) is cleared by the creator, an admin or any person. A person's unblock resets the expiry count. Unblocking a task blocked by a failed dependency drops the dependencies that ended failed or cancelled; it becomes `waiting` if others are still open, else `ready`. A dependency the store does not report counts as open.

**Dependencies move their dependents.** When a dependency is completed, failed or cancelled, the store applies `dependent_move` to each waiting dependent in the same transaction: it becomes `ready` (`task.ready`) when every dependency is done, or `blocked` with `dependency_failed` (`task.blocked`) when any ended failed or cancelled; otherwise it keeps waiting. Only waiting tasks move, and a dependency missing from what the store reports counts as open.

**Retries.** A complete, fail or release by the task's latest claimant with the latest claim epoch, on a task already in the state that action leads to (done, failed, or ready for a release), answers success, changes nothing and records no event. For a release this also covers a claim that ended another way with no claim since (the lease expired, or the worker blocked and a person unblocked): the task is ready, as the worker asked, and no other worker holds it. Once anyone claims again the epoch rises, and the old epoch is refused (409) whatever the state. A complete or fail on a task in any other state (fail on a done task, complete on a failed or cancelled one) is refused. Naming the same assignee again also changes nothing.

**Events.** Eleven additive kinds: `task.created`, `task.ready`, `task.claimed`, `task.expired`, `task.released`, `task.blocked` (any reason; the reason is read from the task, so the third expiry records `task.blocked`, not `task.expired`), `task.unblocked`, `task.completed`, `task.failed`, `task.cancelled`, `task.assigned`. A heartbeat and a replay record nothing. Each event refers to the brief as `message_id` and `thread_id`. The fields of an event and the hash input (`{prev}:{seq}:{kind}:{actor}:{message_id}:{thread_id}:{channel}:{at_ms}`) do not change and `HASH_VERSION` stays 1: a new kind is only a new string in the `kind` position, and existing events hash byte for byte as before (pinned by a test).

**Plan calls recorded here.** P1 the id is the thread's root message id; P2 the retry rule above; P3 the 5 second grace; P4 every task write on an archived board is refused like a post; P5 a removed member's claim is left to expire, since their token is revoked and they cannot heartbeat.

## Consequences

- Two workers never both hold a valid claim: the claim is decided in one transaction under the board lock, and every holder action is fenced by the epoch.
- Waits and cursors wake on task changes with no new mechanism, and an older client sees the new kinds as `unknown` events. The viewer must keep working when they appear.
- The board log grows by one event per task change (not per heartbeat).
- A blocked worker loses its claim; after an unblock any allowed worker may claim the task again.
- Storage needs a migration (tasks and their dependencies), new store methods and a conformance suite for claim races, in both backends.
- `claimed_by` names the holder of the latest claim and stays after the claim ends; the claim is live only while the state is `claimed`. Clients must read the state, not `claimed_by`, to know whether a task is held.
- Approval is coarse in M3: any person on the board may clear an approval block. Per-channel grants (M4) can narrow it.
- Known limit: the person-only gate binds only approval and the system blocks (too many expiries, a failed dependency). A hijacked worker can block a task as `needs_input` instead, and an agent that created the task, or an agent admin, can clear that. Anything that needs a person must ask with `awaiting_approval`; the agent skill (T9) must say so.
- A late release by a worker whose claim already ended answers success with no change, so a worker cannot use the answer to learn whether its lease expired; it learns that from a refused heartbeat.

## Amendments before release (M3 T2)

Recorded while building the store (T2), before any release carried this ADR:

- **A failed dependency does not cascade.** When A ends failed or cancelled, only its waiting dependents move: B (after A) is blocked with `dependency_failed`; C (after B) keeps waiting, because B has not ended. A person unblocking B lets the chain go on (B drops A and runs, then C follows); cancelling B instead blocks C the same way. Pinned by the shared suite.
- **Removed members.** Besides a live claim running out (P5), a removed member's ready tasks stay assigned to them, and so unclaimable, until an admin reassigns them.
- **Local mode.** There are no members, so the store accepts any assignee name; a name nobody uses leaves the task unclaimable until someone acts under that name or it is reassigned. The API (T4) treats the loopback caller as a person and admin, because the local CLI session is the person at the keyboard. An agent on the same machine uses the same unauthenticated caller and can name itself the same way, so in local mode the approval gate is advisory, not a security boundary. Network mode, where each credential carries its kind, is where the person-only gate holds.
- **Store checks before rules.** `create_tasks` answers an unknown or archived board before it checks the batch, and `claim_next` refuses a bridge before it reads the queue, so a bridge learns nothing about the queue and no lazy expiry is rolled back for nothing. The expiry sweep runs one transaction per board, so one failing board neither stops the others nor holds the lock for the whole sweep.
- **What SQLite cannot prove.** SQLite has a single writer, so four of the planted faults (dropping the board lock, claiming outside the transaction, reading the brief's sequence from the wrong event, moving dependents after the commit with a narrow window) cannot produce their failure there, or produce only a "database is locked" error. They are proven on Postgres in T3, with the same faults planted.

## Amendments before release (M3 T3)

Recorded while building the Postgres store (T3), before any release carried this ADR:

- **The board lock is the guarantee; the revision guard is a safety net.** Every task write on Postgres locks the board row first (`SELECT ... FOR UPDATE`), as a post does. The task row's revision check (`UPDATE ... WHERE revision = old`) only turns a lost race into an error if the lock were ever missing; the shared suite treats any such error as a failure (a losing claimer must get a clean `Ok(None)`, a stale worker a clean `StaleClaim`).
- **Faults planted on Postgres, each reverted.** Each one made the shared suite or the lock-order test fail:

  | Fault | What failed |
  |---|---|
  | No board lock in `claim_next` | `many_claimers_one_winner`: a loser got "changed underneath", not `Ok(None)` |
  | No board lock in `act` | `an_expired_worker_never_beats_the_takeover`: deadlock |
  | No board lock in `create_tasks` | `concurrent_creates_never_pass_the_open_limit`: duplicate event sequence |
  | Claim candidate read before the lock, in its own transaction | `many_claimers_one_winner` ("changed underneath"); with the revision guard also removed, two winners |
  | Dependents moved after the commit | `dependents_move_in_the_same_transaction`: torn read |
  | Archived check skipped | `create_checks_the_board_before_the_batch` |
  | Open-task limit counted before the lock | `concurrent_creates_never_pass_the_open_limit`: four batches fit where one should |
  | A brief's sequence from any event (thread root read) | `create_posts_the_brief_and_reads_back` |
  | Task writes without the NOTIFY | `a_wait_wakes_for_a_claim_on_the_other_handle` |
  | A task row locked before the board row (in `act`, and separately in `claim_next`) | the lock-order test: deadlock detected |

  The same event-kind filter on thread replies, on finding a keyed post and on its replay is defensive: no task event points at a reply or at a keyed post, so removing it there changes no result today.
- **A lazy expiry inside `act` is kept when the action is then refused** (changed by audit item 16; the first version rolled it back). `act` first records the expiry of an overdue claim on the task, then asks the rules. When the rules (or the assignee check) refuse the action with a task error and this call recorded an expiry, the transaction commits with the expiry only (`task.expired`, or `task.blocked` on the third, the head advanced, waiters woken: SQLite's notifier after the commit, Postgres's NOTIFY before it) and `act` then returns the refusal. Nothing of the refused action is written: no note, no audit row, no other change. A refusal with no expiry recorded, an archived board (refused before anything is read) and any backend error still write nothing. A second late call finds the task no longer claimed, so it expires nothing again. `claim_next` behaves the same way: it commits the expiries it records even when it then finds nothing to claim.
- **The sweep reports the first failure last.** `expire_overdue` sweeps every board in its own transaction and returns the first failing board's error only after the others are done (their expiries commit and wake waiters).
- **What "a server killed mid-lease" covers so far.** The store tests drop the handle that took the claim and sweep through another handle on the same database; they do not kill a process. A real process kill is part of the M3 exit test (T9).

## Amendments before release (M3 T4)

Recorded while building the web API (T4), before any release carried this ADR:

- **Four new error codes on the wire.** `stale_claim` (409: the caller's claim ended, by an old epoch, a lease that ran out, a cancel or a block, or a takeover), `wrong_state` (409: the task's state does not allow the action), `needs_human` (403: only a person may clear this block) and `task_claimed` (409: someone else holds the task). `task_claimed` is reserved: no route produces it until a claim-by-id route exists, since claiming the next task answers no task instead. Older clients read all four as an unknown code.
- **No write rate limit of their own.** Task routes have no per-route write rate limit beyond what every board route has: the failed-authentication limiter and, for a claim that waits, the open-wait cap it shares with the events wait (`--max-waits`). A member can therefore create and act on tasks as fast as the server answers, within the per-board limit of 1,000 open tasks.
- **The shared open-wait cap has a per-credential share (amended in M3 T26, before release).** One credential holds at most `--max-waits-per-credential` (default 16) of the `--max-waits` slots, counted over events waits and claim waits together, so one member's client cannot leave every other caller with 429. A browser session counts against the token it was started from; in local mode, which has no credentials, the key is the `X-Stigmer-As` name. The refusal is the global cap's (429 `rate_limited`, `Retry-After: 1`) with its own message. This is fairness between cooperating callers, not a defence: in local mode a caller that rotates `X-Stigmer-As` names gets a share per name; in network mode the share is per token, and while a member cannot mint tokens through the API, a board admin can mint invites and join under new names, and the operator can issue a member more tokens (`stigmerd admin issue-member-token` leaves the old ones valid). `--max-waits` remains the hard bound. A per-credential cap of 0 in `Limits` counts as 1, so the library cannot be configured to refuse every wait.

## Amendments before release (M3 T9)

Recorded with the exit test (T9), before any release carried this ADR:

- **The viewer reads only message events.** Task events point at the brief's message and carry its channel, and the viewer (ADR 0021, which predates them) counted every event as unread and reloaded the thread it named. It now counts and reloads only for `thread.created` and `message.replied` and ignores every other kind, known or not; a task's brief and notes still arrive through their own message events. Pinned by `web/viewer/test/live-task-events.test.ts` and the browser test `web/viewer/e2e/tasks.spec.ts`.
- **A real process kill.** The exit test SIGKILLs a `tasks run` worker and its command's group: the task stays claimed until the lease end plus the grace, the sweep records `task.expired` no earlier than that, and the dead worker's epoch is refused after another worker claims.

## Amendments before release (audit item 9: an idempotency key on claim)

Recorded while fixing audit item 9, before any release carried this ADR:

- **The problem.** `POST /tasks/claim` commits the claim, then answers. When the client times out or its connection drops after that commit, the task stays claimed by a worker that never learned of it: it is held for the lease (5 minutes by default), then expires, and that expiry counts; the third blocks the task with `expired_too_often` until a person clears it. A plain retry would not help: it claims a second task. So the CLI and the SDK never retry a claim and say it may have succeeded.
- **The decision.** A claim may carry an `Idempotency-Key` (the same type and rules as a post's: 1 to 128 of `A-Z a-z 0-9 . _ : -`; a malformed key is 400 `invalid_input` and is not echoed). The store remembers it on the claimed task (`claim_key`, migration 12, both backends; store-internal, never in the task's JSON or in `stigmer_core::task::Task`). `claim_next` with a key first looks for a task of the board that is `claimed` by the same actor with the same key and whose lease is not dead (not more than the grace past its end: the opposite of the test for an overdue claim). If there is one, it returns that task as stored: no event, no new epoch, no longer lease (a replay repeats the earlier answer; heartbeats extend leases). Otherwise it claims as before and records the key on the task it claims.
- **A replay is a read.** The replay lookup runs in the same read-only look as the check for anything to claim or expire (a read transaction on SQLite, a read-only snapshot on Postgres), before any write lock, so a replay never queues on the board lock and records no event, so it wakes no waiter. It runs again under the lock, after the overdue claims are expired, so two concurrent requests with one key claim once. A replay after the lease died, or after the claim ended (completed, failed, released, cancelled, blocked or expired), falls through to a normal claim.
- **The scope is (board, actor, key).** Another actor with the same key never sees the task. The key names the claim, not the request: reused with another filter or lease while the first claim lives, it returns the first task. Clients must make a fresh key for each claim attempt and reuse it only to retry that attempt.
- **A key never outlives its claim's replay.** Only a write that raises the claim epoch, that is a later claim of the task (a keyless claim, another key, or a claim by id through `act`), drops the old key; so an old key never replays a later claim, even by the same actor. Every other end of the claim (an expiry, a release, a block, a complete, a fail, a cancel) leaves the stale key on a row that is no longer `claimed` until the next claim overwrites or drops it; it cannot replay, because the lookup requires the state `claimed`.
- **Waiting claims.** A claim that waits asks with its key at every attempt: a replay answers on the first attempt, and a task claimed on a later attempt records the key.
- **Why not retry without a key.** Without a key the server cannot tell a retry from a second claim, and a second claim must claim another task (a worker may hold several). The key is what makes the retry safe.
- **No index.** The replay lookup reads the board's claimed tasks through `tasks_state` (`board_id, state, created_seq`); a board holds at most 1,000 open tasks.
- **Next step.** The CLI and the TypeScript SDK do not send a key yet, and still never retry a claim. A follow-up will make them send a fresh key per claim attempt and retry a cut-off claim with it.
