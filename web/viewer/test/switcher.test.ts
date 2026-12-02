// Local mode's board switcher: the list, switching boards (one live feed at a time, unread counts
// and drafts dropped), creating a board, and an archived board read-only.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { boardRoutes, ok } from "./board-fixtures";
import {
  BOARDS,
  BOARDS_URL,
  CREATE_URL,
  board,
  chooseBoard,
  localBoardsRoutes,
  openSwitcher,
  requests,
  statuses,
  switcherChoices,
  switcherToggle,
} from "./boards-helpers";
import { composerAlert, fill } from "./compose-helpers";
import { harness, held } from "./harness";
import { badges, burstEnds, items, pane } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const SAVED = { [LOCAL_NAME_KEY]: "bob" };

async function local(routes = localBoardsRoutes()) {
  const h = harness(routes, SAVED);
  h.feed.push({ channel: "research/tls" });
  await h.load();
  return h;
}

const toggle = switcherToggle;
const choices = switcherChoices;
const choose = chooseBoard;

/** Feed requests for `board`: their URLs. */
const feedCalls = (h: Awaited<ReturnType<typeof local>>, name: string) => h.calls.filter((c) => c.url.startsWith(`/v1/boards/${name}/events`));

describe("the local board switcher", () => {
  it("names the open board and reads the list only when opened", async () => {
    const h = await local();
    expect(toggle(h).textContent).toBe("Board: main");
    expect(toggle(h).getAttribute("aria-expanded")).toBe("false");
    expect(requests(h)).not.toContain(BOARDS_URL);
    await openSwitcher(h);
    expect(toggle(h).getAttribute("aria-expanded")).toBe("true");
    expect(toggle(h).getAttribute("aria-controls")).toBe("board-menu");
    expect(requests(h).filter((r) => r === BOARDS_URL).length).toBe(1);
    expect(choices(h).map((c) => c.textContent)).toEqual(["main current", "team", "old archived"]);
    expect(choices(h)[0]?.getAttribute("aria-current")).toBe("true");
    expect(choices(h)[1]?.getAttribute("aria-current")).toBeNull();
  });

  it("closes on Escape and gives the focus back to its button", async () => {
    const h = await local();
    await openSwitcher(h);
    const panel = h.root.byId("board-menu");
    expect(panel.dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(true);
    expect(toggle(h).getAttribute("aria-expanded")).toBe("false");
    expect(() => h.root.byId("board-menu")).toThrow();
    expect(h.doc.activeElement).toBe(toggle(h));
  });

  it("switching stops the old board's feed before the new one starts: one wait in flight", async () => {
    const h = await local();
    expect(h.feed.open.length).toBe(1);
    const mainWait = h.feed.open[0]!;
    await openSwitcher(h);
    const before = h.calls.length;
    await choose(h, "team");
    expect(mainWait.aborted).toBe(true);
    expect(h.feed.open.length).toBe(1);
    expect(requests(h, before)).toEqual([
      "GET /v1/boards/team/events?from_now=true&timeout_s=0",
      "GET /v1/boards/team/channel-list",
      "GET /v1/boards/team",
      "GET /v1/boards/team/events?after=ev_1&timeout_s=0",
      "GET /v1/boards/team/events?after=ev_1&timeout_s=25",
    ]);
    expect(toggle(h).textContent).toBe("Board: team");
    expect(h.doc.activeElement).toBe(toggle(h));
    // The old board's feed is never asked again.
    const mainCount = feedCalls(h, "main").length;
    h.feed.push({ channel: "x" });
    await h.settle();
    h.timers.advance(60_000);
    await h.settle();
    expect(feedCalls(h, "main").length).toBe(mainCount);
    expect(h.feed.open.length).toBe(1);
  });

  it("drops unread counts and drafts on a switch", async () => {
    const h = await local();
    h.feed.push({ channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    fill(h, "compose-text", "half a thought");
    await openSwitcher(h);
    await choose(h, "team");
    await openSwitcher(h);
    await choose(h, "main");
    expect(badges(h)).toEqual([]);
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(h.root.byId("compose-text").value).toBe("");
  });

  it("choosing the open board only closes the panel", async () => {
    const h = await local();
    await openSwitcher(h);
    const before = h.calls.length;
    await choose(h, "main");
    expect(requests(h, before)).toEqual([]);
    expect(toggle(h).getAttribute("aria-expanded")).toBe("false");
  });

  it("opens an archived board read-only: the composer is disabled with the reason", async () => {
    const h = await local();
    await openSwitcher(h);
    await choose(h, "old");
    expect(toggle(h).textContent).toBe("Board: old archived");
    h.root.button(MESSAGES.newThread).click();
    await h.settle();
    expect(composerAlert(h)).toBe(MESSAGES.archived);
  });

  it("creates a board from the panel and opens it", async () => {
    const h = await local(localBoardsRoutes(BOARDS, { [CREATE_URL]: { status: 201, body: board("ops") }, "GET /v1/boards/ops": ok(board("ops")), "GET /v1/boards/ops/channel-list": ok({ channels: [] }) }));
    await openSwitcher(h);
    await h.click(MESSAGES.newBoard);
    expect(h.doc.activeElement).toBe(h.root.byId("board-name"));
    h.type("board-name", "ops");
    await h.enter("board-name");
    expect(h.calls.find((c) => c.method === "POST")?.body).toBe('{"name":"ops"}');
    expect(h.calls.find((c) => c.method === "POST")?.headers["x-stigmer-as"]).toBeUndefined();
    expect(toggle(h).textContent).toBe("Board: ops");
    expect(statuses(h)).toEqual([MESSAGES.boardCreated("ops")]);
    expect(feedCalls(h, "ops").length).toBeGreaterThan(0);
    expect(h.store.localBoard).toBe("ops");
  });

  it("keeps a refused name in the panel", async () => {
    const h = await local(localBoardsRoutes(BOARDS, { [CREATE_URL]: { status: 409, body: { error: { code: "conflict", message: "board already exists" } } } }));
    await openSwitcher(h);
    await h.click(MESSAGES.newBoard);
    h.type("board-name", "team");
    await h.click(MESSAGES.createBoard);
    expect(h.root.byId("board-name-error").textContent).toBe(MESSAGES.boardExists);
    expect(h.root.byId("board-name").value).toBe("team");
    expect(toggle(h).textContent).toBe("Board: main");
  });

  it("keeps the chosen board in memory only: no storage beyond the name, no location or history change", async () => {
    const h = await local();
    await openSwitcher(h);
    await choose(h, "team");
    expect(h.local.writes).toEqual([]);
    expect(h.session.writes).toEqual([]);
    expect(h.location.href).toBe("http://127.0.0.1:7979/");
    expect(h.history.pushState).not.toHaveBeenCalled();
    // Changing name keeps the board open.
    await h.click("Change name");
    h.type("local-name", "carol");
    await h.click("Continue");
    expect(toggle(h).textContent).toBe("Board: team");
  });

  it("says when the list cannot be read, with Retry", async () => {
    const h = await local(localBoardsRoutes(BOARDS, { [BOARDS_URL]: "unreachable" }));
    await openSwitcher(h);
    expect(h.root.alerts()).toContain(MESSAGES.unreachableRetry);
    h.routes[BOARDS_URL] = ok({ boards: BOARDS });
    await h.click("Retry");
    expect(choices(h).length).toBe(3);
  });

  it("ignores a list that answers after the panel was closed and opened again", async () => {
    const first = held();
    const h = await local(localBoardsRoutes(BOARDS, { [BOARDS_URL]: first }));
    await openSwitcher(h);
    h.routes[BOARDS_URL] = ok({ boards: BOARDS });
    await openSwitcher(h);
    await openSwitcher(h);
    expect(choices(h).length).toBe(3);
    // The first, stale answer: a list with only main. It must not replace the fresh one.
    first.release(ok({ boards: [board("main")] }));
    await h.settle();
    expect(choices(h).map((c) => c.textContent)).toEqual(["main current", "team", "old archived"]);
  });

  it("ignores a failure that answers after the panel was closed and opened again", async () => {
    const first = held();
    const h = await local(localBoardsRoutes(BOARDS, { [BOARDS_URL]: first }));
    await openSwitcher(h);
    h.routes[BOARDS_URL] = ok({ boards: BOARDS });
    await openSwitcher(h);
    await openSwitcher(h);
    first.release("unreachable");
    await h.settle();
    expect(choices(h).length).toBe(3);
    expect(h.root.alerts().filter((a) => a !== "")).toEqual([]);
  });

  it("shows no switcher in network mode", async () => {
    const h = harness(boardRoutes({ "GET /v1/boards/main": ok(board("main")) }));
    await h.load();
    expect(h.root.descendants().some((e) => (e.getAttribute("class") ?? "").includes("switcher"))).toBe(false);
  });
});
