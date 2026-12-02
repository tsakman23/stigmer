// Members, invites and tokens for the tests: a board admin's page over a server with members and
// tokens, and the pieces of the Manage view the tests look at.

import { MESSAGES } from "../src/messages";
import { ok } from "./board-fixtures";
import { boardTokenRoutes, page } from "./boards-helpers";
import type { FakeElement } from "./fake-dom";
import type { Harness, Routes } from "./harness";

export * from "./manage-fixtures";
import { MEMBERS, MEMBERS_URL, TOKENS, TOKENS_URL } from "./manage-fixtures";

/** A board admin (ann) of board team, with `MEMBERS` and `TOKENS` on the server. */
export function adminRoutes(extra: Routes = {}): Routes {
  return boardTokenRoutes("team", "admin", { [MEMBERS_URL]: ok({ members: MEMBERS }), [TOKENS_URL]: ok({ tokens: TOKENS }), ...extra });
}

/** The page of `routes`, with the Manage view open. */
export async function managing(routes: Routes = adminRoutes()): Promise<Harness> {
  const h = await page(routes);
  await h.click(MESSAGES.viewManage);
  return h;
}

/** The Manage switch button, if the page has one. */
export const manageButton = (h: Harness): FakeElement | undefined =>
  h.root.descendants().find((e) => e.tagName === "button" && e.textContent === MESSAGES.viewManage);

/** The section with heading id `id` ("members-title", "tokens-title", "invites-title"). */
export function section(h: Harness, id: string): FakeElement {
  const found = h.root.descendants().find((e) => e.tagName === "section" && e.getAttribute("aria-labelledby") === id);
  if (found === undefined) throw new Error("no section " + id);
  return found;
}

/** The rows of a list section, as elements. */
export const rowsOf = (h: Harness, id: string): FakeElement[] =>
  section(h, id).descendants().filter((e) => e.getAttribute("class") === "manage-row");

/** The row of a list section whose name is `name` (the nth such, for tokens). */
export function rowNamed(h: Harness, id: string, name: string, nth = 0): FakeElement {
  const found = rowsOf(h, id).filter((r) => r.descendants().some((e) => e.getAttribute("class") === "manage-name" && e.textContent === name))[nth];
  if (found === undefined) throw new Error(`no row ${name}`);
  return found;
}

/** The button with `label` inside `el`. */
export const buttonIn = (el: FakeElement, label: string): FakeElement => el.button(label);

/** The heading that labels `panel` (the open confirmation by default). */
export const confirmTitle = (h: Harness, panel?: FakeElement): FakeElement => h.root.byId((panel ?? confirmation(h))!.getAttribute("aria-labelledby")!);
/** The text that describes `panel` (the open confirmation by default). */
export const confirmDesc = (h: Harness, panel?: FakeElement): FakeElement => h.root.byId((panel ?? confirmation(h))!.getAttribute("aria-describedby")!);

/** The open confirmation, if any. */
export const confirmation = (h: Harness): FakeElement | undefined => h.root.descendants().find((e) => e.getAttribute("role") === "alertdialog");

/** The polite notices' text. */
export const notices = (h: Harness): string[] =>
  h.root
    .descendants()
    .filter((e) => e.getAttribute("role") === "status" && (e.getAttribute("class") ?? "") === "notice")
    .map((e) => e.textContent);

/** Every method and URL the page asked for after `since`. */
export const asked = (h: Harness, since = 0): string[] => h.calls.slice(since).map((c) => `${c.method} ${c.url}`);

/** The requests to the members, invites and tokens routes. */
export const manageCalls = (h: Harness): string[] => asked(h).filter((r) => /\/(members|invites|tokens)(\/|$)/.test(r));
