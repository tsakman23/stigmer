import { describe, expect, it } from "vitest";

import { Api, ApiError, BadRequest, Conflict, Forbidden, InvalidCursor, Network, NotFound, RateLimited, Unauthorized, errorFor } from "../src/api";
import { CSRF, INVITE, JOINED, SESSION_ALICE, TOKEN, holdsSecret, isSecret } from "./fixtures";

type Seen = { url: string; init: RequestInit };

function server(answer: (url: string, init: RequestInit) => Response | Promise<Response>) {
  const seen: Seen[] = [];
  const fetchFn = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
    seen.push({ url: String(input), init });
    return answer(String(input), init);
  }) as typeof fetch;
  return { seen, fetchFn };
}

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });
const headers = (s: Seen) => (s.init.headers ?? {}) as Record<string, string>;

describe("Api", () => {
  it("uses the server address setting, same origin by default", async () => {
    const a = server(() => json(401, {}));
    await expect(new Api("", a.fetchFn).whoami()).rejects.toBeInstanceOf(Unauthorized);
    expect(a.seen[0]?.url).toBe("/v1/whoami");
    const b = server(() => json(401, {}));
    await expect(new Api("https://board.example", b.fetchFn).whoami()).rejects.toBeInstanceOf(Unauthorized);
    expect(b.seen[0]?.url).toBe("https://board.example/v1/whoami");
    expect(b.seen[0]?.init.credentials).toBe("same-origin");
    expect(b.seen[0]?.init.redirect).toBe("error");
  });

  it("maps each refusal to its typed error", () => {
    expect(errorFor(401)).toBeInstanceOf(Unauthorized);
    expect(errorFor(403)).toBeInstanceOf(Forbidden);
    expect(errorFor(404)).toBeInstanceOf(NotFound);
    expect(errorFor(409)).toBeInstanceOf(Conflict);
    expect(errorFor(429)).toBeInstanceOf(RateLimited);
    expect(errorFor(400)).toBeInstanceOf(BadRequest);
    expect(errorFor(413)).toBeInstanceOf(BadRequest);
    expect(errorFor(500)).toMatchObject({ kind: "bad_response", status: 500 });
  });

  it("turns a failed fetch into Network", async () => {
    const s = server(() => {
      throw new TypeError("Failed to fetch");
    });
    await expect(new Api("", s.fetchFn).whoami()).rejects.toBeInstanceOf(Network);
  });

  it("sends the request token on every write after sign-in, and not before", async () => {
    const s = server((url, init) => {
      if (url === "/v1/session" && init.method === "POST") return json(200, SESSION_ALICE);
      if (url === "/v1/join") return json(201, JOINED);
      return new Response(null, { status: 204 });
    });
    const api = new Api("", s.fetchFn);
    await api.join(INVITE, "dana");
    await api.startSession(TOKEN);
    await api.join(INVITE, "erin");
    await api.endSession();
    const [joinBefore, signIn, joinAfter, signOut] = s.seen;
    expect(headers(joinBefore!)["x-stigmer-csrf"]).toBeUndefined();
    expect(headers(signIn!)["x-stigmer-csrf"]).toBeUndefined();
    expect(isSecret(headers(joinAfter!)["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(isSecret(headers(signOut!)["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(signOut!.init.method).toBe("DELETE");
    // After sign-out the request token is gone.
    await api.join(INVITE, "fay");
    expect(headers(s.seen[4]!)["x-stigmer-csrf"]).toBeUndefined();
  });

  it("forgets the request token only when sign-out succeeds", async () => {
    let answer = (): Response => {
      throw new TypeError("Failed to fetch");
    };
    const s = server((url, init) => (init.method === "POST" ? json(200, SESSION_ALICE) : answer()));
    const api = new Api("", s.fetchFn);
    await api.startSession(TOKEN);
    await expect(api.endSession()).rejects.toBeInstanceOf(Network);
    answer = () => json(500, {});
    await expect(api.endSession()).rejects.toMatchObject({ kind: "bad_response", status: 500 });
    answer = () => new Response(null, { status: 204 });
    await api.endSession();
    await expect(api.endSession()).resolves.toBeUndefined();
    const sent = s.seen.slice(1).map((c) => isSecret(headers(c)["x-stigmer-csrf"], CSRF));
    expect(sent).toEqual([true, true, true, false]);
  });

  it("reports a 401 as the session ending, once, only while a session is held", async () => {
    const s = server((url, init) => (url === "/v1/session" && init.method === "POST" ? json(200, SESSION_ALICE) : json(401, {})));
    const api = new Api("", s.fetchFn);
    let ended = 0;
    api.onSessionEnded = () => void ended++;
    await expect(api.whoami()).rejects.toBeInstanceOf(Unauthorized);
    expect(ended).toBe(0);
    await api.startSession(TOKEN);
    await expect(api.join(INVITE, "dana")).rejects.toBeInstanceOf(Unauthorized);
    await expect(api.whoami()).rejects.toBeInstanceOf(Unauthorized);
    expect(ended).toBe(1);
    // The request token went with the session.
    await expect(api.join(INVITE, "dana")).rejects.toBeInstanceOf(Unauthorized);
    expect(headers(s.seen.at(-1)!)["x-stigmer-csrf"]).toBeUndefined();
  });

  it("puts no credential in an error", async () => {
    for (const status of [400, 401, 403, 409, 429, 500]) {
      const s = server(() => json(status, { error: { code: "x", message: TOKEN } }));
      const err = await new Api("", s.fetchFn).startSession(TOKEN).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ApiError);
      const e = err as ApiError;
      expect(holdsSecret(`${e.message} ${e.stack ?? ""} ${JSON.stringify(e)}`, TOKEN)).toBe(false);
    }
    const s = server(() => json(201, { token: "", board: "main" }));
    await expect(new Api("", s.fetchFn).join(INVITE, "dana")).rejects.toMatchObject({ kind: "bad_response" });
  });

  it("reads a board's channel list, threads and a thread at the right paths", async () => {
    const msg = { id: "msg_1", board: "main", channel: "a/b", thread_id: "msg_1", author: "x", text: "t", labels: [], at_ms: 1, seq: 2 };
    const s = server((url) => {
      if (url.includes("/channel-list")) return json(200, { channels: [{ path: "a/b", thread_count: 1, last_seq: 2 }] });
      if (url.includes("/channels?")) return json(200, { threads: [{ thread_id: "msg_1", channel: "a/b", root_text_preview: "t", reply_count: 0, last_at_ms: 1 }] });
      return json(200, { root: msg, replies: [{ ...msg, author_kind: "agent" }], has_more_after: false, has_more_before: true, prev_before: "ev_2" });
    });
    const api = new Api("", s.fetchFn);
    expect(await api.channelList("main")).toEqual([{ path: "a/b", thread_count: 1, last_seq: 2 }]);
    await api.channelList("my board", { prefix: "a", limit: 5 });
    expect((await api.threads("main", "a/b", { limit: 50, before: "msg_9" }))[0]?.thread_id).toBe("msg_1");
    await api.threads("main", "a/b");
    expect((await api.thread("main", "msg_1")).replies[0]?.author_kind).toBe("agent");
    expect((await api.thread("main", "msg_1", { latest: true, limit: 200 })).prev_before).toBe("ev_2");
    await api.thread("main", "msg_1", { before: "ev_2", limit: 200 });
    expect(s.seen.map((c) => c.url)).toEqual([
      "/v1/boards/main/channel-list",
      "/v1/boards/my%20board/channel-list?prefix=a&limit=5",
      "/v1/boards/main/channels?prefix=a%2Fb&limit=50&before=msg_9",
      "/v1/boards/main/channels?prefix=a%2Fb",
      "/v1/boards/main/threads/msg_1",
      "/v1/boards/main/threads/msg_1?latest=true&limit=200",
      "/v1/boards/main/threads/msg_1?before=ev_2&limit=200",
    ]);
    for (const c of s.seen) {
      expect(c.init.method).toBe("GET");
      expect(c.init.credentials).toBe("same-origin");
    }
  });

  it("refuses board answers of the wrong shape and maps refusals", async () => {
    const msg = { id: "m", board: "main", channel: "a", thread_id: "m", author: "x", text: "t", labels: [], at_ms: 1, seq: 2 };
    const bad: [string, unknown][] = [
      ["list", { channels: [{ path: "a" }] }],
      ["threads", { threads: [{ thread_id: "m" }] }],
      ["thread", { root: { ...msg, text: 1 }, replies: [] }],
      ["thread", { root: { ...msg, author_kind: "robot" }, replies: [] }],
      ["thread", { root: msg, replies: [{ ...msg, labels: [{ key: "k" }] }] }],
    ];
    for (const [which, body] of bad) {
      const api = new Api("", server(() => json(200, body)).fetchFn);
      const call = which === "list" ? api.channelList("main") : which === "threads" ? api.threads("main", "a") : api.thread("main", "m");
      await expect(call, JSON.stringify(body)).rejects.toMatchObject({ kind: "bad_response" });
    }
    await expect(new Api("", server(() => json(404, {})).fetchFn).thread("main", "m")).rejects.toBeInstanceOf(NotFound);
    await expect(new Api("", server(() => json(403, {})).fetchFn).channelList("main")).rejects.toBeInstanceOf(Forbidden);
  });

  it("refuses a session answer without a request token", async () => {
    const s = server(() => json(200, { ...SESSION_ALICE, csrf: "" }));
    await expect(new Api("", s.fetchFn).session()).rejects.toMatchObject({ kind: "bad_response" });
  });
});

describe("Api.events", () => {
  const event = { seq: 3, cursor: "ev_x", kind: "message.replied", actor: "a", message_id: "m", thread_id: "t", channel: "c", at_ms: 1, hash: "h" };

  it("asks from_now, after or neither, with the wait time and the abort signal", async () => {
    const s = server(() => json(200, { events: [event], cursor: "ev_x", timed_out: false }));
    const api = new Api("", s.fetchFn);
    const signal = new AbortController().signal;
    expect(await api.events("my board", { fromNow: true, timeoutS: 0 })).toEqual({ events: [event], cursor: "ev_x", timed_out: false });
    await api.events("main", { after: "ev_a+b/c=", timeoutS: 25, signal });
    await api.events("main", { timeoutS: 25 });
    expect(s.seen.map((x) => x.url)).toEqual([
      "/v1/boards/my%20board/events?from_now=true&timeout_s=0",
      "/v1/boards/main/events?after=ev_a%2Bb%2Fc%3D&timeout_s=25",
      "/v1/boards/main/events?timeout_s=25",
    ]);
    expect(s.seen[1]?.init.signal).toBe(signal);
  });

  it("maps a 400 invalid_cursor to InvalidCursor and any other 400 to BadRequest", async () => {
    const bad = (code: string) => server(() => json(400, { error: { code, message: "x" } }));
    await expect(new Api("", bad("invalid_cursor").fetchFn).events("main", { after: "x", timeoutS: 0 })).rejects.toBeInstanceOf(InvalidCursor);
    await expect(new Api("", bad("invalid_input").fetchFn).events("main", { after: "x", timeoutS: 0 })).rejects.toBeInstanceOf(BadRequest);
    const notJson = server(() => new Response("no", { status: 400 }));
    await expect(new Api("", notJson.fetchFn).events("main", { timeoutS: 0 })).rejects.toBeInstanceOf(BadRequest);
    const refused = server(() => json(429, { error: { code: "rate_limited", message: "x" } }));
    await expect(new Api("", refused.fetchFn).events("main", { timeoutS: 25 })).rejects.toMatchObject({ kind: "rate_limited", retryAfterS: null });
    const later = server(() => new Response("{}", { status: 429, headers: { "retry-after": "7" } }));
    const err = await new Api("", later.fetchFn).events("main", { timeoutS: 0 }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(RateLimited);
    expect((err as RateLimited).retryAfterS).toBe(7);
  });

  it("refuses an answer that is not an events body", async () => {
    for (const body of [{ events: [{ ...event, seq: "3" }], cursor: null, timed_out: false }, { events: [], cursor: 1, timed_out: false }, { events: [] }]) {
      const s = server(() => json(200, body));
      await expect(new Api("", s.fetchFn).events("main", { timeoutS: 0 })).rejects.toMatchObject({ kind: "bad_response" });
    }
  });
});
