// The boards screen of the instance credential: the list, the note about reading, and that it
// reads no board's content.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { ok } from "./board-fixtures";
import { BOARDS, BOARDS_URL, CREATE_URL, attributeValues, board, instanceRoutes, requests, rows, statuses } from "./boards-helpers";
import { harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function openScreen(routes = instanceRoutes()) {
  const h = harness(routes);
  await h.load();
  return h;
}

describe("the boards screen (instance credential)", () => {
  it("lists every board with its state and creation time, and says how to read one", async () => {
    const h = await openScreen();
    const listed = rows(h);
    expect(listed.length).toBe(3);
    expect(listed[0]).toMatch(/^mainactivecreated /);
    expect(listed[1]).toMatch(/^teamactivecreated /);
    expect(listed[2]).toMatch(/^oldarchivedcreated /);
    expect(h.text()).toContain(MESSAGES.boardsReadNote);
    expect(h.text()).toContain("whole server");
    // No row opens a board: the instance credential cannot read board content.
    expect(h.root.descendants().filter((e) => e.tagName === "button").map((b) => b.textContent)).not.toContain("Open");
  });

  it("calls only the board routes, never a board's content or its feed", async () => {
    const h = await openScreen();
    h.type("board-name", "ops");
    h.routes[CREATE_URL] = { status: 201, body: board("ops") };
    await h.click(MESSAGES.createBoard);
    expect(requests(h)).toEqual(["GET /v1/whoami", "GET /v1/session", BOARDS_URL, CREATE_URL]);
    expect(h.feed.requests).toEqual([]);
  });

  it("puts the focus on its heading, with no live status", async () => {
    const h = await openScreen();
    expect(h.doc.activeElement?.textContent).toBe("whole server");
    expect(h.root.descendants().some((e) => e.getAttribute("class") === "live-status")).toBe(false);
  });

  it("renders a board name with markup as inert text, in no attribute", async () => {
    const hostile = '<img src=x onerror="alert(1)">\u{202e}';
    const h = await openScreen(instanceRoutes([board("main"), board(hostile)]));
    expect(h.root.descendants().some((e) => e.tagName === "img")).toBe(false);
    expect(rows(h)[1]).toContain('<img src=x onerror="alert(1)">\\u{202e}');
    expect(attributeValues(h).some((v) => v.includes("onerror"))).toBe(false);
  });

  it("says when the list cannot be loaded, and Retry loads it again", async () => {
    const h = await openScreen(instanceRoutes(BOARDS, { [BOARDS_URL]: "unreachable" }));
    expect(h.root.alerts()).toContain(MESSAGES.unreachableRetry);
    h.routes[BOARDS_URL] = ok({ boards: BOARDS });
    await h.click("Retry");
    expect(rows(h).length).toBe(3);
    expect(h.root.alerts().filter((a) => a !== "")).toEqual([]);
  });

  it("says a 403 plainly and offers no retry", async () => {
    const h = await openScreen(instanceRoutes(BOARDS, { [BOARDS_URL]: { status: 403, body: { error: { code: "forbidden", message: "x" } } } }));
    expect(h.root.alerts()).toContain(MESSAGES.boardForbidden);
    expect(() => h.root.button("Retry")).toThrow();
  });

  it("adds a created board to the list and says so, emptying the field", async () => {
    const h = await openScreen();
    h.routes[CREATE_URL] = { status: 201, body: board("ops") };
    h.type("board-name", "  ops ");
    await h.click(MESSAGES.createBoard);
    expect(h.calls.at(-1)?.body).toBe('{"name":"ops"}');
    expect(rows(h).map((r) => r.replace(/(active|archived)created .*$/, ""))).toEqual(["main", "team", "old", "ops"]);
    expect(statuses(h)).toEqual([MESSAGES.boardCreated("ops")]);
    expect(MESSAGES.boardCreated("ops")).toBe("Board ops created.");
    expect(h.root.byId("board-name").value).toBe("");
  });

  it("never touches storage, the location or the history", async () => {
    const h = await openScreen();
    h.routes[CREATE_URL] = { status: 201, body: board("ops") };
    h.type("board-name", "ops");
    await h.click(MESSAGES.createBoard);
    expect(h.local.writes).toEqual([]);
    expect(h.session.writes).toEqual([]);
    expect(h.location.href).toBe("http://127.0.0.1:7979/");
    expect(h.history.pushState).not.toHaveBeenCalled();
    expect(h.history.replaceState).not.toHaveBeenCalled();
  });
});
