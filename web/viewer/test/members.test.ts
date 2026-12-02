// The Members list: what each row shows (names as inert text), Remove behind a confirmation that
// says what the server does, the request it sends, what follows, and each refusal.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { ok } from "./board-fixtures";
import { refusal } from "./boards-helpers";
import { CSRF, isSecret } from "./fixtures";
import { held, type Harness } from "./harness";
import {
  MARKUP,
  MEMBERS,
  MEMBERS_URL,
  TOKENS_URL,
  adminRoutes,
  asked,
  confirmation,
  confirmDesc,
  confirmTitle,
  managing,
  notices,
  removeUrl,
  rowNamed,
  rowsOf,
  section,
} from "./manage-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const removes = (h: Harness) => asked(h).filter((r) => r.startsWith("DELETE /v1/boards/team/members/"));
/** The confirmation's own Remove button, whatever it says now. */
const confirmButton = (h: Harness) => confirmation(h)!.descendants().find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("danger"))!;
const panelAlerts = (h: Harness) => confirmation(h)!.descendants().filter((e) => e.getAttribute("role") === "alert").map((e) => e.textContent);

async function askRemove(h: Harness, name: string): Promise<void> {
  rowNamed(h, "members-title", name).button(MESSAGES.removeMember).click();
  await h.settle();
}

describe("the members list", () => {
  it("shows each member's name, you, role, kind and last seen", async () => {
    const h = await managing();
    const rows = rowsOf(h, "members-title");
    expect(rows.length).toBe(MEMBERS.length);
    const ann = rowNamed(h, "members-title", "ann").textContent;
    expect(ann).toContain(MESSAGES.you);
    expect(ann).toContain("admin");
    expect(ann).toContain("human");
    expect(ann).toContain(MESSAGES.lastSeen);
    const agent = rowNamed(h, "members-title", "agent-x").textContent;
    expect(agent).not.toContain(MESSAGES.you);
    expect(agent).toContain("agent");
    expect(agent).toContain(MESSAGES.neverSeen);
    expect(rowNamed(h, "members-title", "intake").textContent).toContain("bridge");
  });

  it("shows a name full of markup as plain text, in a text node, never in an attribute", async () => {
    const h = await managing();
    const row = rowNamed(h, "members-title", MARKUP);
    expect(row.descendants().some((e) => e.tagName === "img")).toBe(false);
    expect(h.doc.created.some((e) => e.tagName === "img")).toBe(false);
    expect(h.doc.created.some((e) => [...e.attributes.values()].some((v) => v.includes("onerror")))).toBe(false);
  });

  it("escapes characters that would hide or reorder a name", async () => {
    const h = await managing(adminRoutes({ [MEMBERS_URL]: ok({ members: [{ ...MEMBERS[1], name: "a\u{202e}b" }] }) }));
    expect(section(h, "members-title").textContent).toContain("a\\u{202e}b");
  });

  it("says so when you are the only member, and when there are none", async () => {
    const h = await managing(adminRoutes({ [MEMBERS_URL]: ok({ members: [MEMBERS[0]] }) }));
    expect(section(h, "members-title").textContent).toContain(MESSAGES.membersOnlyYou);
    const e = await managing(adminRoutes({ [MEMBERS_URL]: ok({ members: [] }) }));
    expect(section(e, "members-title").textContent).toContain(MESSAGES.membersEmpty);
  });

  it("shows a 403 plainly, with no Retry", async () => {
    const h = await managing(adminRoutes({ [MEMBERS_URL]: refusal(403, "forbidden") }));
    expect(section(h, "members-title").alerts()).toEqual([MESSAGES.manageForbidden]);
    expect(section(h, "members-title").descendants().some((e) => e.textContent === MESSAGES.retry && e.tagName === "button")).toBe(false);
  });

  it("shows a failed read with Retry, which reads again", async () => {
    const h = await managing(adminRoutes({ [MEMBERS_URL]: { status: 500 } }));
    expect(section(h, "members-title").alerts()).toEqual([MESSAGES.membersFailed]);
    h.routes[MEMBERS_URL] = ok({ members: MEMBERS });
    section(h, "members-title").button(MESSAGES.retry).click();
    await h.settle();
    expect(rowsOf(h, "members-title").length).toBe(MEMBERS.length);
  });

  it("a local server's 409 says the server is in local mode", async () => {
    const h = await managing(adminRoutes({ [MEMBERS_URL]: refusal(409, "conflict") }));
    expect(section(h, "members-title").alerts()).toEqual([MESSAGES.manageLocalMode]);
  });
});

describe("removing a member", () => {
  it("asks first: an inline alertdialog with Cancel focused, sending nothing", async () => {
    const h = await managing();
    await askRemove(h, "agent-x");
    const panel = confirmation(h)!;
    expect(panel.tagName).toBe("section");
    expect(confirmTitle(h, panel).tagName).toBe("h2");
    expect(panel.descendants()).toContain(confirmTitle(h, panel));
    expect(panel.descendants()).toContain(confirmDesc(h, panel));
    expect(confirmTitle(h).textContent).toBe(MESSAGES.removeTitle("agent-x"));
    expect(confirmDesc(h).textContent).toBe(MESSAGES.removeEffect);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.cancel);
    expect(h.root.descendants().some((e) => e.tagName === "dialog")).toBe(false);
    expect(removes(h)).toEqual([]);
  });

  it("Escape and Cancel close it, send nothing and give the focus back; a click elsewhere does not", async () => {
    const h = await managing();
    await askRemove(h, "agent-x");
    h.doc.dispatch("click");
    h.doc.dispatch("pointerdown");
    expect(confirmation(h)).toBeDefined();
    expect(confirmation(h)!.dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(true);
    expect(confirmation(h)).toBeUndefined();
    expect(h.doc.activeElement).toBe(rowNamed(h, "members-title", "agent-x").button(MESSAGES.removeMember));
    await askRemove(h, "agent-x");
    await h.click(MESSAGES.cancel);
    expect(confirmation(h)).toBeUndefined();
    expect(removes(h)).toEqual([]);
  });

  it("sends one DELETE with the request token once confirmed, then reads both lists again", async () => {
    const h = await managing(adminRoutes({ [removeUrl("agent-x")]: { status: 204 } }));
    await askRemove(h, "agent-x");
    const before = h.calls.length;
    confirmButton(h).click();
    await h.settle();
    expect(removes(h)).toEqual([removeUrl("agent-x")]);
    const call = h.calls.find((c) => `${c.method} ${c.url}` === removeUrl("agent-x"))!;
    expect(isSecret(call.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(call.headers["x-stigmer-as"]).toBeUndefined();
    expect(asked(h, before).sort()).toEqual([MEMBERS_URL, TOKENS_URL, removeUrl("agent-x")].sort());
    expect(confirmation(h)).toBeUndefined();
    expect(notices(h)).toEqual([MESSAGES.memberRemoved("agent-x")]);
    expect(h.doc.activeElement?.id).toBe("members-title");
  });

  it("disables both buttons while the request is out, and Escape does nothing then", async () => {
    const wait = held();
    const h = await managing(adminRoutes({ [removeUrl("agent-x")]: wait }));
    await askRemove(h, "agent-x");
    confirmButton(h).click();
    await h.settle();
    expect(confirmButton(h).disabled).toBe(true);
    expect(confirmButton(h).textContent).toBe(MESSAGES.removing);
    expect(confirmation(h)!.button(MESSAGES.cancel).disabled).toBe(true);
    confirmation(h)!.dispatch("keydown", { key: "Escape" });
    confirmButton(h).click();
    expect(confirmation(h)).toBeDefined();
    wait.release({ status: 204 });
    await h.settle();
    expect(removes(h).length).toBe(1);
  });

  it.each([
    [403, "forbidden", MESSAGES.manageForbidden],
    [404, "not_found", MESSAGES.memberGone],
    [409, "conflict", MESSAGES.manageLocalMode],
    [500, "internal", MESSAGES.actionFailed],
  ] as const)("a %s keeps the panel open with the reason", async (status, code, text) => {
    const h = await managing(adminRoutes({ [removeUrl("agent-x")]: refusal(status, code) }));
    await askRemove(h, "agent-x");
    confirmButton(h).click();
    await h.settle();
    expect(panelAlerts(h)).toEqual([text]);
    expect(confirmButton(h).disabled).toBe(false);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.cancel);
  });

  it("removing yourself says you will be signed out, and then signs out saying why", async () => {
    const h = await managing(adminRoutes({ [removeUrl("ann")]: { status: 204 } }));
    await askRemove(h, "ann");
    expect(confirmTitle(h).textContent).toBe(MESSAGES.removeSelfTitle);
    expect(confirmDesc(h).textContent).toBe(MESSAGES.removeSelfEffect);
    confirmButton(h).click();
    await h.settle();
    expect(h.root.byId("token")).toBeDefined();
    expect(h.root.alerts()).toEqual([MESSAGES.removedSelfSignedOut("team")]);
    // The board's wait was stopped with the page.
    expect(h.feed.open).toEqual([]);
    // A 401 still on its way does not replace the notice.
    h.routes["GET /v1/boards/team"] = refusal(401, "unauthorized");
    await expect(h.store.api.board("team")).rejects.toMatchObject({ status: 401 });
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.removedSelfSignedOut("team")]);
  });

  it("one confirmation at a time", async () => {
    const h = await managing();
    await askRemove(h, "agent-x");
    await askRemove(h, "intake");
    expect(h.root.descendants().filter((e) => e.getAttribute("role") === "alertdialog").length).toBe(1);
    expect(confirmTitle(h).textContent).toBe(MESSAGES.removeTitle("intake"));
  });
});

describe("the remove words", () => {
  it("say what the server does, and escape names", () => {
    expect(MESSAGES.removeEffect).toContain("revoked");
    expect(MESSAGES.removeSelfEffect).toContain("signed out");
    expect(MESSAGES.removeTitle("a\u{202e}b")).toBe("Remove a\\u{202e}b from board?");
    expect(MESSAGES.memberRemoved("a\u{202e}b")).toBe("a\\u{202e}b was removed from the board. Their tokens were revoked.");
    expect(MESSAGES.revokeTitle("a\u{202e}b", "c\u{200b}d")).toBe("Revoke token c\\u{200b}d of a\\u{202e}b?");
    expect(MESSAGES.tokenRevokedDone("c\u{200b}d")).toBe("Token c\\u{200b}d revoked.");
  });
});
