// Invite someone: the request the form sends, the server's limits checked first, and the secret
// shown once: only in its read-only box's value, never in text, an attribute, the title, storage,
// the console, a URL or the announcement, and gone after Done, another invite, leaving Manage,
// signing out or the session ending.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { INVITE_MAX_MINUTES } from "../src/manage";
import { refusal } from "./boards-helpers";
import { CSRF, isSecret } from "./fixtures";
import { held, leaks, type Harness } from "./harness";
import { INVITE_SECRET, INVITE_URL, adminRoutes, managing, notices, section } from "./manage-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const CREATED = { status: 201, body: { invite: INVITE_SECRET, expires_at_ms: 1_900_000_000_000 } };
const invites = (h: Harness) => h.calls.filter((c) => `${c.method} ${c.url}` === INVITE_URL);
const box = (h: Harness) => h.root.descendants().find((e) => e.id === "new-invite");
const options = (h: Harness, id: string) => h.root.byId(id).descendants().filter((e) => e.tagName === "option").map((e) => e.getAttribute("value"));

/** Sets a select's value and tells the page, as a browser does when the person picks. */
function pick(h: Harness, id: string, value: string): void {
  const el = h.root.byId(id);
  el.value = value;
  el.dispatch("change");
}

async function create(h: Harness): Promise<void> {
  await h.click(MESSAGES.createInvite);
}

describe("the invite form", () => {
  it("offers the kinds and the roles the server takes together, and the default minutes", async () => {
    const h = await managing();
    expect(options(h, "invite-kind")).toEqual(["human", "agent", "bridge"]);
    expect(options(h, "invite-role")).toEqual(["member", "admin"]);
    expect(h.root.byId("invite-minutes").value).toBe("60");
    expect(h.root.byId("invite-minutes").getAttribute("max")).toBe(String(INVITE_MAX_MINUTES));
    pick(h, "invite-kind", "bridge");
    expect(options(h, "invite-role")).toEqual(["bridge"]);
    expect(h.root.byId("invite-role").value).toBe("bridge");
    pick(h, "invite-kind", "agent");
    expect(options(h, "invite-role")).toEqual(["member", "admin"]);
    // Every control has a label tied to it, and a hint.
    for (const id of ["invite-kind", "invite-role", "invite-minutes"]) {
      expect(h.root.descendants().some((e) => e.tagName === "label" && e.getAttribute("for") === id)).toBe(true);
      expect(h.root.byId(id).getAttribute("aria-describedby")).toBe(`${id}-hint`);
    }
    expect(section(h, "invites-title").textContent).toContain(MESSAGES.invitesNote);
  });

  it("sends exactly the kind, role and minutes chosen, with the request token", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    pick(h, "invite-kind", "agent");
    pick(h, "invite-role", "admin");
    h.type("invite-minutes", " 1440 ");
    await create(h);
    expect(invites(h).length).toBe(1);
    const call = invites(h)[0]!;
    expect(JSON.parse(call.body!)).toEqual({ kind: "agent", role: "admin", expires_in_minutes: 1440 });
    expect(isSecret(call.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(call.headers["x-stigmer-as"]).toBeUndefined();
  });

  it.each(["", "0", "10081", "1.5", "-3", "abc", "60m"])("refuses %j minutes before sending", async (typed) => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    h.type("invite-minutes", typed);
    await create(h);
    expect(invites(h)).toEqual([]);
    expect(section(h, "invites-title").alerts()).toContain(MESSAGES.inviteMinutesInvalid(INVITE_MAX_MINUTES));
    expect(h.doc.activeElement?.id).toBe("invite-minutes");
  });

  it.each([
    [refusal(403, "forbidden"), MESSAGES.manageForbidden],
    [refusal(400, "invalid_input", "kind bridge and role bridge go together: use both or neither"), MESSAGES.inviteCreateRefused("kind bridge and role bridge go together: use both or neither")],
    [refusal(409, "board_archived"), MESSAGES.inviteArchived],
    [refusal(409, "conflict"), MESSAGES.manageLocalMode],
    ["unreachable", MESSAGES.unreachable],
  ] as const)("shows a refusal plainly (%#)", async (reply, text) => {
    const h = await managing(adminRoutes({ [INVITE_URL]: reply }));
    await create(h);
    expect(section(h, "invites-title").alerts()).toEqual([text]);
    expect(box(h)).toBeUndefined();
  });

  it("disables Create invite while the request is out", async () => {
    const wait = held();
    const h = await managing(adminRoutes({ [INVITE_URL]: wait }));
    await create(h);
    expect(h.root.button(MESSAGES.creatingInvite).disabled).toBe(true);
    h.root.button(MESSAGES.creatingInvite).click();
    wait.release(CREATED);
    await h.settle();
    expect(invites(h).length).toBe(1);
    expect(h.root.button(MESSAGES.createInvite).disabled).toBe(false);
  });
});

describe("the new invite", () => {
  it("is shown once, only in the read-only box's value, with its expiry and how to join", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    const shown = box(h)!;
    expect(isSecret(shown.value, INVITE_SECRET)).toBe(true);
    expect(shown.readOnly).toBe(true);
    expect(leaks(h, INVITE_SECRET, shown)).toEqual([]);
    expect(h.doc.activeElement).toBe(shown);
    const text = section(h, "invites-title").textContent;
    expect(text).toContain(MESSAGES.inviteOnce);
    expect(text).toContain(MESSAGES.inviteHowToJoin);
    expect(text).toContain(MESSAGES.inviteFor(MESSAGES.kindHuman, "member"));
    // Announced politely, without the secret.
    expect(notices(h)).toEqual([MESSAGES.inviteCreated]);
  });

  it("Copy writes the secret to the clipboard and says Copied", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    await h.click(MESSAGES.copy);
    expect(h.copied.length).toBe(1);
    expect(isSecret(h.copied[0], INVITE_SECRET)).toBe(true);
    expect(section(h, "invites-title").textContent).toContain(MESSAGES.copied);
  });

  it("without a clipboard, Copy selects the text and says how to copy it", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    h.copy.mockImplementation(async () => {
      throw new Error("no clipboard");
    });
    await create(h);
    await h.click(MESSAGES.copy);
    expect(box(h)!.selected).toBe(true);
    expect(h.doc.activeElement).toBe(box(h));
    expect(section(h, "invites-title").alerts()).toContain(MESSAGES.inviteCopyFailed);
    expect(leaks(h, INVITE_SECRET, box(h)!)).toEqual([]);
  });

  it("is gone after Done, and the focus goes back to Create invite", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    const shown = box(h)!;
    await h.click(MESSAGES.inviteDone);
    expect(box(h)).toBeUndefined();
    expect(shown.value).toBe("");
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.createInvite);
    expect(notices(h)).toEqual([""]);
  });

  it("is gone once another is asked for, before the answer", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    const first = box(h)!;
    const wait = held();
    h.routes[INVITE_URL] = wait;
    await create(h);
    expect(box(h)).toBeUndefined();
    expect(first.value).toBe("");
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
    wait.release(refusal(403, "forbidden"));
    await h.settle();
  });

  it("is gone after leaving Manage", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    await h.click(MESSAGES.viewConversation);
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
    await h.click(MESSAGES.viewManage);
    expect(box(h)).toBeUndefined();
  });

  it("is gone after signing out", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED, "DELETE /v1/session": { status: 204 } }));
    await create(h);
    await h.click("Sign out");
    expect(h.root.byId("token")).toBeDefined();
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
  });

  it("is gone when the session ends under the page (a 401)", async () => {
    const h = await managing(adminRoutes({ [INVITE_URL]: CREATED }));
    await create(h);
    h.feed.fail(refusal(401, "unauthorized"));
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.sessionEnded]);
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
  });

  it("is never put on the page when Manage was left while the request was out", async () => {
    const wait = held();
    const h = await managing(adminRoutes({ [INVITE_URL]: wait }));
    await create(h);
    await h.click(MESSAGES.viewConversation);
    wait.release(CREATED);
    await h.settle();
    expect(leaks(h, INVITE_SECRET)).toEqual([]);
    expect(notices(h)).not.toContain(MESSAGES.inviteCreated);
  });
});
