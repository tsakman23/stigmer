import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

import { runTask, Stigmer, StigmerError, type RunContext, type Task } from "../src/index.js";
import { errorBody, json, scriptedFetch, task, type Seen } from "./fakes.js";

const ID = "msg_0123456789abcdef01234567";
const LEASE_S = 30;
const BEAT_MS = (LEASE_S * 1000) / 5;

type Route = (seen: Seen) => Response | Error | Promise<Response>;

/** A fetch that answers by action (the last path segment); every request is recorded in `seen`. */
function router(routes: Record<string, Route>) {
  return scriptedFetch(async (seen) => {
    const action = seen.url.pathname.split("/").pop() ?? "";
    const route = routes[action] ?? (seen.method === "GET" ? routes["get"] : undefined);
    if (!route) throw new Error(`no route for ${seen.method} ${seen.url.pathname}`);
    const reply = await route(seen);
    if (reply instanceof Error) throw reply;
    return reply;
  });
}

const claimed = () => json({ task: task() });
const answer = (over: Partial<Task> = {}) => () => json(task(over));
const actions = (seen: Seen[]) => seen.map((s) => s.url.pathname.split("/").pop());
const body = (s: Seen | undefined) => JSON.parse(s?.body ?? "null") as unknown;

/** Lets every pending promise chain (fetch, text, JSON) run; real setImmediate is not mocked. */
async function flush(): Promise<void> {
  for (let i = 0; i < 20; i++) await new Promise((resolve) => setImmediate(resolve));
}

/** A handler the test ends by hand, recording the context it got. */
function held() {
  let finish!: (value?: unknown) => void;
  let throwIt!: (error: unknown) => void;
  const ended = new Promise((resolve, reject) => ((finish = resolve), (throwIt = reject)));
  const box: { ctx?: RunContext; calls: number } = { calls: 0 };
  const handler = async (_task: Task, ctx: RunContext) => {
    box.calls += 1;
    box.ctx = ctx;
    return ended;
  };
  return { handler, finish, throwIt, box };
}

const untilAborted = (_t: Task, ctx: RunContext) => new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => resolve()));

const client = (fetch: ReturnType<typeof scriptedFetch>["fetch"]) => new Stigmer({ url: "http://127.0.0.1:7878", as: "bot", fetch });

const unhandled: unknown[] = [];
const onUnhandled = (reason: unknown) => unhandled.push(reason);
beforeEach(() => {
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 });
  // runTask's lease deadline reads the monotonic clock; drive it from the mocked one.
  mock.method(performance, "now", () => Date.now());
  unhandled.length = 0;
  process.on("unhandledRejection", onUnhandled);
});
afterEach(() => {
  mock.timers.reset();
  mock.restoreAll();
  process.off("unhandledRejection", onUnhandled);
  assert.deepEqual(unhandled, [], "no unhandled rejection");
});

test("no_task_within_the_wait_runs_nothing", async () => {
  const { fetch, seen } = router({ claim: () => json({ task: null }) });
  const { handler, box } = held();
  assert.deepEqual(await runTask(client(fetch), { channel: "eng" }, handler, { waitSeconds: 5 }), { outcome: "none" });
  assert.equal(box.calls, 0);
  assert.deepEqual(body(seen[0]), { filter: { channel: "eng" }, lease_seconds: 300, wait_seconds: 5 });
});

test("heartbeats_every_fifth_of_the_lease_until_the_handler_returns_then_completes", async () => {
  const { fetch, seen } = router({ claim: claimed, heartbeat: answer(), complete: answer({ state: "done" }) });
  const { handler, finish, box } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  assert.equal(box.ctx?.epoch, 3);
  assert.equal(box.ctx?.task.id, ID);
  mock.timers.tick(BEAT_MS - 1);
  await flush();
  assert.deepEqual(actions(seen), ["claim"]);
  mock.timers.tick(1);
  await flush();
  assert.deepEqual(actions(seen), ["claim", "heartbeat"]);
  assert.deepEqual(body(seen[1]), { epoch: 3, lease_seconds: LEASE_S });
  mock.timers.tick(BEAT_MS);
  await flush();
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "heartbeat"]);
  finish();
  const result = await done;
  assert.equal(result.outcome, "completed");
  assert.equal(result.outcome === "completed" && result.task.state, "done");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "heartbeat", "complete"]);
  assert.deepEqual(body(seen[3]), { epoch: 3 });
  assert.equal(box.ctx?.signal.aborted, false);
  mock.timers.tick(BEAT_MS * 20);
  await flush();
  assert.equal(seen.length, 4, "no heartbeat after the run");
});

test("one_heartbeat_in_flight_at_a_time", async () => {
  let release!: () => void;
  const slow = new Promise<void>((resolve) => (release = resolve));
  const { fetch, seen } = router({ claim: claimed, heartbeat: async () => (await slow, json(task())), complete: answer({ state: "done" }) });
  const { handler, finish } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS * 4);
  await flush();
  assert.deepEqual(actions(seen), ["claim", "heartbeat"]);
  release();
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "heartbeat"]);
  finish();
  assert.equal((await done).outcome, "completed");
});

test("a_throwing_handler_fails_the_task_with_only_the_error_type_and_returns_the_error", async () => {
  const { fetch, seen } = router({ claim: claimed, fail: answer({ state: "failed" }) });
  const { handler, throwIt } = held();
  const done = runTask(client(fetch), {}, handler);
  await flush();
  const thrown = new TypeError("token stg_secret and the brief's text");
  throwIt(thrown);
  const result = await done;
  assert.equal(result.outcome, "failed");
  assert.equal(result.outcome === "failed" && result.error, thrown);
  assert.deepEqual(actions(seen), ["claim", "fail"]);
  assert.deepEqual(body(seen[1]), { epoch: 3, note: "the handler threw TypeError" });
});

test("a_stale_heartbeat_aborts_the_handler_and_records_nothing", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => errorBody("stale_claim", "your claim on this task has ended", { status: 409 }),
    get: answer({ claimed_by: "other", claim_epoch: 4 }),
  });
  let reason: unknown;
  const handler = (_t: Task, ctx: RunContext) =>
    new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => ((reason = ctx.signal.reason), resolve())));
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  const result = await done;
  assert.equal(result.outcome, "lost");
  assert.ok(result.outcome === "lost" && result.error.code === "stale_claim");
  assert.ok(reason instanceof StigmerError && reason.code === "stale_claim");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID]);
  mock.timers.tick(BEAT_MS * 20);
  await flush();
  assert.equal(seen.length, 3, "nothing more is sent");
});

test("a_cancelled_task_is_lost_even_when_the_holder_and_epoch_match", async () => {
  const { fetch } = router({
    claim: claimed,
    heartbeat: () => errorBody("stale_claim", "ended", { status: 409 }),
    get: answer({ state: "cancelled" }),
  });
  const handler = (_t: Task, ctx: RunContext) => new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => resolve()));
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  assert.equal((await done).outcome, "lost");
});

test("a_handler_that_blocks_its_task_is_settled_and_not_completed", async () => {
  const { fetch, seen } = router({ claim: claimed, block: answer({ state: "blocked", block_reason: "needs_input" }) });
  const result = await runTask(client(fetch), {}, async (_t, ctx) => {
    const blocked = await ctx.block("needs_input", "which region?");
    assert.equal(blocked.state, "blocked");
  });
  assert.equal(result.outcome, "settled");
  assert.deepEqual(actions(seen), ["claim", "block"]);
  assert.deepEqual(body(seen[1]), { epoch: 3, note: "which region?", reason: "needs_input" });
  mock.timers.tick(BEAT_MS * 20);
  await flush();
  assert.equal(seen.length, 2, "no heartbeat after the handler settled");
});

test("a_handler_that_releases_its_task_is_settled", async () => {
  const { fetch, seen } = router({ claim: claimed, release: answer({ state: "ready" }) });
  const result = await runTask(client(fetch), {}, (_t, ctx) => ctx.release());
  assert.equal(result.outcome, "settled");
  assert.deepEqual(body(seen[1]), { epoch: 3 });
});

test("a_task_the_handler_completed_itself_is_settled_when_a_heartbeat_finds_it_done", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => errorBody("wrong_state", "the task is done", { status: 409 }),
    get: answer({ state: "done" }),
  });
  const { handler, finish, box } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  assert.equal(box.ctx?.signal.aborted, false, "a settled task does not stop the handler");
  mock.timers.tick(BEAT_MS * 5);
  await flush();
  finish();
  assert.equal((await done).outcome, "settled");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID]);
});

test("a_final_complete_answered_stale_is_lost_and_not_retried", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    complete: () => errorBody("stale_claim", "ended", { status: 409 }),
    get: answer({ claimed_by: "other", claim_epoch: 4 }),
  });
  const result = await runTask(client(fetch), {}, async () => {});
  assert.equal(result.outcome, "lost");
  assert.deepEqual(actions(seen), ["claim", "complete", ID]);
});

test("heartbeats_that_cannot_reach_the_server_are_retried_until_the_lease_would_end", async () => {
  const { fetch, seen } = router({ claim: claimed, heartbeat: () => new TypeError("connection refused") });
  let abortedAt: number | undefined;
  const handler = (_t: Task, ctx: RunContext) =>
    new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => ((abortedAt = Date.now()), resolve())));
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  for (let i = 0; i < 4; i++) {
    mock.timers.tick(BEAT_MS);
    await flush();
  }
  assert.equal(abortedAt, undefined, "still within the lease after 4 failed beats");
  mock.timers.tick(BEAT_MS - 1);
  await flush();
  assert.equal(abortedAt, undefined);
  mock.timers.tick(1);
  const result = await done;
  assert.equal(result.outcome, "lost");
  assert.ok(result.outcome === "lost" && result.error.code === "network");
  assert.equal(abortedAt, LEASE_S * 1000, "lost exactly when the lease from the claim ends");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "heartbeat", "heartbeat", "heartbeat"]);
});

test("the_callers_signal_aborts_the_handler_and_releases_the_task", async () => {
  const { fetch, seen } = router({ claim: claimed, release: answer({ state: "ready" }) });
  const controller = new AbortController();
  const handler = (_t: Task, ctx: RunContext) => new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => resolve()));
  const done = runTask(client(fetch), {}, handler, { signal: controller.signal });
  await flush();
  controller.abort();
  const result = await done;
  assert.equal(result.outcome, "released");
  assert.deepEqual(actions(seen), ["claim", "release"]);
  assert.deepEqual(body(seen[1]), { epoch: 3, note: "the runner was stopped" });
});

test("a_signal_that_fires_while_the_claim_answers_releases_without_running_the_handler", async () => {
  const controller = new AbortController();
  const { fetch, seen } = router({ claim: () => (controller.abort(), json({ task: task() })), release: answer({ state: "ready" }) });
  const { handler, box } = held();
  const result = await runTask(client(fetch), {}, handler, { signal: controller.signal });
  assert.equal(result.outcome, "released");
  assert.equal(box.calls, 0);
  assert.deepEqual(actions(seen), ["claim", "release"]);
});

test("a_final_call_that_fails_for_another_reason_rejects", async () => {
  const { fetch } = router({ claim: claimed, complete: () => new TypeError("connection reset") });
  await assert.rejects(runTask(client(fetch), {}, async () => {}), (e: unknown) => e instanceof StigmerError && e.code === "network");
});

test("run_options_are_checked_before_any_request", async () => {
  const { fetch, seen } = router({ claim: claimed });
  await assert.rejects(runTask(client(fetch), {}, async () => {}, { leaseSeconds: 10 }), (e: unknown) => e instanceof StigmerError && e.code === "invalid_options");
  assert.equal(seen.length, 0);
});

test("a_lease_that_expired_while_the_worker_was_suspended_is_lost_not_settled", async () => {
  // On expiry the server keeps claimed_by and claim_epoch but counts one more expiry.
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => errorBody("stale_claim", "ended", { status: 409 }),
    get: answer({ state: "ready", lease_expires_at_ms: null, expiries: 1 }),
  });
  const done = runTask(client(fetch), {}, untilAborted, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  const result = await done;
  assert.equal(result.outcome, "lost");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID], "no complete or fail");
});

test("a_third_expiry_that_blocked_the_task_is_lost", async () => {
  const { fetch, seen } = router({
    claim: () => json({ task: task({ expiries: 2 }) }),
    heartbeat: () => errorBody("wrong_state", "the task is blocked", { status: 409 }),
    get: answer({ state: "blocked", block_reason: "expired_too_often", lease_expires_at_ms: null, expiries: 3 }),
  });
  const done = runTask(client(fetch), {}, untilAborted, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  assert.equal((await done).outcome, "lost");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID]);
});

test("a_block_the_worker_did_not_ask_for_is_lost", async () => {
  const { fetch } = router({
    claim: claimed,
    heartbeat: () => errorBody("wrong_state", "the task is blocked", { status: 409 }),
    get: answer({ state: "blocked", block_reason: "dependency_failed", lease_expires_at_ms: null }),
  });
  const done = runTask(client(fetch), {}, untilAborted, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  assert.equal((await done).outcome, "lost");
});

test("a_task_the_handler_released_itself_is_settled_when_a_heartbeat_finds_it_ready", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => errorBody("wrong_state", "the task is ready", { status: 409 }),
    get: answer({ state: "ready", lease_expires_at_ms: null }),
  });
  const { handler, finish, box } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  assert.equal(box.ctx?.signal.aborted, false);
  finish();
  assert.equal((await done).outcome, "settled");
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID]);
});

test("a_5xx_heartbeat_is_retried_and_the_claim_kept", async () => {
  let beats = 0;
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => (++beats === 1 ? errorBody("internal", "try later", { status: 503 }) : json(task())),
    complete: answer({ state: "done" }),
  });
  const { handler, finish, box } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  for (let i = 0; i < 7; i++) {
    mock.timers.tick(BEAT_MS);
    await flush();
  }
  assert.equal(box.ctx?.signal.aborted, false, "past one lease, but the beats after the 503 got through");
  finish();
  assert.equal((await done).outcome, "completed");
  assert.equal(actions(seen).filter((a) => a === "heartbeat").length, 7);
});

test("a_rate_limited_heartbeat_waits_for_retry_after", async () => {
  let beats = 0;
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => (++beats === 1 ? errorBody("rate_limited", "slow down", { status: 429, headers: { "retry-after": "20" } }) : json(task())),
    complete: answer({ state: "done" }),
  });
  const { handler, finish } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  const count = () => actions(seen).filter((a) => a === "heartbeat").length;
  assert.equal(count(), 1);
  mock.timers.tick(20_000 - 1);
  await flush();
  assert.equal(count(), 1, "not before Retry-After");
  mock.timers.tick(1);
  await flush();
  assert.equal(count(), 2);
  finish();
  assert.equal((await done).outcome, "completed");
});

test("a_hung_heartbeat_past_the_lease_loses_the_claim", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: (s) => new Promise<Response>((_, reject) => s.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")))),
  });
  let abortedAt: number | undefined;
  const handler = (_t: Task, ctx: RunContext) =>
    new Promise<void>((resolve) => ctx.signal.addEventListener("abort", () => ((abortedAt = Date.now()), resolve())));
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(LEASE_S * 1000 - 1);
  await flush();
  assert.equal(abortedAt, undefined);
  mock.timers.tick(1);
  const result = await done;
  assert.equal(result.outcome, "lost");
  assert.equal(abortedAt, LEASE_S * 1000);
  assert.deepEqual(actions(seen), ["claim", "heartbeat"]);
});

test("a_forbidden_heartbeat_is_lost_at_once", async () => {
  const { fetch, seen } = router({ claim: claimed, heartbeat: () => errorBody("forbidden", "forbidden", { status: 403 }) });
  const done = runTask(client(fetch), {}, untilAborted, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  const result = await done;
  assert.ok(result.outcome === "lost" && result.error.code === "forbidden");
  assert.deepEqual(actions(seen), ["claim", "heartbeat"], "no read, no retry");
});

test("a_stop_after_the_handler_returned_records_its_result", async () => {
  const controller = new AbortController();
  let answerBeat!: () => void;
  const { fetch, seen } = router({
    claim: claimed,
    // Ignores the abort, so the run waits for it after the handler returns.
    heartbeat: () => new Promise<Response>((resolve) => (answerBeat = () => resolve(json(task())))),
    complete: answer({ state: "done" }),
    fail: answer({ state: "failed" }),
  });
  const { handler, finish, box } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S, signal: controller.signal });
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  finish();
  await flush();
  controller.abort();
  answerBeat();
  assert.equal((await done).outcome, "completed");
  assert.equal(box.ctx?.signal.aborted, false);
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "complete"]);
});

test("a_handler_that_throws_after_settling_keeps_its_error", async () => {
  const { fetch, seen } = router({ claim: claimed, block: answer({ state: "blocked", block_reason: "needs_input" }) });
  const thrown = new RangeError("after the block");
  const result = await runTask(client(fetch), {}, async (_t, ctx) => {
    await ctx.block("needs_input");
    throw thrown;
  });
  assert.equal(result.outcome, "settled");
  assert.equal(result.outcome === "settled" && result.error, thrown);
  assert.deepEqual(actions(seen), ["claim", "block"]);
});

test("a_thrown_value_with_a_throwing_constructor_getter_is_named_by_its_type", async () => {
  const { fetch, seen } = router({ claim: claimed, fail: answer({ state: "failed" }) });
  const hostile = Object.defineProperty({}, "constructor", { get: () => { throw new Error("boom"); } });
  const result = await runTask(client(fetch), {}, async () => { throw hostile; });
  assert.equal(result.outcome, "failed");
  assert.deepEqual(body(seen[1]), { epoch: 3, note: "the handler threw object" });
});

test("a_settle_check_in_flight_does_not_hold_up_the_end_of_the_run", async () => {
  const { fetch, seen } = router({
    claim: claimed,
    heartbeat: () => errorBody("stale_claim", "ended", { status: 409 }),
    // The read hangs until its signal aborts.
    get: (s) => new Promise<Response>((_, reject) => s.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")))),
    complete: answer({ state: "done" }),
  });
  const { handler, finish } = held();
  const done = runTask(client(fetch), {}, handler, { leaseSeconds: LEASE_S });
  await flush();
  mock.timers.tick(BEAT_MS);
  await flush();
  assert.deepEqual(actions(seen), ["claim", "heartbeat", ID]);
  finish();
  assert.equal((await done).outcome, "completed", "the final call decides");
});

test("no_timer_is_left_once_a_run_ends", async () => {
  // Real timers here: count the process's pending timeouts before and after.
  mock.timers.reset();
  const timeouts = () => process.getActiveResourcesInfo().filter((r) => r === "Timeout").length;
  const before = timeouts();
  for (const outcome of ["complete", "fail", "block"] as const) {
    const { fetch } = router({ claim: claimed, complete: answer(), fail: answer(), block: answer() });
    await runTask(client(fetch), {}, async (_t, ctx) => {
      assert.equal(timeouts(), before + 1, "a heartbeat timer while the handler runs");
      if (outcome === "fail") throw new Error("x");
      if (outcome === "block") await ctx.block("needs_input");
    });
    assert.equal(timeouts(), before, `no timer left after ${outcome}`);
  }
});
