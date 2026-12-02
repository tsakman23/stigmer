// Api.members, removeMember, createInvite, tokens and revokeToken: the exact requests (the request
// token on every write, never X-Stigmer-As), the answers they accept, and each refusal as its
// typed error. The invite's secret is never in an error.

import { describe, expect, it } from "vitest";

import { Api, BoardArchived, Forbidden, InvalidInput, NeedsNetworkMode, NotFound } from "../src/api";
import { CSRF, SESSION_ALICE, TOKEN, holdsSecret, isSecret } from "./fixtures";
import { INVITE_SECRET, MEMBERS, TOKENS } from "./manage-fixtures";

type Seen = { url: string; init: RequestInit };

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });
const headers = (s: Seen | undefined) => (s?.init.headers ?? {}) as Record<string, string>;
const refusal = (status: number, code: string, msg = "x") => json(status, { error: { code, message: msg } });

/** An Api holding a session (so it has a request token), over `answer`. */
async function signedIn(answer: (url: string, init: RequestInit) => Response) {
  const seen: Seen[] = [];
  const fetchFn = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = String(input);
    if (url === "/v1/session") return json(200, SESSION_ALICE);
    seen.push({ url, init });
    return answer(url, init);
  }) as typeof fetch;
  const api = new Api("", fetchFn);
  await api.startSession(TOKEN);
  return { api, seen };
}

const noContent = () => new Response(null, { status: 204 });

describe("Api members", () => {
  it("lists the members with a plain GET", async () => {
    const { api, seen } = await signedIn(() => json(200, { members: MEMBERS }));
    expect(await api.members("team")).toEqual(MEMBERS);
    expect(seen[0]?.url).toBe("/v1/boards/team/members");
    expect(seen[0]?.init.method).toBe("GET");
    expect(headers(seen[0])).toEqual({ accept: "application/json" });
  });

  it("refuses a listing it does not understand", async () => {
    const bad = [{}, { members: [{ name: "a" }] }, { members: [{ ...MEMBERS[0], role: "owner" }] }, { members: [{ ...MEMBERS[0], last_seen_ms: "x" }] }];
    for (const body of bad) {
      const { api } = await signedIn(() => json(200, body));
      await expect(api.members("team"), JSON.stringify(body)).rejects.toMatchObject({ kind: "bad_response" });
    }
  });

  it("removes a member with DELETE, the name encoded and the request token", async () => {
    const { api, seen } = await signedIn(() => noContent());
    await api.removeMember("team", "a/b c");
    expect(seen[0]?.url).toBe("/v1/boards/team/members/a%2Fb%20c");
    expect(seen[0]?.init.method).toBe("DELETE");
    expect(seen[0]?.init.body).toBeUndefined();
    expect(isSecret(headers(seen[0])["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(headers(seen[0])["x-stigmer-as"]).toBeUndefined();
  });
});

describe("Api invites", () => {
  it("creates an invite with exactly {kind, role, expires_in_minutes} and the request token", async () => {
    const { api, seen } = await signedIn(() => json(201, { invite: INVITE_SECRET, expires_at_ms: 9 }));
    const made = await api.createInvite("team", { kind: "agent", role: "member", expires_in_minutes: 90 });
    expect(isSecret(made.invite, INVITE_SECRET)).toBe(true);
    expect(made.expires_at_ms).toBe(9);
    expect(seen[0]?.url).toBe("/v1/boards/team/invites");
    expect(seen[0]?.init.method).toBe("POST");
    expect(JSON.parse(String(seen[0]?.init.body))).toEqual({ kind: "agent", role: "member", expires_in_minutes: 90 });
    expect(headers(seen[0])["content-type"]).toBe("application/json");
    expect(isSecret(headers(seen[0])["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(headers(seen[0])["x-stigmer-as"]).toBeUndefined();
  });

  it("refuses an answer without an invite, and never puts the secret in the error", async () => {
    for (const body of [{}, { invite: "", expires_at_ms: 1 }, { invite: INVITE_SECRET }]) {
      const { api } = await signedIn(() => json(201, body));
      const err = await api.createInvite("team", { kind: "human", role: "member", expires_in_minutes: 60 }).catch((e: unknown) => e);
      expect(err).toMatchObject({ kind: "bad_response" });
      expect(holdsSecret(String(err) + JSON.stringify(err), INVITE_SECRET)).toBe(false);
    }
  });

  it("gives the server's explanation of a refused invite", async () => {
    const { api } = await signedIn(() => refusal(400, "invalid_input", "expires_in_minutes must be between 1 and 10080"));
    const err = await api.createInvite("team", { kind: "human", role: "member", expires_in_minutes: 60 }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(InvalidInput);
    expect((err as InvalidInput).detail).toBe("expires_in_minutes must be between 1 and 10080");
  });
});

describe("Api tokens", () => {
  it("lists the tokens with a plain GET", async () => {
    const { api, seen } = await signedIn(() => json(200, { tokens: TOKENS }));
    expect(await api.tokens("team")).toEqual(TOKENS);
    expect(seen[0]?.url).toBe("/v1/boards/team/tokens");
    expect(seen[0]?.init.method).toBe("GET");
  });

  it("refuses a listing it does not understand", async () => {
    for (const body of [{ tokens: [{ id: "x" }] }, { tokens: [{ ...TOKENS[0], revoked: "no" }] }, { tokens: {} }]) {
      const { api } = await signedIn(() => json(200, body));
      await expect(api.tokens("team"), JSON.stringify(body)).rejects.toMatchObject({ kind: "bad_response" });
    }
  });

  it("revokes a token with DELETE and the request token", async () => {
    const { api, seen } = await signedIn(() => noContent());
    await api.revokeToken("team", "00112233aabbccdd");
    expect(seen[0]?.url).toBe("/v1/boards/team/tokens/00112233aabbccdd");
    expect(seen[0]?.init.method).toBe("DELETE");
    expect(isSecret(headers(seen[0])["x-stigmer-csrf"], CSRF)).toBe(true);
  });
});

describe("Api manage refusals", () => {
  const calls: [string, (api: Api) => Promise<unknown>][] = [
    ["members", (api) => api.members("team")],
    ["removeMember", (api) => api.removeMember("team", "bob")],
    ["createInvite", (api) => api.createInvite("team", { kind: "human", role: "member", expires_in_minutes: 60 })],
    ["tokens", (api) => api.tokens("team")],
    ["revokeToken", (api) => api.revokeToken("team", "00112233aabbccdd")],
  ];

  it.each(calls)("%s: 403, 404, a local server's 409 and an archived board's 409", async (_, call) => {
    const answers: [Response, unknown][] = [
      [refusal(403, "forbidden"), Forbidden],
      [refusal(404, "not_found"), NotFound],
      [refusal(409, "conflict", "this server is in local mode; run stigmerd admin enable-auth"), NeedsNetworkMode],
      [refusal(409, "board_archived"), BoardArchived],
    ];
    for (const [response, type] of answers) {
      const { api } = await signedIn(() => response.clone());
      await expect(call(api)).rejects.toBeInstanceOf(type as new () => Error);
    }
  });
});
