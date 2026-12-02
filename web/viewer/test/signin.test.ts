import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { CSRF, INVITE, JOINED, SESSION_ALICE, TOKEN, WHOAMI_ALICE, harness, leaks, settle } from "./harness";
import { isSecret } from "./fixtures";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const UNAUTHORIZED = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };
const SIGNED_OUT = { "GET /v1/whoami": { status: 401, body: { error: { code: "unauthorized", message: "x" } } } };

async function signedIn() {
  const h = harness({ ...SIGNED_OUT, "POST /v1/session": { status: 200, body: SESSION_ALICE } });
  await h.load();
  h.type("token", TOKEN);
  await h.click("Sign in");
  return h;
}

describe("network sign-in", () => {
  it("shows the sign-in screen when there is no session", async () => {
    const h = harness(SIGNED_OUT);
    await h.load();
    const token = h.root.byId("token");
    expect(token.getAttribute("type")).toBe("password");
    expect(token.getAttribute("autocomplete")).toBe("off");
    expect(token.getAttribute("spellcheck")).toBe("false");
    expect(h.root.descendants().find((e) => e.tagName === "label")?.getAttribute("for")).toBe("token");
    expect(h.text()).toContain("Join with an invite");
    expect(h.doc.activeElement).toBe(token);
    expect(h.root.alerts()).toEqual([""]);
  });

  it("starts a session with the token and shows the shell", async () => {
    const h = await signedIn();
    const post = h.calls.find((c) => c.method === "POST");
    expect(post?.url).toBe("/v1/session");
    expect(isSecret(post?.body, JSON.stringify({ token: TOKEN }))).toBe(true);
    expect(post?.init.credentials).toBe("same-origin");
    expect(post?.headers["x-stigmer-csrf"]).toBeUndefined();
    const text = h.text();
    expect(text).toContain("stigmer");
    expect(text).toContain("board main");
    expect(text).toContain("you: alice human");
    expect(text).toContain("Sign out");
    // The board's panes open on the session's board.
    expect(h.calls.map((c) => `${c.method} ${c.url}`)).toContain("GET /v1/boards/main/channel-list");
    expect(h.store.phase).toMatchObject({ kind: "signed-in", state: { mode: "network" } });
    expect(leaks(h, TOKEN)).toEqual([]);
  });

  it("signs in with Enter too", async () => {
    const h = harness({ ...SIGNED_OUT, "POST /v1/session": { status: 200, body: SESSION_ALICE } });
    await h.load();
    h.type("token", TOKEN);
    await h.enter("token");
    expect(h.text()).toContain("you: alice human");
  });

  it("shows the board and the name in the header through the same safe text as messages", async () => {
    const h = harness({
      ...SIGNED_OUT,
      "POST /v1/session": { status: 200, body: { ...SESSION_ALICE, principal: "al\u{202E}ice", scope: { board: "ma\u{200B}in" } } },
    });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    const header = h.root.descendants().find((e) => e.tagName === "header")!;
    expect(header.textContent).toContain("board ma\\u{200b}in");
    expect(header.textContent).toContain("you: al\\u{202e}ice");
    expect(header.textContent).not.toContain("\u{202E}");
  });

  it("names the whole server for the instance credential", async () => {
    const h = harness({
      ...SIGNED_OUT,
      "POST /v1/session": { status: 200, body: { ...SESSION_ALICE, principal: "root", role: null, scope: { instance: true } } },
    });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    expect(h.text()).toContain("whole server");
    expect(h.text()).not.toContain("board main");
  });

  it("shows the 401 message and clears the input", async () => {
    const h = harness({ ...SIGNED_OUT, "POST /v1/session": { status: 401, body: { error: { code: "unauthorized", message: "x" } } } });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    expect(h.root.alerts()).toEqual([
      "That token is not valid, has expired or was revoked. (Archiving a board revokes its member and bridge tokens, and nobody can sign in to an archived board here.)",
    ]);
    expect(h.root.byId("token").value === "").toBe(true);
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: null });
    expect(leaks(h, TOKEN)).toEqual([]);
  });

  it("says to wait on a 429", async () => {
    const h = harness({ ...SIGNED_OUT, "POST /v1/session": { status: 429, body: { error: { code: "rate_limited", message: "x" } } } });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    expect(h.root.alerts()).toEqual(["Too many attempts. Wait a minute and try again."]);
    expect(h.root.byId("token").value === "").toBe(true);
    expect(leaks(h, TOKEN)).toEqual([]);
  });

  it("says when the server cannot be reached", async () => {
    const h = harness({ ...SIGNED_OUT, "POST /v1/session": "unreachable" });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    expect(h.root.alerts()).toEqual(["Could not reach the server."]);
    expect(h.root.byId("token").value === "").toBe(true);
    expect(leaks(h, TOKEN)).toEqual([]);
  });

  it("asks for a token before sending anything", async () => {
    const h = harness(SIGNED_OUT);
    await h.load();
    await h.click("Sign in");
    expect(h.root.alerts()).toEqual(["Paste your token first."]);
    expect(h.calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("shows the shell straight away when the browser already has a session", async () => {
    const h = harness({
      "GET /v1/whoami": { status: 200, body: WHOAMI_ALICE },
      "GET /v1/session": { status: 200, body: SESSION_ALICE },
    });
    await h.load();
    expect(h.text()).toContain("you: alice human");
    // Then the board opens: the feed's position, then its channel list and whether it is
    // archived (this fake server has neither, so nothing more).
    expect(h.calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      "GET /v1/whoami",
      "GET /v1/session",
      "GET /v1/boards/main/events?from_now=true&timeout_s=0",
      "GET /v1/boards/main/channel-list",
      "GET /v1/boards/main",
    ]);
  });

  it("renders server-supplied names with markup as text", async () => {
    const hostile = '<img src=x onerror=1>';
    const h = harness({
      ...SIGNED_OUT,
      "POST /v1/session": { status: 200, body: { ...SESSION_ALICE, principal: hostile, scope: { board: hostile } } },
    });
    await h.load();
    h.type("token", TOKEN);
    await h.click("Sign in");
    expect(h.text()).toContain(`you: ${hostile} human`);
    expect(h.text()).toContain(`board ${hostile}`);
    expect(h.doc.created.map((e) => e.tagName)).not.toContain("img");
  });
});

describe("after sign-in", () => {
  it("signs out with DELETE and the request token, back to sign-in", async () => {
    const h = await signedIn();
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    const del = h.calls.find((c) => c.method === "DELETE");
    expect(del?.url).toBe("/v1/session");
    expect(isSecret(del?.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(del?.init.credentials).toBe("same-origin");
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: null });
    expect(h.root.byId("token")).toBeDefined();
    expect(h.root.alerts()).toEqual([""]);
  });

  it("returns to sign-in with a note when a check finds the session gone", async () => {
    const h = await signedIn();
    h.routes["GET /v1/session"] = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };
    h.doc.dispatch("visibilitychange");
    await settle();
    expect(h.calls.at(-1)?.url).toBe("/v1/session");
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: MESSAGES.sessionEnded });
    expect(h.root.alerts()).toEqual(["Your session ended. Sign in again."]);
    expect(h.root.byId("token")).toBeDefined();
  });

  it("returns to sign-in, saying so once, on a 401 from any call after sign-in", async () => {
    for (const call of ["GET", "POST", "check"] as const) {
      const h = await signedIn();
      const ended: string[] = [];
      h.store.subscribe((p) => {
        if (p.kind === "signed-out" && p.notice === MESSAGES.sessionEnded) ended.push(call);
      });
      h.routes["GET /v1/whoami"] = UNAUTHORIZED;
      h.routes["POST /v1/join"] = UNAUTHORIZED;
      h.routes["GET /v1/session"] = UNAUTHORIZED;
      // Called straight on the client, as later screens will, with no wrapper of their own.
      const once = (): Promise<unknown> =>
        call === "GET" ? h.store.api.whoami() : call === "POST" ? h.store.api.join(INVITE, "zed") : h.store.check();
      await once().catch(() => undefined);
      await once().catch(() => undefined);
      await settle();
      expect(ended, call).toEqual([call]);
      expect(h.root.alerts(), call).toEqual([MESSAGES.sessionEnded]);
      expect(h.root.byId("token"), call).toBeDefined();
      vi.unstubAllGlobals();
    }
  });

  it("returns to sign-in with a note when sign-out finds the session gone", async () => {
    const h = await signedIn();
    h.routes["DELETE /v1/session"] = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };
    await h.click("Sign out");
    expect(h.root.alerts()).toEqual(["Your session ended. Sign in again."]);
  });

  it("does not check while the page is hidden", async () => {
    const h = await signedIn();
    const before = h.calls.length;
    h.doc.visibilityState = "hidden";
    h.doc.dispatch("visibilitychange");
    await settle();
    expect(h.calls.length).toBe(before);
  });

  it("keeps the shell and says so when sign-out cannot reach the server", async () => {
    const h = await signedIn();
    h.routes["DELETE /v1/session"] = "unreachable";
    await h.click("Sign out");
    expect(h.store.phase.kind).toBe("signed-in");
    // The shell's own alert line comes first; the panes have their own.
    expect(h.root.alerts()[0]).toBe("Could not reach the server.");
  });

  it("keeps the request token when sign-out fails, so a retry still sends it", async () => {
    const h = await signedIn();
    h.routes["DELETE /v1/session"] = "unreachable";
    await h.click("Sign out");
    expect(h.store.phase.kind).toBe("signed-in");
    h.routes["POST /v1/join"] = { status: 201, body: JOINED };
    await h.store.api.join(INVITE, "zed");
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    const writes = h.calls.filter((c) => c.method === "DELETE" || c.url === "/v1/join");
    expect(writes.map((c) => `${c.method} ${c.url}`)).toEqual(["DELETE /v1/session", "POST /v1/join", "DELETE /v1/session"]);
    expect(writes.every((c) => isSecret(c.headers["x-stigmer-csrf"], CSRF))).toBe(true);
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: null });
  });

  it("uses the fresh request token from a session check for later writes", async () => {
    const h = await signedIn();
    h.routes["GET /v1/session"] = { status: 200, body: { ...SESSION_ALICE, csrf: "csrf-second" } };
    h.doc.dispatch("visibilitychange");
    await settle();
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    expect(isSecret(h.calls.find((c) => c.method === "DELETE")?.headers["x-stigmer-csrf"], "csrf-second")).toBe(true);
  });
});

describe("loading", () => {
  it("says plainly when the server cannot be reached", async () => {
    const h = harness({ "GET /v1/whoami": "unreachable" });
    await h.load();
    expect(h.root.alerts()).toEqual(["Could not reach the server."]);
  });

  it("says what the server answered on any other failure", async () => {
    const h = harness({ "GET /v1/whoami": { status: 500, body: { error: { code: "internal", message: "x" } } } });
    await h.load();
    expect(h.root.alerts()).toEqual(["The server answered 500."]);
  });

  it("treats a malformed whoami as not understood", async () => {
    for (const body of [{ principal: 7 }, { ...WHOAMI_ALICE, mode: "both" }, { ...WHOAMI_ALICE, mode: null }]) {
      const h = harness({ "GET /v1/whoami": { status: 200, body } });
      await h.load();
      expect(h.root.alerts(), JSON.stringify(body)).toEqual(["The server's answer was not understood."]);
      vi.unstubAllGlobals();
    }
  });
});
