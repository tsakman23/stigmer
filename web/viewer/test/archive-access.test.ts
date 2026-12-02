// Who sees which board controls (design decision 13): a board admin, member and bridge, the
// instance credential, and local mode.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { archiveButtons, boardTokenRoutes, chooseBoard, instanceRoutes, localBoardsRoutes, openSwitcher, page, rowOf } from "./boards-helpers";
import type { Harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const hasSwitcher = (h: Harness) => h.root.descendants().some((e) => (e.getAttribute("class") ?? "").includes("switcher"));
const hasCreate = (h: Harness) => h.root.descendants().some((e) => e.id === "board-name");
const notes = (h: Harness) => h.root.descendants().filter((e) => (e.getAttribute("class") ?? "") === "hint protected").map((e) => e.textContent);

describe("who sees which board controls", () => {
  it("a board admin: Archive for their own board, no switcher, no create", async () => {
    const h = await page(boardTokenRoutes("team", "admin"));
    expect(archiveButtons(h).length).toBe(1);
    expect(hasSwitcher(h)).toBe(false);
    expect(hasCreate(h)).toBe(false);
    expect(notes(h)).toEqual([]);
  });

  it("a board admin of main: no Archive, and no standing note in the header", async () => {
    const h = await page(boardTokenRoutes("main", "admin"));
    expect(archiveButtons(h)).toEqual([]);
    expect(h.root.descendants().some((e) => e.tagName === "button" && e.textContent === MESSAGES.archiveBoard)).toBe(false);
    expect(notes(h)).toEqual([]);
    expect(h.text()).not.toContain(MESSAGES.mainProtected);
  });

  it.each(["member", "bridge"] as const)("a %s: no Archive, no note, no switcher, no create", async (role) => {
    const h = await page(boardTokenRoutes("team", role));
    expect(archiveButtons(h)).toEqual([]);
    expect(notes(h)).toEqual([]);
    expect(hasSwitcher(h)).toBe(false);
    expect(hasCreate(h)).toBe(false);
  });

  it("the instance credential: create, and Archive on each active board but main", async () => {
    const h = await page(instanceRoutes());
    expect(hasCreate(h)).toBe(true);
    expect(hasSwitcher(h)).toBe(false);
    expect(archiveButtons(h).length).toBe(1);
    expect(rowOf(h, "team").descendants().some((e) => e.textContent === "Archive board" && e.tagName === "button")).toBe(true);
    expect(rowOf(h, "main").textContent).toContain(MESSAGES.mainProtected);
    expect(rowOf(h, "main").descendants().some((e) => e.tagName === "button")).toBe(false);
    expect(rowOf(h, "old").descendants().some((e) => e.tagName === "button")).toBe(false);
  });

  it("local mode: the switcher, with New board, and Archive only for an active board other than main", async () => {
    const h = await page(localBoardsRoutes(), { [LOCAL_NAME_KEY]: "bob" });
    expect(hasSwitcher(h)).toBe(true);
    await openSwitcher(h);
    expect(h.root.button(MESSAGES.newBoard)).toBeDefined();
    expect(archiveButtons(h)).toEqual([]);
    expect(notes(h)).toEqual([MESSAGES.mainProtected]);
    await chooseBoard(h, "team");
    await openSwitcher(h);
    expect(archiveButtons(h).length).toBe(1);
    expect(notes(h)).toEqual([]);
    await chooseBoard(h, "old");
    await openSwitcher(h);
    expect(archiveButtons(h)).toEqual([]);
    expect(notes(h)).toEqual([]);
  });
});
