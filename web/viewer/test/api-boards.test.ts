// Api.boards, Api.createBoard and Api.archiveBoard: the exact requests, and each refusal as its
// typed error.

import { describe, expect, it } from "vitest";

import { Api, BoardArchived, BoardExists, BoardProtected, Forbidden, InvalidInput, NotFound, Unauthorized } from "../src/api";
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
const headers = (s: Seen | undefined) => (s?.init.headers ?? {}) as Record<string, string>;
const refusal = (status: number, code: string, msg = "x") => json(status, { error: { code, message: msg } });

const TEAM = { id: "team", archived: false, created_at_ms: 7 };
const OLD = { id: "old", archived: true, created_at_ms: 3 };

/** An Api holding a session (so it has a request token), over `answer`. */
async function signedIn(answer: (url: string, init: RequestInit) => Response) {
  const s = server((url, init) => (url === "/v1/session" ? json(200, SESSION_ALICE) : answer(url, init)));
  const api = new Api("", s.fetchFn);
  await api.startSession(TOKEN);
  return { api, seen: s.seen };
}

describe("Api boards", () => {
  it("lists the boards with a plain GET", async () => {
    const s = server(() => json(200, { boards: [TEAM, OLD] }));
    expect(await new Api("", s.fetchFn).boards()).toEqual([TEAM, OLD]);
    const [call] = s.seen;
    expect(call?.url).toBe("/v1/boards");
    expect(call?.init.method).toBe("GET");
    expect(call?.init.body).toBeUndefined();
    expect(headers(call)).toEqual({ accept: "application/json" });
  });

  it("refuses a listing it does not understand", async () => {
    for (const body of [{}, { boards: [{ id: "x" }] }, { boards: [{ ...TEAM, archived: "no" }] }, [TEAM]]) {
      const s = server(() => json(200, body));
      await expect(new Api("", s.fetchFn).boards(), JSON.stringify(body)).rejects.toMatchObject({ kind: "bad_response" });
    }
  });

  it("creates a board with exactly {name} and the request token", async () => {
    const { api, seen } = await signedIn(() => json(201, TEAM));
    expect(await api.createBoard("team")).toEqual(TEAM);
    const call = seen[1];
    expect(call?.url).toBe("/v1/boards");
    expect(call?.init.method).toBe("POST");
    expect(call?.init.body).toBe('{"name":"team"}');
    const sent = headers(call);
    expect(Object.keys(sent).sort()).toEqual(["accept", "content-type", "x-stigmer-csrf"]);
    expect(isSecret(sent["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(sent["content-type"]).toBe("application/json");
  });

  it("archives a board with the request token and no body, its name encoded in the path", async () => {
    const { api, seen } = await signedIn(() => json(200, { ...TEAM, id: "a.b-c", archived: true }));
    expect(await api.archiveBoard("a.b-c")).toEqual({ id: "a.b-c", archived: true, created_at_ms: 7 });
    const call = seen[1];
    expect(call?.url).toBe("/v1/boards/a.b-c/archive");
    expect(call?.init.method).toBe("POST");
    expect(call?.init.body).toBeUndefined();
    expect(Object.keys(headers(call)).sort()).toEqual(["accept", "x-stigmer-csrf"]);
    expect(isSecret(headers(call)["x-stigmer-csrf"], CSRF)).toBe(true);
  });

  it("sends neither a request token nor X-Stigmer-As in local mode (no session)", async () => {
    const s = server((url) => json(url.endsWith("/archive") ? 200 : 201, TEAM));
    const api = new Api("", s.fetchFn);
    await api.createBoard("team");
    await api.archiveBoard("team");
    for (const call of s.seen) {
      expect(headers(call)["x-stigmer-csrf"]).toBeUndefined();
      expect(headers(call)["x-stigmer-as"]).toBeUndefined();
    }
  });

  it("names a taken board BoardExists and a protected one BoardProtected", async () => {
    const taken = server(() => refusal(409, "conflict", "board already exists"));
    const err = await new Api("", taken.fetchFn).createBoard("team").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(BoardExists);
    const main = server(() => refusal(409, "conflict", "the main board cannot be archived"));
    expect(await new Api("", main.fetchFn).archiveBoard("main").catch((e: unknown) => e)).toBeInstanceOf(BoardProtected);
    // A 409 board_archived stays what it is.
    const archived = server(() => refusal(409, "board_archived"));
    expect(await new Api("", archived.fetchFn).createBoard("x").catch((e: unknown) => e)).toBeInstanceOf(BoardArchived);
  });

  it("keeps the server's explanation of a refused name, and maps 403, 404 and 401", async () => {
    const bad = server(() => refusal(400, "invalid_input", "invalid body: invalid board id"));
    const err = await new Api("", bad.fetchFn).createBoard("Team").catch((e: unknown) => e);
    expect(err).toBeInstanceOf(InvalidInput);
    expect((err as InvalidInput).detail).toBe("invalid body: invalid board id");
    const cases: [number, string, unknown][] = [
      [403, "forbidden", Forbidden],
      [404, "not_found", NotFound],
      [401, "unauthorized", Unauthorized],
    ];
    for (const [status, code, type] of cases) {
      const s = server(() => refusal(status, code));
      expect(await new Api("", s.fetchFn).archiveBoard("team").catch((e: unknown) => e)).toBeInstanceOf(type as never);
    }
  });

  it("forgets the request token without a request, so a later 401 does not end the session twice", async () => {
    let ended = 0;
    const { api, seen } = await signedIn(() => refusal(401, "unauthorized"));
    api.onSessionEnded = () => void ended++;
    api.forgetSession();
    await expect(api.boards()).rejects.toBeInstanceOf(Unauthorized);
    expect(ended).toBe(0);
    expect(seen.length).toBe(2);
    expect(headers(seen[1])["x-stigmer-csrf"]).toBeUndefined();
  });
});
