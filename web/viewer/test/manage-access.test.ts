// Who gets the Manage view (design decision 13, plan Task V6): a board admin in network mode
// gets members, invites and tokens; a member, a bridge and the instance credential get no Manage
// entry; local mode gets a note and calls nothing. Switching views keeps the board underneath.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { boardTokenRoutes, instanceRoutes, localBoardsRoutes, page } from "./boards-helpers";
import { adminRoutes, asked, manageButton, manageCalls, managing, section } from "./manage-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const pressed = (h: Awaited<ReturnType<typeof page>>, label: string) =>
  h.root.descendants().find((e) => e.tagName === "button" && e.textContent === label)?.getAttribute("aria-pressed");

describe("who sees Manage", () => {
  it("a board admin: the switch, and Manage shows members, invites and tokens", async () => {
    const h = await page(adminRoutes());
    expect(manageButton(h)).toBeDefined();
    expect(pressed(h, MESSAGES.viewConversation)).toBe("true");
    expect(manageCalls(h)).toEqual([]);
    await h.click(MESSAGES.viewManage);
    expect(pressed(h, MESSAGES.viewManage)).toBe("true");
    expect(pressed(h, MESSAGES.viewConversation)).toBe("false");
    for (const id of ["members-title", "invites-title", "tokens-title"]) expect(section(h, id)).toBeDefined();
    expect(manageCalls(h)).toEqual(["GET /v1/boards/team/tokens", "GET /v1/boards/team/members"]);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.manageTitle("team"));
    const nav = h.root.descendants().find((e) => e.tagName === "nav" && e.getAttribute("class") === "view-switch");
    expect(nav?.getAttribute("aria-label")).toBe(MESSAGES.viewSwitchLabel);
  });

  it.each(["member", "bridge"] as const)("a %s: no Manage entry and no manage request", async (role) => {
    const h = await page(boardTokenRoutes("team", role));
    expect(manageButton(h)).toBeUndefined();
    expect(h.root.descendants().some((e) => e.getAttribute("class") === "view-switch")).toBe(false);
    expect(manageCalls(h)).toEqual([]);
  });

  it("the instance credential: no Manage entry and no manage request", async () => {
    const h = await page(instanceRoutes());
    expect(manageButton(h)).toBeUndefined();
    expect(manageCalls(h)).toEqual([]);
  });

  it("local mode: Manage shows only the note and calls nothing", async () => {
    const h = await page(localBoardsRoutes(), { [LOCAL_NAME_KEY]: "bob" });
    const before = h.calls.length;
    await h.click(MESSAGES.viewManage);
    expect(asked(h, before)).toEqual([]);
    expect(h.text()).toContain(MESSAGES.manageLocalNote);
    expect(h.root.descendants().some((e) => ["members-title", "invites-title", "tokens-title"].includes(e.id))).toBe(false);
    expect(h.root.descendants().some((e) => e.id === "invite-kind")).toBe(false);
    expect(MESSAGES.manageLocalNote).toContain("stigmerd admin enable-auth");
  });
});

describe("switching views", () => {
  it("shows one view at a time and keeps the board's live updates running under Manage", async () => {
    const h = await managing();
    expect(h.root.descendants().some((e) => (e.getAttribute("class") ?? "").startsWith("panes"))).toBe(false);
    // The board's wait is still open while Manage shows.
    expect(h.feed.open.length).toBe(1);
    await h.click(MESSAGES.viewConversation);
    expect(h.root.descendants().some((e) => (e.getAttribute("class") ?? "").startsWith("panes"))).toBe(true);
    expect(h.root.descendants().some((e) => e.getAttribute("class") === "manage-screen")).toBe(false);
    expect(h.feed.open.length).toBe(1);
  });

  it("reads the lists again each time Manage opens", async () => {
    const h = await managing();
    await h.click(MESSAGES.viewConversation);
    const before = h.calls.length;
    await h.click(MESSAGES.viewManage);
    expect(manageCalls(h).length).toBe(4);
    expect(asked(h, before).filter((r) => r.includes("/members") || r.includes("/tokens")).length).toBe(2);
  });
});
