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

const client = (fetch: ReturnType<typeof scriptedFetch>["fetch"]) => new Stigmer({ url: "http://127.0.0.1:7878", as: "bot", fetch });

const unhandled: unknown[] = [];
const onUnhandled = (reason: unknown) => unhandled.push(reason);
beforeEach(() => {
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 });
  unhandled.length = 0;
  process.on("unhandledRejection", onUnhandled);
});
afterEach(() => {
  mock.timers.reset();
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
  mock.timers.tick(BEAT_MS);
  const result = await done;
  assert.equal(result.outcome, "lost");
  assert.ok(result.outcome === "lost" && result.error.code === "network");
  assert.equal(abortedAt, LEASE_S * 1000);
  assert.deepEqual(actions(seen), ["claim", "heartbeat", "heartbeat", "heartbeat", "heartbeat", "heartbeat"]);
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
