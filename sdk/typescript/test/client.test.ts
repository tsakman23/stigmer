import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { inspect } from "node:util";
import { test } from "node:test";

import { DEFAULT_CHANNEL_LIST_LIMIT, MAX_CHANNEL_LIST_LIMIT, Stigmer, StigmerError } from "../src/index.js";
import { EMPTY_EVENTS, errorBody, json, scriptedFetch } from "./fakes.js";

const SECRET = "stg_secretvalue1234567890";

function client(fetchFn: ReturnType<typeof scriptedFetch>["fetch"], extra: Record<string, unknown> = {}) {
  return new Stigmer({ url: "http://127.0.0.1:7878", fetch: fetchFn, ...extra });
}

test("bearer_token_sent_in_header_never_in_url", async () => {
  const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
  await client(fetch, { token: SECRET }).events({ channel: "a", label: "k=v" });
  const req = seen[0]!;
  assert.equal(req.headers.get("authorization"), `Bearer ${SECRET}`);
  assert.equal(req.headers.get("x-stigmer-as"), null);
  assert.ok(!req.url.href.includes(SECRET));
  assert.ok(!(req.body ?? "").includes(SECRET));
});

test("token_provider_function_is_called_per_request", async () => {
  const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
  let calls = 0;
  const c = client(fetch, { token: async () => `tok${++calls}` });
  await c.events();
  await c.events();
  assert.equal(calls, 2);
  assert.deepEqual(
    seen.map((s) => s.headers.get("authorization")),
    ["Bearer tok1", "Bearer tok2"],
  );
});

test("as_header_is_sent_only_without_a_token", async () => {
  const local = scriptedFetch(json(EMPTY_EVENTS));
  await client(local.fetch, { as: "alice" }).events();
  assert.equal(local.seen[0]!.headers.get("x-stigmer-as"), "alice");
  assert.equal(local.seen[0]!.headers.get("authorization"), null);

  const net = scriptedFetch(json(EMPTY_EVENTS));
  await client(net.fetch, { as: "alice", token: SECRET }).events();
  assert.equal(net.seen[0]!.headers.get("x-stigmer-as"), null);
});

test("post_sends_labels_as_key_value_pairs_and_key_as_idempotency_header", async () => {
  const posted = { message: {}, event: {}, replayed: false };
  const { fetch, seen } = scriptedFetch([json(posted, { status: 201 }), json(posted, { status: 201 })]);
  const c = client(fetch, { as: "alice" });
  await c.post("research/tls", "hello", { labels: { kind: "finding", n: "1" }, key: "k-1" });
  await c.reply("msg_abc", "re");
  const [first, second] = seen;
  assert.equal(first!.method, "POST");
  assert.equal(first!.url.pathname, "/v1/boards/main/messages");
  assert.equal(first!.headers.get("idempotency-key"), "k-1");
  assert.deepEqual(JSON.parse(first!.body!), {
    channel: "research/tls",
    text: "hello",
    labels: [
      { key: "kind", value: "finding" },
      { key: "n", value: "1" },
    ],
  });
  assert.deepEqual(JSON.parse(second!.body!), { thread: "msg_abc", text: "re" });
  assert.equal(second!.headers.get("idempotency-key"), null);
});

test("channel_prefix_trailing_slash_is_stripped", async () => {
  const { fetch, seen } = scriptedFetch(json({ threads: [] }));
  await client(fetch).readChannel("research/tls//", { limit: 5, before: "msg_x" });
  const url = seen[0]!.url;
  assert.equal(url.pathname, "/v1/boards/main/channels");
  assert.equal(url.searchParams.get("prefix"), "research/tls");
  assert.equal(url.searchParams.get("limit"), "5");
  assert.equal(url.searchParams.get("before"), "msg_x");
});

test("list_channels_builds_the_url_and_parses_the_body", async () => {
  const channels = [
    { path: "research/tls", thread_count: 2, last_seq: 9 },
    { path: "ops", thread_count: 1, last_seq: 4 },
  ];
  const { fetch, seen } = scriptedFetch([json({ channels }), json({ channels: [] })]);
  const c = client(fetch, { board: "team" });
  assert.deepEqual(await c.listChannels({ prefix: "research//", limit: 5 }), channels);
  assert.deepEqual(await c.listChannels(), []);
  const [filtered, all] = seen;
  assert.equal(filtered!.method, "GET");
  assert.equal(filtered!.url.pathname, "/v1/boards/team/channel-list");
  assert.deepEqual([...filtered!.url.searchParams], [["prefix", "research"], ["limit", "5"]]);
  assert.equal(all!.url.pathname, "/v1/boards/team/channel-list");
  assert.equal(all!.url.search, "", "no options, no query parameters");
});

test("channel_list_limits_mirror_the_core_constants", () => {
  // CHANNEL_LIST_DEFAULT_LIMIT and CHANNEL_LIST_MAX_LIMIT in crates/stigmer-core/src/model.rs.
  assert.equal(DEFAULT_CHANNEL_LIST_LIMIT, 200);
  assert.equal(MAX_CHANNEL_LIST_LIMIT, 500);
});

test("list_channels_2xx_with_wrong_shape_is_bad_response", async () => {
  const bodies = [
    { threads: [] },
    { channels: {} },
    { channels: [{ path: "eng", thread_count: "2", last_seq: 1 }] },
    { channels: [{ path: 3, thread_count: 1, last_seq: 1 }] },
    { channels: [{ path: "eng", thread_count: 1 }] },
    { channels: [null] },
  ];
  const { fetch } = scriptedFetch(bodies.map((b) => json(b)));
  const c = client(fetch);
  for (const body of bodies) {
    await assert.rejects(c.listChannels(), (e: unknown) => e instanceof StigmerError && e.code === "bad_response", JSON.stringify(body));
  }
});

test("board_is_in_the_path_and_thread_ids_are_url_encoded", async () => {
  const { fetch, seen } = scriptedFetch([json({ threads: [] }), errorBody("not_found", "no", { status: 404 })]);
  const c = client(fetch, { board: "a.b_c-1" });
  await c.readChannel("eng");
  await assert.rejects(c.readThread("msg_1/../x"));
  assert.equal(seen[0]!.url.pathname, "/v1/boards/a.b_c-1/channels");
  assert.equal(seen[1]!.url.pathname, "/v1/boards/a.b_c-1/threads/msg_1%2F..%2Fx");
});

test("read_thread_sends_the_page_options_and_returns_the_page_fields", async () => {
  const page = { root: {}, replies: [], has_more_after: true, has_more_before: false, next_after: "ev_n" };
  const { fetch, seen } = scriptedFetch([json(page), json(page), json(page)]);
  const c = client(fetch);
  const got = await c.readThread("msg_1");
  assert.equal(got.has_more_after, true);
  assert.equal(got.next_after, "ev_n");
  await c.readThread("msg_1", { limit: 5, after: "ev_a" });
  await c.readThread("msg_1", { latest: true, limit: 2, before: "ev_b" });
  assert.deepEqual(seen.map((s) => [s.url.pathname, [...s.url.searchParams]]), [
    ["/v1/boards/main/threads/msg_1", []],
    ["/v1/boards/main/threads/msg_1", [["limit", "5"], ["after", "ev_a"]]],
    ["/v1/boards/main/threads/msg_1", [["limit", "2"], ["before", "ev_b"], ["latest", "true"]]],
  ]);
});

test("read_thread_all_pages_after_each_next_after_until_no_more", async () => {
  const m = (n: number) => ({ id: `msg_${n}` });
  const { fetch, seen } = scriptedFetch([
    json({ root: m(0), replies: [m(1), m(2)], has_more_after: true, has_more_before: false, next_after: "ev_2", prev_before: "ev_1" }),
    json({ root: m(0), replies: [m(3), m(4)], has_more_after: true, has_more_before: true, next_after: "ev_4", prev_before: "ev_3" }),
    json({ root: m(0), replies: [m(5)], has_more_after: false, has_more_before: true, next_after: "ev_5", prev_before: "ev_5" }),
  ]);
  const thread = await client(fetch).readThreadAll("msg_0", { limit: 2 });
  assert.deepEqual(thread, { root: m(0), replies: [m(1), m(2), m(3), m(4), m(5)] });
  assert.deepEqual(seen.map((s) => [...s.url.searchParams]), [
    [["limit", "2"]],
    [["limit", "2"], ["after", "ev_2"]],
    [["limit", "2"], ["after", "ev_4"]],
  ]);
});

test("read_thread_all_stops_at_max_replies_with_the_cursor_to_read_on", async () => {
  const page = (n: number, next: string) =>
    json({ root: {}, replies: Array.from({ length: n }, () => ({})), has_more_after: true, has_more_before: false, next_after: next });
  const { fetch, seen } = scriptedFetch([page(2, "ev_2"), page(1, "ev_3")]);
  await assert.rejects(client(fetch).readThreadAll("msg_0", { limit: 2, maxReplies: 3 }), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "too_many_replies");
    assert.equal(
      e.message,
      'the thread has more than 3 replies; read on with readThread(id, { after: "ev_3" }), or raise maxReplies',
    );
    return true;
  });
  // Never more than the bound: the last page asks only for the room left.
  assert.deepEqual(seen.map((s) => [...s.url.searchParams]), [
    [["limit", "2"]],
    [["limit", "1"], ["after", "ev_2"]],
  ]);
});

test("read_thread_all_refuses_a_page_that_does_not_move_on", async () => {
  const page = json({ root: {}, replies: [{}], has_more_after: true, has_more_before: false, next_after: "ev_1" });
  const { fetch, seen } = scriptedFetch([page, page, page]);
  await assert.rejects(client(fetch).readThreadAll("msg_0"), (e: unknown) => e instanceof StigmerError && e.code === "bad_response");
  assert.equal(seen.length, 2);
});

test("read_thread_checks_the_page_cursors", async () => {
  const bad = [{ next_after: 3 }, { prev_before: null }];
  const { fetch } = scriptedFetch(bad.map((b) => json({ root: {}, replies: [], has_more_after: false, has_more_before: false, ...b })));
  for (const b of bad) {
    await assert.rejects(client(fetch).readThread("msg_0"), (e: unknown) => e instanceof StigmerError && e.code === "bad_response", JSON.stringify(b));
  }
});

test("read_thread_all_ends_on_an_empty_page_whatever_it_says", async () => {
  const { fetch, seen } = scriptedFetch([
    json({ root: {}, replies: [{}], has_more_after: true, has_more_before: false, next_after: "ev_1" }),
    json({ root: {}, replies: [], has_more_after: true, has_more_before: true }),
  ]);
  const thread = await client(fetch).readThreadAll("msg_0");
  assert.equal(thread.replies.length, 1);
  assert.equal(seen.length, 2);
});

test("events_asks_the_server_to_hold_at_most_240_s_below_nodes_headers_timeout", async () => {
  const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
  await client(fetch).events({ timeoutS: 300 });
  await client(fetch).events({ timeoutS: 240 });
  assert.deepEqual(seen.map((s) => s.url.searchParams.get("timeout_s")), ["240", "240"]);
});

test("events_sends_only_known_query_names_and_encodes_values", async () => {
  const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
  await client(fetch).events({
    after: "ev_a&b=c",
    channel: "research/tls",
    thread: "msg_1",
    label: "k=v w",
    timeoutS: 7,
    limit: 3,
  });
  await client(fetch).events({ fromNow: true });
  const known = new Set(["after", "from_now", "channel", "thread", "label", "timeout_s", "limit"]);
  for (const s of seen) for (const name of s.url.searchParams.keys()) assert.ok(known.has(name), name);
  const first = seen[0]!.url.searchParams;
  assert.equal(first.get("after"), "ev_a&b=c");
  assert.equal(first.get("label"), "k=v w");
  assert.equal(first.get("timeout_s"), "7");
  assert.equal(first.get("from_now"), null);
  assert.equal(seen[1]!.url.searchParams.get("from_now"), "true");
  assert.equal([...seen[1]!.url.searchParams.keys()].length, 1);
});

test("errors_carry_server_codes_and_unknown_codes_are_preserved", async () => {
  const { fetch } = scriptedFetch([
    errorBody("not_found", "no such thread", { status: 404 }),
    errorBody("quota_exceeded_v9", "future code", { status: 402 }),
  ]);
  const c = client(fetch);
  await assert.rejects(c.readThread("msg_1"), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "not_found");
    assert.equal(e.status, 404);
    assert.equal(e.message, "no such thread");
    return true;
  });
  await assert.rejects(c.readThread("msg_1"), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "quota_exceeded_v9");
    assert.equal(e.status, 402);
    return true;
  });
});

test("retry_after_is_exposed_on_429", async () => {
  const { fetch } = scriptedFetch(errorBody("rate_limited", "slow down", { status: 429, headers: { "retry-after": "7" } }));
  await assert.rejects(client(fetch).events(), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "rate_limited");
    assert.equal(e.status, 429);
    assert.equal(e.retryAfterSeconds, 7);
    return true;
  });
});

test("non_json_error_body_becomes_bad_response", async () => {
  const { fetch } = scriptedFetch([
    new Response("<html>502 Bad Gateway</html>", { status: 502 }),
    json({ unexpected: true }, { status: 500 }),
    new Response('{"events": [', { status: 200 }),
    new Response("not json", { status: 200 }),
  ]);
  const c = client(fetch);
  for (const status of [502, 500, 200, 200]) {
    await assert.rejects(c.events(), (e: unknown) => {
      assert.ok(e instanceof StigmerError, String(e));
      assert.equal(e.code, "bad_response");
      assert.equal(e.status, status);
      return true;
    });
  }
});

test("network_failure_is_code_network", async () => {
  const cause = new TypeError("fetch failed");
  const { fetch } = scriptedFetch(cause);
  await assert.rejects(client(fetch, { token: SECRET }).events(), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "network");
    assert.equal(e.status, 0);
    assert.equal(e.cause, cause);
    return true;
  });
});

test("client_never_leaks_the_token_in_errors_or_inspection", async () => {
  const c = client(
    scriptedFetch([
      errorBody("unauthorized", "invalid or expired credentials", { status: 401 }),
      new TypeError("fetch failed"),
    ]).fetch,
    { token: SECRET, as: "alice" },
  );
  const views = [JSON.stringify(c), String(c), inspect(c, { depth: 10, showHidden: true }), `${c}`];
  for (const call of [() => c.whoami(), () => c.whoami()]) {
    try {
      await call();
      assert.fail("expected a rejection");
    } catch (e) {
      views.push(String((e as Error).message), inspect(e, { depth: 10, showHidden: true }), JSON.stringify(e));
    }
  }
  for (const v of views) assert.ok(!v.includes(SECRET), "token leaked");
});

test("token_with_control_characters_is_refused_without_echoing_it", async () => {
  const bad = "tok\nX-Evil: 1";
  const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
  await assert.rejects(client(fetch, { token: bad }).events(), (e: unknown) => {
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "invalid_token");
    assert.ok(!e.message.includes("X-Evil"));
    return true;
  });
  assert.equal(seen.length, 0);
});

test("events_2xx_with_wrong_shape_is_bad_response", async () => {
  const bodies = [
    { events: "nope", cursor: null, timed_out: true },
    { events: [], cursor: 5, timed_out: true },
    { events: [], cursor: null },
    { events: [null], cursor: null, timed_out: false },
    [],
    null,
  ];
  const { fetch } = scriptedFetch(bodies.map((b) => json(b)));
  const c = client(fetch);
  for (let i = 0; i < bodies.length; i++) {
    await assert.rejects(c.events(), (e: unknown) => {
      assert.ok(e instanceof StigmerError, String(e));
      assert.equal(e.code, "bad_response");
      assert.equal(e.status, 200);
      return true;
    });
  }
});

test("post_2xx_with_wrong_shape_is_bad_response", async () => {
  const { fetch } = scriptedFetch([
    json({ message: null, event: {}, replayed: false }, { status: 201 }),
    json({ message: {} }, { status: 201 }),
    json({ threads: {} }),
    json({ root: {}, replies: null }),
    json({ principal: 3 }),
  ]);
  const c = client(fetch, { as: "alice" });
  const calls = [() => c.post("eng", "x"), () => c.reply("msg_1", "x"), () => c.readChannel("eng"), () => c.readThread("msg_1"), () => c.whoami()];
  for (const call of calls) {
    await assert.rejects(call(), (e: unknown) => e instanceof StigmerError && e.code === "bad_response");
  }
});

test("token_provider_returning_empty_or_non_string_is_invalid_token_before_any_request", async () => {
  for (const bad of ["", 42, undefined, null]) {
    const { fetch, seen } = scriptedFetch(json(EMPTY_EVENTS));
    const c = client(fetch, { token: () => bad });
    await assert.rejects(c.events(), (e: unknown) => {
      assert.ok(e instanceof StigmerError);
      assert.equal(e.code, "invalid_token");
      assert.equal(e.status, 0);
      return true;
    });
    assert.equal(seen.length, 0);
  }
  const empty = scriptedFetch(json(EMPTY_EVENTS));
  await assert.rejects(client(empty.fetch, { token: "" }).events(), (e: unknown) => e instanceof StigmerError && e.code === "invalid_token");
  assert.equal(empty.seen.length, 0);
});

test("constructor_validation_errors_are_invalid_options_and_never_echo_the_url", () => {
  const cases: [Record<string, unknown>, string][] = [
    [{ url: "not a url with u:p@secret" }, "bad url"],
    [{ url: "ftp://host" }, "bad scheme"],
    [{ url: "http://host", board: "" }, "empty board"],
    [{ url: "http://host", board: "." }, "dot board"],
    [{ url: "http://host", board: ".." }, "dots board"],
    [{ url: "http://host", board: "a".repeat(65) }, "long board"],
    [{ url: "http://host", board: "a/b" }, "slash board"],
    [{ url: "http://host", board: "Main" }, "uppercase board"],
    [{ url: "http://host", as: "bad\nname" }, "bad as"],
  ];
  for (const [options, why] of cases) {
    assert.throws(
      () => new Stigmer(options as unknown as ConstructorParameters<typeof Stigmer>[0]),
      (e: unknown) => {
        assert.ok(e instanceof StigmerError, why);
        assert.equal(e.code, "invalid_options");
        assert.equal(e.status, 0);
        assert.ok(!e.message.includes("secret"));
        return true;
      },
      why,
    );
  }
});

test("valid_board_names_are_accepted", () => {
  for (const board of ["main", "a", "a".repeat(64), "v1.2_x-y", "..x", "a."]) {
    assert.doesNotThrow(() => new Stigmer({ url: "http://127.0.0.1:7878", board }), board);
  }
});

test("url_credentials_are_never_echoed_or_sent", async () => {
  const seenUrls: string[] = [];
  const failing = async (input: string | URL | Request): Promise<Response> => {
    seenUrls.push(String(input));
    throw new TypeError(`fetch failed for ${String(input)}`);
  };
  const c = new Stigmer({ url: "https://bob:hunter2@board.test:8443/base/", fetch: failing, token: SECRET });
  const views = [JSON.stringify(c), String(c), inspect(c, { depth: 5 })];
  try {
    await c.events();
    assert.fail("expected rejection");
  } catch (e) {
    views.push(String((e as Error).message), inspect(e, { depth: 10, showHidden: true }));
    assert.ok(e instanceof StigmerError);
    assert.equal(e.code, "network");
  }
  for (const v of views) {
    assert.ok(!v.includes("hunter2") && !v.includes("bob:"), "url credentials leaked");
  }
  assert.ok(seenUrls[0]!.startsWith("https://board.test:8443/base/v1/boards/main/events"));
});

// The same vectors the CLI's server_url test reads: both keep the same base for every URL.
const URL_VECTORS = new URL("../../../../crates/stigmer-cli/tests/data/server-url-vectors.json", import.meta.url);

test("url_base_matches_the_cli_for_the_shared_vectors", async () => {
  const { vectors } = JSON.parse(await readFile(URL_VECTORS, "utf8")) as {
    vectors: { input: string; base: string | null }[];
  };
  assert.ok(vectors.length > 15);
  for (const { input, base } of vectors) {
    if (base === null) {
      assert.throws(() => new Stigmer({ url: input }), StigmerError, input);
      continue;
    }
    let seen = "";
    const failing = async (url: string | URL | Request): Promise<Response> => {
      seen = String(url);
      throw new TypeError("offline");
    };
    await assert.rejects(new Stigmer({ url: input, fetch: failing }).whoami());
    assert.equal(seen, `${base}/v1/whoami`, input);
  }
});

test("no_runtime_dependencies", async () => {
  const pkg = JSON.parse(await readFile(new URL("../../package.json", import.meta.url), "utf8"));
  assert.equal(pkg.dependencies, undefined);
  assert.equal(pkg.peerDependencies, undefined);
  assert.equal(pkg.optionalDependencies, undefined);
  assert.deepEqual(Object.keys(pkg.devDependencies).sort(), ["@types/node", "typescript"]);
});

test("whoami_accepts_a_known_mode_or_none_and_rejects_any_other", async () => {
  const base = { principal: "alice", kind: "agent", board: null, role: "admin", instance_admin: false };
  const { fetch } = scriptedFetch([
    json({ ...base, mode: "local" }),
    json({ ...base, mode: "network" }),
    json(base),
    json({ ...base, mode: "both" }),
    json({ ...base, mode: null }),
    json({ ...base, mode: 1 }),
  ]);
  const c = client(fetch, { as: "alice" });
  assert.equal((await c.whoami()).mode, "local");
  assert.equal((await c.whoami()).mode, "network");
  const old = await c.whoami();
  assert.equal(old.mode, undefined, "an older server sends no mode");
  assert.ok(!("mode" in old));
  for (let i = 0; i < 3; i++) {
    await assert.rejects(c.whoami(), (e: unknown) => e instanceof StigmerError && e.code === "bad_response" && e.status === 200);
  }
});
