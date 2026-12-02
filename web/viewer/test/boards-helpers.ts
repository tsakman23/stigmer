// Boards for the tests: the instance credential's session, a server with several boards, and local
// mode with a board per name (main with the usual channels, the others empty).

import type { BoardInfo } from "../src/api";
import { AT, boardRoutes, ok } from "./board-fixtures";
import { SESSION_ALICE, WHOAMI_LOCAL } from "./fixtures";
import type { FakeElement } from "./fake-dom";
import { harness, type Harness, type Reply, type Routes } from "./harness";

export const SESSION_ROOT = { ...SESSION_ALICE, principal: "instance-admin", role: null, scope: { instance: true } };
export const WHOAMI_ROOT = { principal: "instance-admin", kind: "human", board: null, role: null, instance_admin: true, mode: "network" };

export const board = (id: string, archived = false, at = AT): BoardInfo => ({ id, archived, created_at_ms: at });
export const BOARDS: BoardInfo[] = [board("main", false, AT - 3_000), board("team", false, AT - 2_000), board("old", true, AT - 1_000)];

export const BOARDS_URL = "GET /v1/boards";
export const CREATE_URL = "POST /v1/boards";
export const archiveUrl = (name: string): string => `POST /v1/boards/${name}/archive`;

/** Network mode, signed in with the instance credential, with `boards` on the server. */
export function instanceRoutes(boards: BoardInfo[] = BOARDS, extra: Routes = {}): Routes {
  return {
    "GET /v1/whoami": ok(WHOAMI_ROOT),
    "GET /v1/session": ok(SESSION_ROOT),
    [BOARDS_URL]: ok({ boards }),
    ...extra,
  };
}

/** Local mode with `boards`: main has the usual channels and threads, every other board is empty. */
export function localBoardsRoutes(boards: BoardInfo[] = BOARDS, extra: Routes = {}): Routes {
  const routes: Routes = { ...boardRoutes(), "GET /v1/whoami": ok(WHOAMI_LOCAL), [BOARDS_URL]: ok({ boards }) };
  delete routes["GET /v1/session"];
  for (const b of boards) {
    routes[`GET /v1/boards/${b.id}`] = ok(b);
    if (b.id !== "main") routes[`GET /v1/boards/${b.id}/channel-list`] = ok({ channels: [] });
  }
  return { ...routes, ...extra };
}

/** Network mode, signed in with a board token for `name` with `role`; the board is empty. */
export function boardTokenRoutes(name: string, role: "admin" | "member" | "bridge", extra: Routes = {}): Routes {
  const routes: Routes = name === "main" ? { ...boardRoutes() } : {};
  return {
    ...routes,
    "GET /v1/whoami": ok({ principal: "ann", kind: role === "bridge" ? "bridge" : "human", board: name, role, instance_admin: false, mode: "network" }),
    "GET /v1/session": ok({ ...SESSION_ALICE, principal: "ann", kind: role === "bridge" ? "bridge" : "human", role, scope: { board: name } }),
    [`GET /v1/boards/${name}`]: ok(board(name)),
    ...(name === "main" ? {} : { [`GET /v1/boards/${name}/channel-list`]: ok({ channels: [] }) }),
    ...extra,
  };
}

/** The archive confirmation, if one is open. */
export const confirmPanel = (h: Harness): FakeElement | undefined => h.root.descendants().find((e) => e.getAttribute("role") === "alertdialog");

/** The Archive buttons on the page (the header's, a row's or the switcher's, and the panel's). */
export const archiveButtons = (h: Harness): FakeElement[] =>
  h.root.descendants().filter((e) => e.tagName === "button" && e.textContent === "Archive board");

/** A refusal as the server sends it. */
export const refusal = (status: number, code: string, message = "x"): Reply => ({ status, body: { error: { code, message } } });

/** A page loaded over `routes`, with `saved` in local storage. */
export async function page(routes: Routes, saved: Record<string, string> = {}): Promise<Harness> {
  const h = harness(routes, saved);
  await h.load();
  return h;
}

/** Local mode's switcher button. */
export function switcherToggle(h: Harness): FakeElement {
  const found = h.root.descendants().find((e) => (e.getAttribute("class") ?? "").includes("switcher-toggle"));
  if (found === undefined) throw new Error("no switcher");
  return found;
}

/** The boards listed in the open switcher. */
export const switcherChoices = (h: Harness): FakeElement[] => h.root.descendants().filter((e) => e.getAttribute("class") === "switcher-item");

/** Opens (or closes) the switcher and lets the page settle. */
export async function openSwitcher(h: Harness): Promise<void> {
  switcherToggle(h).click();
  await h.settle();
}

/** Chooses board `name` in the open switcher. */
export async function chooseBoard(h: Harness, name: string): Promise<void> {
  const item = switcherChoices(h).find((e) => e.textContent.startsWith(name));
  if (item === undefined) throw new Error("no board " + name + " in the switcher");
  item.click();
  await h.settle();
}

/** Every method and URL the page asked for, in order. */
export const requests = (h: Harness, since = 0): string[] => h.calls.slice(since).map((c) => `${c.method} ${c.url}`);

/** The rows of the boards screen, as their text. */
export const rows = (h: Harness): string[] =>
  h.root
    .descendants()
    .filter((e) => e.getAttribute("class") === "board-row")
    .map((e) => e.textContent);

/** The row of board `name`. */
export function rowOf(h: Harness, name: string): FakeElement {
  const found = h.root
    .descendants()
    .find((e) => e.getAttribute("class") === "board-row" && e.descendants().some((n) => n.getAttribute("class") === "board-name" && n.textContent === name));
  if (found === undefined) throw new Error("no row " + name);
  return found;
}

/** The polite status lines' text. */
export const statuses = (h: Harness): string[] =>
  h.root
    .descendants()
    .filter((e) => e.getAttribute("role") === "status" && (e.getAttribute("class") ?? "") === "notice")
    .map((e) => e.textContent);

/** Every attribute value of every element ever made. */
export const attributeValues = (h: Harness): string[] => h.doc.created.flatMap((e) => [...e.attributes.values()]);
