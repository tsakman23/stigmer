import { afterEach, describe, expect, it, vi } from "vitest";

import { INVITE, JOINED, NEW_TOKEN, SESSION_ALICE, harness, leaks } from "./harness";
import { MESSAGES } from "../src/messages";
import { joinScreen } from "../src/ui/join";
import { FakeElement } from "./fake-dom";
import { WHOAMI_LOCAL, isSecret } from "./fixtures";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const SIGNED_OUT = { "GET /v1/whoami": { status: 401, body: { error: { code: "unauthorized", message: "x" } } } };
const REFUSED = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };

async function onJoin(routes = {}) {
  const h = harness({ ...SIGNED_OUT, ...routes });
  await h.load();
  await h.click("Join with an invite");
  return h;
}

async function joined() {
  const h = await onJoin({ "POST /v1/join": { status: 201, body: JOINED } });
  h.type("invite", INVITE);
  h.type("join-name", "dana");
  await h.click("Join");
  return h;
}

describe("join", () => {
  it("is reached from sign-in and asks for the invite as text and a name", async () => {
    const h = await onJoin();
    expect(h.root.byId("invite").getAttribute("type")).toBe("password");
    expect(h.root.byId("join-name").getAttribute("aria-describedby")).toBe("join-name-hint");
    expect(h.root.byId("join-name-hint").textContent).toContain("Lowercase letters");
    expect(h.doc.activeElement).toBe(h.root.byId("invite"));
    await h.click("Back to sign in");
    expect(h.root.byId("token")).toBeDefined();
  });

  it("sends the invite in the body only and shows the new token once", async () => {
    const h = await joined();
    const post = h.calls.find((c) => c.method === "POST");
    expect(post?.url).toBe("/v1/join");
    expect(isSecret(post?.body, JSON.stringify({ invite: INVITE, name: "dana" }))).toBe(true);
    const box = h.root.byId("new-token");
    expect(isSecret(box.value, NEW_TOKEN)).toBe(true);
    expect(box.readOnly).toBe(true);
    expect(h.text()).toContain("Save this token now. It is shown once.");
    expect(h.text()).toContain("You joined board main as dana (human, member).");
    // The token is in the box's value and nowhere else; the invite is nowhere at all.
    expect(leaks(h, NEW_TOKEN, box)).toEqual([]);
    expect(leaks(h, INVITE)).toEqual([]);
  });

  it("copies the token to the clipboard and says so", async () => {
    const h = await joined();
    await h.click("Copy");
    expect(h.copied.length === 1 && isSecret(h.copied[0], NEW_TOKEN)).toBe(true);
    expect(h.root.descendants().find((e) => e.getAttribute("role") === "status")?.textContent).toBe("Copied");
  });

  it("says plainly when copying fails", async () => {
    const h = await joined();
    h.copy.mockImplementationOnce(async () => {
      throw new Error("denied");
    });
    await h.click("Copy");
    expect(h.root.alerts()).toEqual(["Copy did not work. Select the token and copy it yourself."]);
  });

  it("continues into a session with the token and takes it off the page", async () => {
    const h = await joined();
    const box = h.root.byId("new-token");
    h.routes["POST /v1/session"] = { status: 200, body: { ...SESSION_ALICE, principal: "dana" } };
    await h.click("Continue");
    expect(isSecret(h.calls.filter((c) => c.method === "POST").at(-1)?.body, JSON.stringify({ token: NEW_TOKEN }))).toBe(true);
    expect(h.text()).toContain("you: dana human");
    expect(box.value === "").toBe(true);
    expect(leaks(h, NEW_TOKEN)).toEqual([]);
  });

  it("keeps the token on screen when the session does not start", async () => {
    const h = await joined();
    h.routes["POST /v1/session"] = "unreachable";
    await h.click("Continue");
    expect(isSecret(h.root.byId("new-token").value, NEW_TOKEN)).toBe(true);
    expect(h.root.alerts()).toEqual(["The session did not start. Keep the token and try again, or sign in with it later."]);
  });

  it("answers every refusal the same way and clears the invite", async () => {
    for (const reply of [REFUSED, { status: 400, body: {} }, { status: 403, body: {} }, { status: 404, body: {} }]) {
      const h = await onJoin({ "POST /v1/join": reply });
      h.type("invite", INVITE);
      h.type("join-name", "dana");
      await h.click("Join");
      expect(h.root.alerts(), String(reply.status)).toEqual(["That invite did not work."]);
      expect(h.root.byId("invite").value === "").toBe(true);
      expect(h.root.byId("join-name").value).toBe("dana");
      expect(leaks(h, INVITE)).toEqual([]);
      vi.unstubAllGlobals();
    }
  });

  it("says to wait on a 429 and when the server cannot be reached", async () => {
    for (const [reply, text] of [
      [{ status: 429, body: {} }, "Too many attempts. Wait a minute and try again."],
      ["unreachable", "Could not reach the server."],
    ] as const) {
      const h = await onJoin({ "POST /v1/join": reply });
      h.type("invite", INVITE);
      h.type("join-name", "dana");
      await h.click("Join");
      expect(h.root.alerts()).toEqual([text]);
      vi.unstubAllGlobals();
    }
  });

  it("says a taken name plainly and keeps the unused invite", async () => {
    const h = await onJoin({ "POST /v1/join": { status: 409, body: { error: { code: "conflict", message: "x" } } } });
    h.type("invite", INVITE);
    h.type("join-name", "alice");
    await h.click("Join");
    expect(h.root.alerts()).toEqual([MESSAGES.nameTaken]);
    expect(isSecret(h.root.byId("invite").value, INVITE)).toBe(true);
    expect(h.root.byId("join-name").value).toBe("alice");
    expect(h.doc.activeElement).toBe(h.root.byId("join-name"));
    expect(leaks(h, INVITE, h.root.byId("invite"))).toEqual([]);
    h.routes["POST /v1/join"] = { status: 201, body: JOINED };
    h.type("join-name", "dana");
    await h.click("Join");
    expect(isSecret(h.calls.at(-1)?.body, JSON.stringify({ invite: INVITE, name: "dana" }))).toBe(true);
  });

  it("says a 409 from a local-mode server is not about the name", async () => {
    const h = harness({ "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL }, "POST /v1/join": { status: 409, body: {} } });
    await h.load();
    h.root.replaceChildren(joinScreen(h.store, () => undefined, () => undefined).root as unknown as FakeElement);
    h.type("invite", INVITE);
    h.type("join-name", "dana");
    await h.click("Join");
    expect(h.root.alerts()).toEqual([MESSAGES.joinLocalMode]);
  });

  it("checks the name before sending anything, and keeps the invite", async () => {
    const h = await onJoin({ "POST /v1/join": { status: 201, body: JOINED } });
    h.type("invite", INVITE);
    h.type("join-name", "Dana Smith");
    await h.click("Join");
    expect(h.root.alerts()[0]).toContain("Choose a name of lowercase letters");
    expect(h.calls.filter((c) => c.method === "POST")).toEqual([]);
    expect(isSecret(h.root.byId("invite").value, INVITE)).toBe(true);
    h.type("invite", "");
    h.type("join-name", "dana");
    await h.click("Join");
    expect(h.root.alerts()).toEqual(["Paste your invite first."]);
  });
});
