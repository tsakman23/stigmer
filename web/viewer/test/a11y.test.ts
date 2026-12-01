// Focus after each move, and announcements through an alert line that is attached empty.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { JOINED, SESSION_ALICE, TOKEN, INVITE } from "./fixtures";
import { harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const UNAUTHORIZED = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };

async function signedIn() {
  const h = harness({ "GET /v1/whoami": UNAUTHORIZED, "POST /v1/session": { status: 200, body: SESSION_ALICE } });
  await h.load();
  h.type("token", TOKEN);
  await h.click("Sign in");
  return h;
}

describe("focus", () => {
  it("lands on the shell's heading after sign-in and on the token field after sign-out", async () => {
    const h = await signedIn();
    const focused = h.doc.activeElement;
    expect(focused?.tagName).toBe("h1");
    expect(focused?.getAttribute("tabindex")).toBe("-1");
    expect(focused?.textContent).toBe("board main");
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    expect(h.doc.activeElement).toBe(h.root.byId("token"));
  });

  it("lands on the invite field, then on the heading of the one-time token", async () => {
    const h = harness({ "GET /v1/whoami": UNAUTHORIZED, "POST /v1/join": { status: 201, body: JOINED } });
    await h.load();
    await h.click("Join with an invite");
    expect(h.doc.activeElement).toBe(h.root.byId("invite"));
    h.type("invite", INVITE);
    h.type("join-name", "dana");
    await h.click("Join");
    expect(h.doc.activeElement?.tagName).toBe("h1");
    expect(h.doc.activeElement?.textContent).toBe("Welcome to main");
  });

  it("lands on the heading of the error screen", async () => {
    const h = harness({ "GET /v1/whoami": "unreachable" });
    await h.load();
    expect(h.doc.activeElement?.textContent).toBe("Something went wrong");
  });
});

describe("announcements", () => {
  it("attaches the alert line empty, then says the session ended", async () => {
    const h = await signedIn();
    h.store.api.onSessionEnded?.();
    // The sign-in screen is on the page with its alert line still empty...
    expect(h.root.byId("token")).toBeDefined();
    expect(h.root.alerts()).toEqual([""]);
    // ...and the message arrives after it.
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.sessionEnded]);
  });

  it("attaches the alert line empty on the error screen too", async () => {
    const h = harness({ "GET /v1/whoami": "unreachable" });
    await h.store.load();
    expect(h.root.alerts()).toEqual([""]);
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.unreachable]);
  });
});
