// The sign-in state on its own: every phase and the moves between them, with a fake server.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Api, Unauthorized } from "../src/api";
import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { SessionStore, type Phase } from "../src/session";
import { SESSION_ALICE, TOKEN, WHOAMI_ALICE, WHOAMI_LOCAL } from "./fixtures";
import { fakeStorage } from "./harness";

type Answer = { status: number; body?: unknown } | "unreachable";

/** A store over a server that answers `METHOD path` from `answers` (404 otherwise). */
function storeFor(answers: Record<string, Answer>) {
  const fetchFn = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const answer = answers[`${init.method ?? "GET"} ${String(input)}`];
    if (answer === "unreachable") throw new TypeError("Failed to fetch");
    if (answer === undefined) return new Response("{}", { status: 404 });
    return new Response(answer.body === undefined ? null : JSON.stringify(answer.body), { status: answer.status });
  }) as typeof fetch;
  const store = new SessionStore(new Api("", fetchFn));
  const seen: Phase[] = [];
  store.subscribe((p) => seen.push(p));
  return { store, seen, answers };
}

const UNAUTHORIZED: Answer = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };
let local: ReturnType<typeof fakeStorage>;

beforeEach(() => {
  local = fakeStorage();
  vi.stubGlobal("localStorage", local);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("SessionStore.load", () => {
  it("starts in loading, with the mode unknown", () => {
    const { store } = storeFor({});
    expect(store.phase).toEqual({ kind: "loading" });
    expect(store.mode).toBeNull();
  });

  it("asks for a name in local mode when none is saved", async () => {
    const { store } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } });
    await store.load();
    expect(store.phase).toEqual({ kind: "local-name", current: null });
    expect(store.mode).toBe("local");
  });

  it("signs in locally with the saved name", async () => {
    local.data.set(LOCAL_NAME_KEY, "bob");
    const { store } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } });
    await store.load();
    expect(store.phase).toEqual({
      kind: "signed-in",
      state: { mode: "local", me: { principal: "bob", role: null, scope: "instance" } },
    });
  });

  it("is signed out in network mode on a 401, with no notice", async () => {
    const { store } = storeFor({ "GET /v1/whoami": UNAUTHORIZED });
    await store.load();
    expect(store.phase).toEqual({ kind: "signed-out", notice: null });
    expect(store.mode).toBe("network");
  });

  it("is signed in when the browser already has a session", async () => {
    const { store } = storeFor({
      "GET /v1/whoami": { status: 200, body: WHOAMI_ALICE },
      "GET /v1/session": { status: 200, body: SESSION_ALICE },
    });
    await store.load();
    expect(store.phase).toEqual({
      kind: "signed-in",
      state: { mode: "network", me: { principal: "alice", kind: "human", role: "member", scope: "board", board: "main" } },
    });
  });

  it("is signed out when whoami answers but the session is gone", async () => {
    const { store } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_ALICE }, "GET /v1/session": UNAUTHORIZED });
    await store.load();
    expect(store.phase).toEqual({ kind: "signed-out", notice: null });
  });

  it("names the failure when the server cannot be asked", async () => {
    for (const [answer, message] of [
      ["unreachable", MESSAGES.unreachable],
      [{ status: 500, body: {} }, MESSAGES.serverAnswered(500)],
      [{ status: 200, body: { principal: 1 } }, MESSAGES.notUnderstood],
    ] as const) {
      const { store } = storeFor({ "GET /v1/whoami": answer });
      await store.load();
      expect(store.phase).toEqual({ kind: "error", message });
    }
  });
});

describe("SessionStore sign-in and out", () => {
  it("signs in with a token, keeping no token in its state", async () => {
    const { store } = storeFor({ "GET /v1/whoami": UNAUTHORIZED, "POST /v1/session": { status: 200, body: SESSION_ALICE } });
    await store.load();
    await store.signIn(TOKEN);
    expect(store.phase.kind).toBe("signed-in");
    expect(JSON.stringify(store.phase).includes(TOKEN)).toBe(false);
    expect(JSON.stringify(store.phase).includes(SESSION_ALICE.csrf)).toBe(false);
  });

  it("stays signed out and throws when the token is refused", async () => {
    const { store } = storeFor({ "GET /v1/whoami": UNAUTHORIZED, "POST /v1/session": UNAUTHORIZED });
    await store.load();
    await expect(store.signIn(TOKEN)).rejects.toBeInstanceOf(Unauthorized);
    expect(store.phase).toEqual({ kind: "signed-out", notice: null });
  });

  it("signs out of a network session", async () => {
    const { store, answers } = storeFor({ "GET /v1/whoami": UNAUTHORIZED, "POST /v1/session": { status: 200, body: SESSION_ALICE } });
    await store.load();
    await store.signIn(TOKEN);
    answers["DELETE /v1/session"] = { status: 204 };
    await store.signOut();
    expect(store.phase).toEqual({ kind: "signed-out", notice: null });
  });

  it("asks for a name again when signing out locally, without a request", async () => {
    local.data.set(LOCAL_NAME_KEY, "bob");
    const { store } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } });
    await store.load();
    await store.signOut();
    expect(store.phase).toEqual({ kind: "local-name", current: "bob" });
  });

  it("saves a valid local name and refuses an invalid one without a change", async () => {
    const { store, seen } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } });
    await store.load();
    const before = seen.length;
    expect(() => store.setLocalName("Not Valid")).toThrow();
    expect(seen.length).toBe(before);
    expect(local.writes).toEqual([]);
    store.setLocalName("carol");
    expect(local.writes).toEqual([[LOCAL_NAME_KEY, "carol"]]);
    expect(store.phase).toMatchObject({ kind: "signed-in", state: { mode: "local", me: { principal: "carol" } } });
  });

  it("checks the session only when signed in to a network server", async () => {
    const calls: string[] = [];
    const { store } = storeFor({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } });
    store.subscribe((p) => calls.push(p.kind));
    await store.check();
    expect(calls).toEqual([]);
  });

  it("stops calling a listener after it unsubscribes", async () => {
    const { store } = storeFor({ "GET /v1/whoami": UNAUTHORIZED });
    const heard: string[] = [];
    const stop = store.subscribe((p) => heard.push(p.kind));
    stop();
    await store.load();
    expect(heard).toEqual([]);
  });
});
