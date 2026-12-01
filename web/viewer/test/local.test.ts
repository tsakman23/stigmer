import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { WHOAMI_LOCAL, harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const LOCAL = { "GET /v1/whoami": { status: 200, body: WHOAMI_LOCAL } };

describe("local mode", () => {
  it("asks for a name, never for a token, and calls only whoami before reading the board", async () => {
    const h = harness(LOCAL);
    await h.load();
    expect(h.text()).toContain("Choose the name your messages are posted under");
    expect(h.root.descendants().filter((e) => e.getAttribute("type") === "password")).toEqual([]);
    expect(h.text()).not.toContain("token");
    expect(h.doc.activeElement).toBe(h.root.byId("local-name"));
    h.type("local-name", "alice");
    await h.click("Continue");
    const calls = h.calls.map((c) => `${c.method} ${c.url}`);
    expect(calls[0]).toBe("GET /v1/whoami");
    // Then only reads of board main.
    expect(calls.slice(1).length).toBeGreaterThan(0);
    expect(calls.slice(1).every((c) => c.startsWith("GET /v1/boards/main/"))).toBe(true);
  });

  it("saves only a valid name, under its key, and nothing else", async () => {
    const h = harness(LOCAL);
    await h.load();
    for (const bad of ["", "Alice", "al ice", "a".repeat(65), "élan", "a/b"]) {
      h.type("local-name", bad);
      await h.click("Continue");
      expect(h.root.alerts()[0], bad).toContain("Choose a name of lowercase letters");
    }
    expect(h.local.writes).toEqual([]);
    h.type("local-name", "  alice.b_2-x  ");
    await h.click("Continue");
    expect(h.local.writes).toEqual([[LOCAL_NAME_KEY, "alice.b_2-x"]]);
    expect(h.session.writes).toEqual([]);
    const text = h.text();
    expect(text).toContain("local mode");
    expect(text).toContain("you: alice.b_2-x");
    expect(text).toContain("Change name");
    expect(text).not.toContain("Sign out");
  });

  it("uses the saved name on the next visit", async () => {
    const h = harness(LOCAL, { [LOCAL_NAME_KEY]: "bob" });
    await h.load();
    expect(h.text()).toContain("you: bob");
  });

  it("asks again when the saved name is not valid", async () => {
    const h = harness(LOCAL, { [LOCAL_NAME_KEY]: "<img src=x onerror=1>" });
    await h.load();
    expect(h.text()).toContain("Choose the name your messages are posted under");
  });

  it("changes the name from the shell, starting from the current one", async () => {
    const h = harness(LOCAL, { [LOCAL_NAME_KEY]: "bob" });
    await h.load();
    await h.click("Change name");
    expect(h.root.byId("local-name").value).toBe("bob");
    h.type("local-name", "carol");
    await h.click("Continue");
    expect(h.text()).toContain("you: carol");
    expect(h.calls.every((c) => c.method === "GET")).toBe(true);
  });

  it("reads local mode from an older server without the mode field", async () => {
    const { mode: _mode, ...legacy } = WHOAMI_LOCAL;
    const h = harness({ "GET /v1/whoami": { status: 200, body: legacy } });
    await h.load();
    expect(h.text()).toContain("Choose the name your messages are posted under");
  });
});
