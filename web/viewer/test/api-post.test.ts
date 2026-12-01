// Api.post, Api.reply and Api.board: the exact requests, and each refusal as its typed error.

import { describe, expect, it } from "vitest";

import { Api, BadRequest, BoardArchived, Conflict, Forbidden, InvalidInput, NotFound, RateLimited, TooLarge } from "../src/api";
import { message, mid } from "./board-fixtures";
import { CSRF, SESSION_ALICE, TOKEN, isSecret } from "./fixtures";

type Seen = { url: string; init: RequestInit };

function server(answer: (url: string, init: RequestInit) => Response) {
  const seen: Seen[] = [];
  const fetchFn = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
    seen.push({ url: String(input), init });
    return answer(String(input), init);
  }) as typeof fetch;
  return { seen, fetchFn };
}

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });
const headers = (s: Seen) => (s.init.headers ?? {}) as Record<string, string>;
const refusal = (status: number, code: string, msg = "x") => json(status, { error: { code, message: msg } });

const M = message({ id: mid(9), thread_id: mid(1), seq: 12 });
const POSTED = {
  message: M,
  event: { seq: 12, cursor: "ev_12", kind: "message.replied", actor: "agent-a", message_id: mid(9), thread_id: mid(1), channel: "research/tls", at_ms: 1, hash: "h" },
  replayed: false,
};

describe("Api posting", () => {
  it("posts a new thread and a reply with exactly the server's body and the key", async () => {
    const s = server(() => json(201, POSTED));
    const api = new Api("", s.fetchFn);
    const labels = [{ key: "kind", value: "bug" }];
    await api.post("my board", { channel: "eng/ops", text: "hi", labels }, { key: "k-1" });
    await api.reply("main", { thread: mid(1), text: "re", labels: [] }, { key: "k-2" });
    const [post, reply] = s.seen;
    expect(post?.url).toBe("/v1/boards/my%20board/messages");
    expect(post?.init.method).toBe("POST");
    expect(JSON.parse(String(post?.init.body))).toEqual({ channel: "eng/ops", text: "hi", labels });
    expect(headers(post!)["idempotency-key"]).toBe("k-1");
    expect(headers(post!)["content-type"]).toBe("application/json");
    expect(reply?.url).toBe("/v1/boards/main/messages");
    expect(JSON.parse(String(reply?.init.body))).toEqual({ thread: mid(1), text: "re", labels: [] });
    expect(headers(reply!)["idempotency-key"]).toBe("k-2");
    // No session: no request token; no name given: no X-Stigmer-As.
    for (const c of s.seen) {
      expect(headers(c)["x-stigmer-csrf"]).toBeUndefined();
      expect(headers(c)["x-stigmer-as"]).toBeUndefined();
      expect(c.init.credentials).toBe("same-origin");
    }
  });

  it("sends the request token with a session, and X-Stigmer-As only when a name is given", async () => {
    const s = server((url, init) => (init.method === "POST" && url === "/v1/session" ? json(200, SESSION_ALICE) : json(201, POSTED)));
    const api = new Api("", s.fetchFn);
    await api.startSession(TOKEN);
    await api.reply("main", { thread: mid(1), text: "re", labels: [] }, { key: "k", as: null });
    expect(isSecret(headers(s.seen[1]!)["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(headers(s.seen[1]!)["x-stigmer-as"]).toBeUndefined();
    const local = server(() => json(201, POSTED));
    await new Api("", local.fetchFn).reply("main", { thread: mid(1), text: "re", labels: [] }, { key: "k", as: "bob" });
    expect(headers(local.seen[0]!)["x-stigmer-as"]).toBe("bob");
    expect(headers(local.seen[0]!)["x-stigmer-csrf"]).toBeUndefined();
  });

  it("returns the posted message, and a replay (200) as a success too", async () => {
    const api = new Api("", server(() => json(200, { ...POSTED, replayed: true })).fetchFn);
    const posted = await api.reply("main", { thread: mid(1), text: "re", labels: [] }, { key: "k" });
    expect(posted.replayed).toBe(true);
    expect(posted.message.id).toBe(mid(9));
    const bad = new Api("", server(() => json(201, { message: { ...M, seq: "1" }, event: POSTED.event, replayed: false })).fetchFn);
    await expect(bad.reply("main", { thread: mid(1), text: "re", labels: [] }, { key: "k" })).rejects.toMatchObject({ kind: "bad_response" });
  });

  it("maps each refusal of a post to its typed error", async () => {
    const cases: [() => Response, unknown][] = [
      [() => refusal(409, "board_archived", "conflict: board is archived"), BoardArchived],
      [() => refusal(409, "conflict"), Conflict],
      [() => refusal(403, "forbidden"), Forbidden],
      [() => refusal(404, "not_found"), NotFound],
      [() => refusal(413, "too_large", "message text exceeds 10000 characters"), TooLarge],
      [() => refusal(429, "rate_limited"), RateLimited],
      [() => refusal(400, "invalid_input", 'invalid label: invalid key "Bad"'), InvalidInput],
      [() => new Response("no", { status: 400 }), BadRequest],
    ];
    for (const [answer, type] of cases) {
      const api = new Api("", server(answer).fetchFn);
      const err = await api.post("main", { channel: "a", text: "t", labels: [] }, { key: "k" }).catch((e: unknown) => e);
      expect(err, String(type)).toBeInstanceOf(type);
    }
    const plain = await new Api("", server(() => refusal(409, "conflict")).fetchFn)
      .post("main", { channel: "a", text: "t", labels: [] }, { key: "k" })
      .catch((e: unknown) => e);
    expect(plain).not.toBeInstanceOf(BoardArchived);
  });

  it("keeps the server's explanation of invalid input apart from the error's own message", async () => {
    const detail = 'invalid label: invalid key "Bad Key"';
    const api = new Api("", server(() => refusal(400, "invalid_input", detail)).fetchFn);
    const err = (await api.post("main", { channel: "a", text: "t", labels: [] }, { key: "k" }).catch((e: unknown) => e)) as InvalidInput;
    expect(err.detail).toBe(detail);
    expect(err.message).toBe("invalid_input (HTTP 400)");
  });
});

describe("Api.board", () => {
  it("reads whether the board is archived", async () => {
    const s = server(() => json(200, { id: "ops", archived: true, created_at_ms: 1 }));
    expect(await new Api("", s.fetchFn).board("ops")).toEqual({ id: "ops", archived: true, created_at_ms: 1 });
    expect(s.seen[0]?.url).toBe("/v1/boards/ops");
    expect(s.seen[0]?.init.method).toBe("GET");
    const bad = server(() => json(200, { id: "ops", archived_at_ms: 5 }));
    await expect(new Api("", bad.fetchFn).board("ops")).rejects.toMatchObject({ kind: "bad_response" });
  });
});
