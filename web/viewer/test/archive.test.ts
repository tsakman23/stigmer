// Archiving a board: the typed confirmation, what it sends, and what follows in each mode.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { ok } from "./board-fixtures";
import {
  archiveButtons,
  archiveUrl,
  board,
  boardTokenRoutes,
  chooseBoard,
  confirmPanel,
  instanceRoutes,
  localBoardsRoutes,
  openSwitcher,
  page,
  refusal,
  requests,
  rowOf,
  statuses,
  switcherToggle,
} from "./boards-helpers";
import { composerAlert, fill } from "./compose-helpers";
import { CSRF, isSecret } from "./fixtures";
import { held, type Harness, type Reply } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** Opens the confirmation from the page's first Archive button. */
async function ask(h: Harness): Promise<void> {
  archiveButtons(h)[0]!.click();
  await h.settle();
}

/** The confirmation's own Archive button. */
const confirmButton = (h: Harness) => confirmPanel(h)!.descendants().find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("danger"))!;
const archives = (h: Harness, name = "team") => requests(h).filter((r) => r === archiveUrl(name));

describe("the archive confirmation", () => {
  it("is an inline alertdialog, labelled and described, with Cancel focused and Archive disabled", async () => {
    const h = await page(instanceRoutes());
    await ask(h);
    const panel = confirmPanel(h)!;
    expect(panel.tagName).toBe("section");
    expect(panel.getAttribute("aria-labelledby")).toBe("archive-title");
    expect(panel.getAttribute("aria-describedby")).toBe("archive-desc");
    expect(h.root.byId("archive-title").textContent).toBe("Archive board team?");
    expect(h.root.byId("archive-desc").textContent).toBe(MESSAGES.archiveEffectInstance);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.cancel);
    expect(confirmButton(h).disabled).toBe(true);
    expect(h.root.descendants().some((e) => e.tagName === "dialog")).toBe(false);
    expect(archives(h)).toEqual([]);
  });

  it("enables Archive only for the exact name, case and spaces included", async () => {
    const h = await page(instanceRoutes());
    await ask(h);
    for (const wrong of ["", "Team", "TEAM", "team ", " team", "tea", "teams"]) {
      fill(h, "archive-confirm-name", wrong);
      expect(confirmButton(h).disabled, JSON.stringify(wrong)).toBe(true);
      confirmButton(h).click();
      await h.enter("archive-confirm-name");
    }
    expect(archives(h)).toEqual([]);
    fill(h, "archive-confirm-name", "team");
    expect(confirmButton(h).disabled).toBe(false);
  });

  it("sends one archive request, with the request token, once confirmed", async () => {
    const h = await page(instanceRoutes(undefined, { [archiveUrl("team")]: ok(board("team", true)) }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    expect(archives(h).length).toBe(1);
    const call = h.calls.find((c) => `${c.method} ${c.url}` === archiveUrl("team"))!;
    expect(isSecret(call.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(call.body).toBeNull();
  });

  it("cancels on Escape and on Cancel, sending nothing and giving the focus back", async () => {
    const h = await page(instanceRoutes());
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    expect(confirmPanel(h)!.dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(true);
    expect(confirmPanel(h)).toBeUndefined();
    expect(h.doc.activeElement).toBe(archiveButtons(h)[0]);
    await ask(h);
    await h.click(MESSAGES.cancel);
    expect(confirmPanel(h)).toBeUndefined();
    expect(h.doc.activeElement).toBe(archiveButtons(h)[0]);
    expect(archives(h)).toEqual([]);
  });

  it("disables everything while the request is out, and Escape does not close it", async () => {
    const wait = held();
    const h = await page(instanceRoutes(undefined, { [archiveUrl("team")]: wait }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    confirmButton(h).click();
    await h.settle();
    expect(confirmButton(h).disabled).toBe(true);
    expect(confirmButton(h).textContent).toBe(MESSAGES.archiving);
    expect(h.root.button(MESSAGES.cancel).disabled).toBe(true);
    expect(h.root.byId("archive-confirm-name").disabled).toBe(true);
    confirmPanel(h)!.dispatch("keydown", { key: "Escape" });
    expect(confirmPanel(h)).toBeDefined();
    wait.release(ok(board("team", true)));
    await h.settle();
    expect(confirmPanel(h)).toBeUndefined();
  });

  it.each([
    [refusal(403, "forbidden"), MESSAGES.archiveForbidden],
    [refusal(404, "not_found"), MESSAGES.boardNotFound],
    [refusal(409, "conflict", "the main board cannot be archived"), MESSAGES.mainProtected],
    ["unreachable" as const, MESSAGES.unreachable],
    [refusal(500, "internal"), MESSAGES.archiveFailed],
  ])("keeps the panel open with the reason: %j", async (reply, words) => {
    const h = await page(instanceRoutes(undefined, { [archiveUrl("team")]: reply }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    confirmButton(h).click();
    await h.settle();
    expect(confirmPanel(h)).toBeDefined();
    expect(confirmPanel(h)!.descendants().filter((e) => e.getAttribute("role") === "alert").map((e) => e.textContent)).toEqual([words]);
    expect(confirmButton(h).disabled).toBe(false);
    expect(h.root.byId("archive-confirm-name").value).toBe("team");
  });
});

describe("after an archive", () => {
  it("the instance screen shows the board archived, with no Archive, and says so", async () => {
    const h = await page(instanceRoutes(undefined, { [archiveUrl("team")]: ok(board("team", true)) }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    expect(rowOf(h, "team").textContent).toMatch(/^teamarchived/);
    expect(archiveButtons(h)).toEqual([]);
    expect(statuses(h)).toEqual(["Board team archived."]);
    expect(h.doc.activeElement?.id).toBe("boards-title");
  });

  it("local mode keeps the board open, read-only, its switcher marked archived", async () => {
    const h = await page(localBoardsRoutes(undefined, { [archiveUrl("team")]: ok(board("team", true)) }), { [LOCAL_NAME_KEY]: "bob" });
    await openSwitcher(h);
    await chooseBoard(h, "team");
    await openSwitcher(h);
    await ask(h);
    expect(h.root.byId("archive-desc").textContent).toBe(MESSAGES.archiveEffectLocal);
    fill(h, "archive-confirm-name", "team");
    const before = h.calls.length;
    await h.enter("archive-confirm-name");
    expect(requests(h, before)).toEqual([archiveUrl("team")]);
    expect(h.calls.at(-1)?.headers["x-stigmer-as"]).toBeUndefined();
    expect(switcherToggle(h).textContent).toBe("Board: team archived");
    expect(statuses(h)).toEqual(["Board team archived."]);
    h.root.button(MESSAGES.newThread).click();
    await h.settle();
    expect(composerAlert(h)).toBe(MESSAGES.archived);
  });

  it("a board admin archiving their own board is signed out with the specific notice, and the board is torn down", async () => {
    const h = await page(boardTokenRoutes("team", "admin", { [archiveUrl("team")]: ok(board("team", true)) }));
    expect(h.feed.open.length).toBe(1);
    const wait = h.feed.open[0]!;
    await ask(h);
    expect(h.root.byId("archive-desc").textContent).toBe(MESSAGES.archiveEffectOwn);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    expect(h.root.byId("token")).toBeDefined();
    expect(h.root.alerts()).toEqual([MESSAGES.archivedSignedOut("team")]);
    expect(h.text()).not.toContain(MESSAGES.sessionEnded);
    expect(wait.aborted).toBe(true);
    expect(h.feed.open).toEqual([]);
    // Nothing more is asked of the server: no feed, no reloads, no session check.
    const before = h.calls.length;
    h.feed.push({ channel: "x" });
    h.timers.advance(120_000);
    await h.settle();
    expect(requests(h, before)).toEqual([]);
  });

  it("keeps the specific notice when the server's 401 on the feed arrives first", async () => {
    const h = await page(boardTokenRoutes("team", "admin", { [archiveUrl("team")]: ok(board("team", true)) }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    const answer = held();
    h.routes[archiveUrl("team")] = answer;
    confirmButton(h).click();
    await h.settle();
    h.feed.fail(refusal(401, "unauthorized"));
    await h.settle();
    answer.release(ok(board("team", true)));
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.archivedSignedOut("team")]);
  });

  it("a later 401 does not replace the specific notice", async () => {
    const h = await page(boardTokenRoutes("team", "admin", { [archiveUrl("team")]: ok(board("team", true)) }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    h.routes["GET /v1/boards"] = refusal(401, "unauthorized");
    await expect(h.store.api.boards()).rejects.toMatchObject({ status: 401 });
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.archivedSignedOut("team")]);
  });
});

describe("a board admin's refused archive", () => {
  it("shows the 403 in the panel and stays signed in", async () => {
    const h = await page(boardTokenRoutes("team", "admin", { [archiveUrl("team")]: refusal(403, "forbidden") }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    expect(confirmPanel(h)!.descendants().filter((e) => e.getAttribute("role") === "alert").map((e) => e.textContent)).toEqual([MESSAGES.archiveForbidden]);
    expect(h.text()).toContain("board team");
    expect(h.feed.open.length).toBe(1);
  });
});

describe("a board admin's archive of a board gone missing", () => {
  it("shows the 404 in the panel and stays signed in", async () => {
    const h = await page(boardTokenRoutes("team", "admin", { [archiveUrl("team")]: refusal(404, "not_found") }));
    await ask(h);
    fill(h, "archive-confirm-name", "team");
    await h.enter("archive-confirm-name");
    expect(confirmPanel(h)!.descendants().filter((e) => e.getAttribute("role") === "alert").map((e) => e.textContent)).toEqual([MESSAGES.boardNotFound]);
    expect(h.root.byId("archive-confirm-name").value).toBe("team");
    expect(h.feed.open.length).toBe(1);
  });
});

describe("the archive words", () => {
  it("are exact for each case", () => {
    expect(MESSAGES.archivedSignedOut("team")).toBe(
      "Board team was archived. Its member and bridge tokens were revoked, and nobody can sign in to an archived board on this page, so you are signed out.",
    );
    expect(MESSAGES.archiveEffectLocal).toBe("Nobody can post to it any more. You can still read it. This cannot be undone.");
    expect(MESSAGES.archiveTitle("a\u{202e}b")).toBe("Archive board a\\u{202e}b?");
  });
});
