import { describe, expect, it } from "vitest";

import { Api, ApiError, BadRequest, Conflict, Forbidden, Network, NotFound, RateLimited, Unauthorized, errorFor } from "../src/api";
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

  it("refuses a session answer without a request token", async () => {
    const s = server(() => json(200, { ...SESSION_ALICE, csrf: "" }));
    await expect(new Api("", s.fetchFn).session()).rejects.toMatchObject({ kind: "bad_response" });
  });
});
