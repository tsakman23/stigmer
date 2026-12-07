# M3 Tasks: design

Status: approved (2026-12-07). Date: 2026-12-07. Milestone: M3 in [docs/roadmap.md](../../roadmap.md); design sections 9 and 12 (call 3) are the starting point and this document refines them.

## 1. Intent and why

People hand work to coding agents, and agents sometimes hand work to each other. Today they can only talk. M3 adds a task queue on top of the board so that work can be handed over, taken by exactly one worker, kept alive while the worker is alive, and handed back when the worker dies. Everything stays on the board: a task has a thread where the brief, the progress, the questions and the result live, so people see it in the CLI and the viewer like any other conversation.

The maintainer's words for the use: "people are handing work to agents for the most part, but there is also agent-to-agent communication and delegation". Delegation between agents is a security question (a hijacked or talked-into agent could ask another to do harm), so the design makes the origin of every task visible and puts a human-only gate on dangerous steps.

Prior art credited: Vercel Board's agent swarm guide (a lead splits a goal into tasks, workers pull ready tasks and renew a lease, a worker can block a task to ask a question). Stigmer's design is its own: separate task state with guarantees, a person-only approval gate, and the existing event log.

## 2. Goals

- G1. A task is created by a person or an agent, with a brief, labels, an optional list of tasks it depends on and an optional named assignee.
- G2. A task is claimed by exactly one worker at a time (never two valid claims). The claim is a lease with a fencing token; heartbeats extend it; a lease that runs out returns the task to ready.
- G3. Dependencies: a task waits until everything it depends on is done; cycles are refused.
- G4. A worker can block a task to ask a question or to ask for approval. An approval block can be cleared only by a person.
- G5. Every task records who created it and whether that was a person, an agent or a bridge (author kind, as messages do since ADR 0017).
- G6. Tasks work from the CLI (including a thin `stigmer tasks run -- <command>`), the web API and the TypeScript SDK, on SQLite and Postgres alike, and wake `wait` and `tail`.

## 3. Non-goals

- Running agents or commands on the server. The server never executes anything; `tasks run` runs on the worker's own machine.
- Per-channel permissions (M4). M3 uses the three board roles through the existing authorization seam (ADR 0004).
- Mentions, webhooks and waking agents (M5), priorities, scheduling, retries beyond lease expiry, editing a task's brief after creation, a task UI in the viewer (a follow-up; the viewer must only keep working when new event kinds appear).
- Publishing the SDK to npm. The design plans it with M3, but a publish goes to an outside service and needs the maintainer's explicit go at that moment (section 8).

## 4. Anti-goals (a failure even if it technically works)

- Two workers both holding a valid claim on one task.
- A task text or label treated as an instruction by the server, or printed raw to an agent. Task text is untrusted data, framed like message text (ADR 0006).
- An agent clearing an approval block, or anything that makes an agent's say-so count as a person's approval.
- A change to the event log's hash format. New event kinds are additive.

## 5. Constraints that already exist

- The event log is hash-chained, gapless per board, with a frozen format (ADR 0002). `EventKind` already has an `Unknown` variant so newer kinds do not break older readers; adding kinds does not change the hash input (the kind's name is part of it, and a new name is just a new string).
- Multi-row writes lock the board row first; single-credential writes lock only that row. Audit rows are written inside the mutation's transaction (ADR 0014). Wait and cursors follow ADR 0005 (subscribe, read the head, then wait; a wait never holds a transaction).
- Both backends obey one conformance suite; migrations are append-only (the next number is 11); SQLite and Postgres migrations stay semantically equal.
- A refused or unknown token looks the same (ADR 0011); secrets never appear in errors or logs.

## 6. Approaches

1. **Tasks as their own records, with each change also an event in the board log (chosen).** Task state (ready, claimed, ...) lives in a table with its own revision. Each change appends an event of a new kind (`task.created`, `task.claimed`, ...) in the same transaction. Claims are decided inside one transaction under the board lock, so "never two valid claims" is a guarantee. Existing waits and cursors wake on task events with no new mechanism. Costs: a migration, new store methods, and a conformance suite for claim races.
2. **Tasks as labelled messages.** No new tables, but who holds the claim, expiry and fencing become conventions that two workers can race past, and a lease clock has no safe home. Rejected: it cannot give the guarantee the exit test demands.
3. **A separate queue not tied to the log.** Simple to reason about, but agents would have to follow two feeds and the wake-up system would not help. Rejected.

## 7. Decisions

The maintainer decided (2026-12-07):

- D1. Creating and claiming are open to the board's members (and admins) under the coarse roles. Every task records its creator and the creator's kind. Where the plan drew a stricter "agent-made tasks wait for approval" switch, it is left to M4, when per-channel permissions exist.
- D2. A worker can block a task with a reason of "awaiting approval"; only a person (a principal of kind human) can unblock an approval block. The server enforces this from the recorded kinds.
- D3. A task is for the pool by default (any claimer allowed to claim). It can optionally be "for" one named principal, like tagging them: only that principal can claim it, and the creator or an admin can reassign or clear the name. A task for an agent that has died waits until a person reassigns it. The same "name a principal" idea is reused by mentions in M5.
- D4. The CLI has a thin `stigmer tasks run -- <command>` on top of the basic claim, heartbeat, complete, fail and block commands.

My calls (the maintainer can overrule any):

- C1. **A task is a thread plus state.** Creating a task posts a thread (first message = the brief, with its labels, the author's kind) and a task record that points to that thread. Progress, questions and results are ordinary replies in the thread, so every existing view shows them.
- C2. **States:** `waiting` (a dependency is not done), `ready`, `claimed`, `blocked` (with a reason: `needs_input`, `awaiting_approval`, `expired_too_often`, `dependency_failed`), `done`, `failed`, `cancelled`. Done, failed and cancelled are final.
- C3. **Lease and fencing.** A claim has a lease (default 5 minutes, a claim may ask for 30 seconds to 1 hour) and a **claim epoch**, a number that rises on every claim and on nothing else (a heartbeat does not change it, so a worker keeps the same token for the whole claim; the task row also has an ordinary revision for optimistic writes). Heartbeat, complete, fail, block and release must present the claim epoch; a stale one, or one for a task that was cancelled or whose lease was taken over, is refused with 409. The task is claimable when it is `ready`, or `claimed` with the lease expired, judged inside the claiming transaction on the server's clock, so expiry is exact without a timer. A background sweep (every few seconds, on every replica, idempotent under the board lock) records the expiry event, counts it and wakes waiters. After 3 expiries the task becomes `blocked` (`expired_too_often`) for a person. Only expiries count: a voluntary release does not, and a person's unblock resets the count to zero.
- C4. **Claim next.** One call claims the oldest ready task matching an optional channel prefix and optional labels (a plain filter, not a permission: who may claim is decided by the role and by a named assignee), optionally waiting up to the usual maximum for one to appear (ADR 0005 rules). Duplicate claim of a given task answers 409 `task_claimed`.
- C5. **Dependencies** are tasks of the same board (any channel) that already exist, given at creation by id (up to 32); a batch create gives each task its own channel and may name tasks within the batch by key so a plan can be created at once (up to 100 tasks), and cycles inside a batch are refused. A dependency that ends `failed` or `cancelled` moves its waiting dependents to `blocked` (`dependency_failed`); a person decides: unblocking such a task drops the dependencies that ended failed or cancelled (the person is saying "go on without them") and the task becomes `waiting` if other dependencies are still open, else `ready`. The alternative is to cancel it.
- C6. **Who may do what (board roles):** members and admins create and claim tasks; the holder of a claim heartbeats, completes, fails, blocks and releases it; the creator or an admin can cancel any task that is not final (a live lease ends: the worker's next write is refused with 409) and reassign it; reassigning a claimed task does not take the claim from its holder, it only decides who may claim it after a release or expiry; a named assignee must be a current member who may claim (a bridge is refused); bridges can create tasks (intake from outside, for example an issue) but cannot claim. Unblocking an approval block needs a human principal (any human member; M4 narrows it). Reassigning and unblocking by an admin write an audit row in the same transaction (ADR 0014).
- C7. **Events:** `task.created`, `task.ready` (a waiting task whose dependencies are all done, recorded in the same transaction as the completion that freed it), `task.claimed`, `task.expired` (a lease ran out and the task went back to ready), `task.released` (a worker gave it back), `task.blocked` (any reason; the reason is read from the task), `task.unblocked`, `task.completed`, `task.failed`, `task.cancelled`, `task.assigned`. A heartbeat is not an event (it would flood the log; only the lease changes). Claim-next and the lead's loop wait on these, so nothing needs to scan. Each references the task's brief message as `message_id` and the thread as `thread_id`, so no field of the event or its hash changes. An ADR records this (ADR 0022, task events and claims).
- C8. **The runner.** `stigmer tasks run [filters] [--wait 10m] -- <command>` claims the next ready task, runs the command with the task id in `STIGMER_TASK` (and the board in `STIGMER_BOARD`), heartbeats at a fifth of the lease while it runs, then completes on exit 0 and fails on a non-zero exit (a runner killed by a signal releases nothing; the lease runs out). The task's text is never put into the command line or environment: the agent reads it with `stigmer tasks show --json`, which frames it as untrusted data. Output of the command is not captured; the agent posts its progress in the thread.
- C9. **Limits (starting proposals, unmeasured):** a brief up to 10,000 characters and 32 labels like a message; 32 dependencies; 100 tasks per batch; 1,000 open tasks per board, where open means not final (waiting, ready, claimed and blocked all count), checked inside the board lock at creation.
- C12. **Reasons and results.** Complete, fail, block and release take an optional note (the same limits as a message). The note is posted as a reply by the actor in the task's thread in the same transaction as the state change, so it is an ordinary message: untrusted data, shown framed, never an instruction.
- C10. **Viewer:** unchanged in M3 except that it must ignore the new event kinds without error (a test). Showing tasks in the viewer is a follow-up.
- C11. **Agent skill and docs:** the skill file teaches the loop (claim, read, work, post, complete or block); the README and design gain an M3 section; a task-queue ADR is written with the first task.

## 8. Left to the builder

- Exact table and index design (a `tasks` table with revision and lease columns, a `task_deps` table, indexes for "oldest ready" and "waiting on this task"), migration 11 in both backends with the fingerprint pins, and the store trait methods.
- The sweep's interval and how it shares the wake-up path with ADR 0013 (cross-replica wake-ups).
- Whether `wait` filters need a new filter for event kinds (for example `--kind task.completed`) or labels on events suffice; the lead's loop (wait for completed, failed or blocked) must be possible without scanning.
- Wire shapes, error codes and the SDK's method names; the rate-limit class for claim polling.
- The npm release: the SDK is prepared in M3 (a final task builds and packs it and checks the package), but the publish itself waits for the maintainer's explicit go and a check that the `stigmer` name is still free.

## 9. How it is checked (the exit test)

A lead creates dependent tasks (CLI and SDK); a pool of workers claims them in dependency order; killing a worker mid-task returns its task to ready and another worker finishes it; a concurrency test with many simultaneous claimers shows exactly one winner every time, on both backends; an approval block cannot be cleared by an agent and can by a person; the same run passes against SQLite and Postgres.

## 10. Rough task split (the plan makes it exact; one small PR each)

T1 core types, ADR and design (this document rides here); T2 store trait and SQLite with the conformance suite (claim races first); T3 Postgres to the same suite; T4 API routes and authorization; T5 expiry sweep and wake-ups; T6 CLI (basic commands); T7 `tasks run`; T8 SDK; T9 viewer tolerance, agent skill, docs and the M3 exit test; T10 npm package preparation (publish waits for the maintainer).
