import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";

import { isNeedsHuman, isStaleClaim, isTaskClaimed, isWrongState, Stigmer, StigmerError } from "../src/index.js";
import { errorBody, json, scriptedFetch, task, type Seen } from "./fakes.js";

const SECRET = "stg_secretvalue1234567890";
const ID = "msg_0123456789abcdef01234567";


function client(fetchFn: ReturnType<typeof scriptedFetch>["fetch"], extra: Record<string, unknown> = {}) {
  return new Stigmer({ url: "http://127.0.0.1:7878", fetch: fetchFn, token: SECRET, board: "lab", ...extra });
}

const body = (s: Seen) => JSON.parse(s.body ?? "null") as unknown;

test("create_sends_the_batch_with_a_generated_idempotency_key_per_call", async () => {
  const { fetch, seen } = scriptedFetch(json({ tasks: [task()] }, { status: 201 }));
  const c = client(fetch);
  const created = await c.tasks.create([
    { key: "schema", channel: "eng", text: "Draft the schema", labels: { area: "db" } },
    { channel: "eng/api", text: "Build the API", needs: ["schema"], for: "bot" },
  ]);
  await c.tasks.create([{ channel: "eng", text: "again" }]);
  assert.equal(created[0]!.id, ID);
  const [first, second] = seen;
  assert.equal(first!.method, "POST");
  assert.equal(first!.url.href, "http://127.0.0.1:7878/v1/boards/lab/tasks");
  assert.equal(first!.headers.get("authorization"), `Bearer ${SECRET}`);
  assert.equal(first!.headers.get("content-type"), "application/json");
  assert.deepEqual(body(first!), {
    tasks: [
      { channel: "eng", text: "Draft the schema", key: "schema", labels: [{ key: "area", value: "db" }] },
      { channel: "eng/api", text: "Build the API", needs: ["schema"], for: "bot" },
    ],
  });
  const keys = seen.map((s) => s.headers.get("idempotency-key"));
  for (const key of keys) assert.match(key ?? "", /^sdk-[0-9a-f-]{36}$/);
  assert.notEqual(keys[0], keys[1], "each call gets its own key");
  assert.deepEqual(body(second!), { tasks: [{ channel: "eng", text: "again" }] });
});

test("create_sends_the_callers_key_so_a_retry_cannot_create_twice", async () => {
  const { fetch, seen } = scriptedFetch(json({ tasks: [] }, { status: 201 }));
  const c = client(fetch);
  await c.tasks.create([{ channel: "eng", text: "x" }], { idempotencyKey: "plan:7" });
  await c.tasks.create([{ channel: "eng", text: "x" }], { idempotencyKey: "plan:7" });
  assert.deepEqual(seen.map((s) => s.headers.get("idempotency-key")), ["plan:7", "plan:7"]);
  await assert.rejects(c.tasks.create([], { idempotencyKey: "bad key\r\nX: y" }), invalidOptions);
  assert.equal(seen.length, 2, "a bad key sends nothing");
});

test("list_sends_every_filter_in_the_query", async () => {
  const { fetch, seen } = scriptedFetch(json({ tasks: [task(), task({ state: "ready" })] }));
  const listed = await client(fetch).tasks.list({
    state: ["ready", "blocked"],
    channel: "eng",
    labels: { area: "db", team: "a=b" },
    for: "bot",
    limit: 50,
    after: ID,
  });
  assert.equal(listed.length, 2);
  assert.equal(seen[0]!.method, "GET");
  assert.equal(seen[0]!.url.pathname, "/v1/boards/lab/tasks");
  assert.equal(seen[0]!.url.search, `?state=ready&state=blocked&channel=eng&label=area%3Ddb&label=team%3Da%3Db&for=bot&limit=50&after=${ID}`);
  const bare = scriptedFetch(json({ tasks: [] }));
  await client(bare.fetch).tasks.list({ state: "done" });
  assert.equal(bare.seen[0]!.url.search, "?state=done");
});

test("get_reads_one_task_and_refuses_ids_that_could_name_another_path", async () => {
  const { fetch, seen } = scriptedFetch(json(task()));
  const c = client(fetch);
  assert.deepEqual(await c.tasks.get(ID), task());
  assert.equal(seen[0]!.url.pathname, `/v1/boards/lab/tasks/${ID}`);
  for (const bad of ["..", "claim", "../tasks", `${ID}/complete`, "msg_0123456789ABCDEF01234567", `${ID}?x=1`, "msg_%2e%2e", ""]) {
    await assert.rejects(c.tasks.get(bad), invalidOptions, bad);
    await assert.rejects(c.tasks.complete(bad, { epoch: 1 }), invalidOptions, bad);
  }
  assert.equal(seen.length, 1, "no request for a bad id");
});

test("claim_next_sends_filter_lease_and_wait_and_answers_the_task_or_null", async () => {
  const { fetch, seen } = scriptedFetch([json({ task: task() }), json({ task: null })]);
  const c = client(fetch);
  const got = await c.tasks.claimNext({ filter: { channel: "eng", labels: { area: "db" } }, leaseSeconds: 30, waitSeconds: 300 });
  assert.equal(got?.claim_epoch, 3);
  assert.equal(await c.tasks.claimNext(), null);
  assert.equal(seen[0]!.method, "POST");
  assert.equal(seen[0]!.url.href, "http://127.0.0.1:7878/v1/boards/lab/tasks/claim");
  assert.deepEqual(body(seen[0]!), { filter: { channel: "eng", labels: [{ key: "area", value: "db" }] }, lease_seconds: 30, wait_seconds: 240 });
  assert.deepEqual(body(seen[1]!), {});
});

test("claim_next_validates_lease_and_wait_without_a_request", async () => {
  const { fetch, seen } = scriptedFetch(json({ task: null }));
  const c = client(fetch);
  for (const opts of [{ leaseSeconds: 29 }, { leaseSeconds: 3601 }, { leaseSeconds: 60.5 }, { waitSeconds: -1 }, { waitSeconds: 301 }, { waitSeconds: Number.NaN }]) {
    await assert.rejects(c.tasks.claimNext(opts), invalidOptions, JSON.stringify(opts));
  }
  await c.tasks.claimNext({ leaseSeconds: 3600, waitSeconds: 0 });
  assert.equal(seen.length, 1);
});

test("a_claim_cut_off_by_the_network_is_not_retried_and_says_it_may_have_succeeded", async () => {
  const { fetch, seen } = scriptedFetch([new TypeError("socket hang up"), json({ task: task() })]);
  await assert.rejects(client(fetch).tasks.claimNext({ waitSeconds: 10 }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "network");
    assert.match(e.message, /may have succeeded/);
    assert.ok(!e.message.includes(SECRET));
    return true;
  });
  assert.equal(seen.length, 1, "never retried");
});

test("aborting_a_waiting_claim_rejects_with_aborted", async () => {
  let sent!: () => void;
  const inFlight = new Promise<void>((resolve) => (sent = resolve));
  const { fetch, seen } = scriptedFetch(
    (s) =>
      new Promise<Response>((_, reject) => {
        s.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        sent();
      }),
  );
  const controller = new AbortController();
  const pending = client(fetch).tasks.claimNext({ waitSeconds: 300, signal: controller.signal });
  await inFlight;
  controller.abort();
  await assert.rejects(pending, (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "aborted");
    assert.equal(e.name, "AbortError");
    assert.match(e.message, /may have succeeded/);
    return true;
  });
  assert.equal(seen.length, 1);
  await assert.rejects(client(fetch).tasks.claimNext({ signal: AbortSignal.abort() }), (e: unknown) => e instanceof StigmerError && e.code === "aborted");
  assert.equal(seen.length, 1, "an aborted signal sends nothing");
});

test("every_action_posts_its_exact_body", async () => {
  const { fetch, seen } = scriptedFetch(json(task()));
  const t = client(fetch).tasks;
  await t.heartbeat(ID, { epoch: 3 });
  await t.heartbeat(ID, { epoch: 3, leaseSeconds: 60 });
  await t.complete(ID, { epoch: 3 });
  await t.complete(ID, { epoch: 3, note: "done" });
  await t.fail(ID, { epoch: 3, note: "broke" });
  await t.release(ID, { epoch: 0 });
  await t.block(ID, { epoch: 3, reason: "awaiting_approval", note: "ok?" });
  await t.unblock(ID);
  await t.unblock(ID, { note: "go on" });
  await t.cancel(ID);
  await t.assign(ID, { to: "bot" });
  await t.assign(ID, { to: null });
  assert.deepEqual(
    seen.map((s) => [s.method, s.url.pathname.replace(`/v1/boards/lab/tasks/${ID}/`, ""), body(s)]),
    [
      ["POST", "heartbeat", { epoch: 3 }],
      ["POST", "heartbeat", { epoch: 3, lease_seconds: 60 }],
      ["POST", "complete", { epoch: 3 }],
      ["POST", "complete", { epoch: 3, note: "done" }],
      ["POST", "fail", { epoch: 3, note: "broke" }],
      ["POST", "release", { epoch: 0 }],
      ["POST", "block", { epoch: 3, note: "ok?", reason: "awaiting_approval" }],
      ["POST", "unblock", {}],
      ["POST", "unblock", { note: "go on" }],
      ["POST", "cancel", {}],
      ["POST", "assign", { to: "bot" }],
      ["POST", "assign", { to: null }],
    ],
  );
  for (const s of seen) assert.equal(s.headers.get("authorization"), `Bearer ${SECRET}`);
});

test("actions_validate_epoch_lease_and_reason_without_a_request", async () => {
  const { fetch, seen } = scriptedFetch(json(task()));
  const t = client(fetch).tasks;
  await assert.rejects(t.complete(ID, { epoch: -1 }), invalidOptions);
  await assert.rejects(t.complete(ID, { epoch: 1.5 }), invalidOptions);
  await assert.rejects(t.complete(ID, {} as { epoch: number }), invalidOptions);
  await assert.rejects(t.heartbeat(ID, { epoch: 1, leaseSeconds: 10 }), invalidOptions);
  await assert.rejects(t.block(ID, { epoch: 1, reason: "expired_too_often" as "needs_input" }), invalidOptions);
  await assert.rejects(t.assign(ID, {} as { to: null }), invalidOptions);
  assert.equal(seen.length, 0);
});

test("local_mode_task_writes_send_x_stigmer_as", async () => {
  const { fetch, seen } = scriptedFetch(json({ task: null }));
  await new Stigmer({ url: "http://127.0.0.1:7878", fetch, as: "bot" }).tasks.claimNext();
  assert.equal(seen[0]!.headers.get("x-stigmer-as"), "bot");
  assert.equal(seen[0]!.url.pathname, "/v1/boards/main/tasks/claim");
});

test("server_error_codes_map_to_stigmer_errors_and_guards", async () => {
  const cases: [string, number, ((e: unknown) => boolean) | undefined][] = [
    ["stale_claim", 409, isStaleClaim],
    ["task_claimed", 409, isTaskClaimed],
    ["wrong_state", 409, isWrongState],
    ["needs_human", 403, isNeedsHuman],
    ["forbidden", 403, undefined],
    ["not_found", 404, undefined],
    ["board_archived", 409, undefined],
  ];
  const guards = [isStaleClaim, isTaskClaimed, isWrongState, isNeedsHuman];
  for (const [code, status, guard] of cases) {
    const { fetch } = scriptedFetch(errorBody(code, "plain words", { status }));
    const error = await client(fetch).tasks.complete(ID, { epoch: 3 }).catch((e: unknown) => e);
    assert.ok(error instanceof StigmerError, code);
    assert.equal(error.code, code);
    assert.equal(error.status, status);
    assert.equal(error.message, "plain words");
    for (const g of guards) assert.equal(g(error), g === guard, `${code} vs ${g.name}`);
  }
  for (const g of guards) assert.equal(g(new Error("stale_claim")), false);

  const invalid = scriptedFetch(errorBody("invalid_input", "task 1 of the batch depends on itself"));
  await assert.rejects(client(invalid.fetch).tasks.create([{ channel: "eng", text: "x" }]), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "invalid_input");
    assert.equal(e.message, "task 1 of the batch depends on itself");
    return true;
  });
  const limited = scriptedFetch(errorBody("rate_limited", "slow down", { status: 429, headers: { "retry-after": "7" } }));
  await assert.rejects(client(limited.fetch).tasks.claimNext({ waitSeconds: 5 }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "rate_limited");
    assert.equal(e.retryAfterSeconds, 7);
    return true;
  });
});

test("a_task_answer_of_the_wrong_shape_is_a_bad_response", async () => {
  for (const reply of [json({ task: { id: 1 } }), json({ tasks: [{}] }), json({})]) {
    const { fetch } = scriptedFetch([reply, reply.clone()]);
    const c = client(fetch);
    const one = await c.tasks.claimNext().catch((e: unknown) => e);
    assert.ok(one instanceof StigmerError && one.code === "bad_response");
  }
  const { fetch } = scriptedFetch(json({ tasks: [{ id: ID }] }));
  await assert.rejects(client(fetch).tasks.list(), (e: unknown) => e instanceof StigmerError && e.code === "bad_response");
});

test("events_carry_task_kinds_and_unknown_kinds_through", async () => {
  const ev = (seq: number, kind: string) => ({ seq, cursor: `c${seq}`, kind, actor: "bot", message_id: ID, thread_id: ID, channel: "eng", at_ms: 0, hash: "h" });
  const { fetch } = scriptedFetch(json({ events: [ev(1, "task.claimed"), ev(2, "task.someday")], cursor: "c2", timed_out: false }));
  const res = await client(fetch).events();
  assert.deepEqual(res.events.map((e) => e.kind), ["task.claimed", "task.someday"]);
});

function invalidOptions(e: unknown): boolean {
  assert.ok(e instanceof StigmerError);
  assert.equal(e.code, "invalid_options");
  assert.equal(e.status, 0);
  return true;
}

/**
 * A fake clock: every claim that answers null "holds" for the wait_seconds it asked for, so a 300 s
 * claim runs at once. `answers` are the replies in order (a function may throw or abort).
 */
function quietBoard(t: TestContext, answers: (Response | ((s: Seen) => Response))[]) {
  let now = 5_000;
  t.mock.method(performance, "now", () => now);
  return scriptedFetch(
    answers.map((answer) => (s: Seen) => {
      now += Number((body(s) as { wait_seconds?: number }).wait_seconds ?? 0) * 1000;
      return typeof answer === "function" ? answer(s) : answer.clone();
    }),
  );
}
const waits = (seen: Seen[]) => seen.map((s) => (body(s) as { wait_seconds?: number }).wait_seconds);

test("claim_next_of_300_s_waits_in_chunks_below_nodes_300_s_headers_timeout_and_answers_null", async (t) => {
  const { fetch, seen } = quietBoard(t, [json({ task: null }), json({ task: null }), json({ task: task() })]);
  assert.equal(await client(fetch).tasks.claimNext({ filter: { channel: "eng" }, waitSeconds: 300 }), null);
  // Node's fetch fails a request with no response headers after 300 s, so no request may ask for that long.
  assert.deepEqual(waits(seen), [240, 60]);
  for (const s of seen) assert.deepEqual((body(s) as { filter: unknown }).filter, { channel: "eng" });
});

test("claim_next_returns_a_task_that_arrives_on_a_later_chunk", async (t) => {
  const { fetch, seen } = quietBoard(t, [json({ task: null }), json({ task: task() })]);
  const got = await client(fetch).tasks.claimNext({ waitSeconds: 300 });
  assert.equal(got?.claim_epoch, 3);
  assert.equal(seen.length, 2);
  assert.deepEqual(waits(seen), [240, 60]);
});

test("claim_next_of_100_s_is_one_request_of_100", async (t) => {
  const { fetch, seen } = quietBoard(t, [json({ task: null }), json({ task: null })]);
  assert.equal(await client(fetch).tasks.claimNext({ waitSeconds: 100 }), null);
  assert.deepEqual(waits(seen), [100]);
});

test("claim_next_against_a_server_answering_null_at_once_asks_at_most_the_wait_in_all", async () => {
  const { fetch, seen } = scriptedFetch(json({ task: null }));
  const c = client(fetch);
  assert.equal(await c.tasks.claimNext({ waitSeconds: 300 }), null);
  assert.deepEqual(waits(seen), [240, 60]);
  assert.equal(await c.tasks.claimNext({ waitSeconds: 100 }), null);
  assert.deepEqual(waits(seen), [240, 60, 100]);
});

test("claim_next_never_retries_an_error_on_a_later_chunk", async (t) => {
  const { fetch, seen } = quietBoard(t, [
    json({ task: null }),
    () => {
      throw new TypeError("socket hang up");
    },
    json({ task: task() }),
  ]);
  await assert.rejects(client(fetch).tasks.claimNext({ waitSeconds: 300 }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "network");
    assert.match(e.message, /may have succeeded/);
    return true;
  });
  assert.equal(seen.length, 2, "never retried");
});

test("claim_next_aborted_between_chunks_sends_no_further_request", async (t) => {
  const controller = new AbortController();
  const { fetch, seen } = quietBoard(t, [
    () => {
      // Aborted while the first request is answered null: the abort is seen before a second request.
      controller.abort();
      return json({ task: null });
    },
    json({ task: task() }),
  ]);
  await assert.rejects(client(fetch).tasks.claimNext({ waitSeconds: 300, signal: controller.signal }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "aborted");
    assert.doesNotMatch(e.message, /may have succeeded/, "the only request answered null: nothing was claimed");
    return true;
  });
  assert.equal(seen.length, 1);
});
