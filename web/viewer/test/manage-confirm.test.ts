// The Manage view's confirmations together: at most one open across members and tokens, each
// with its own ids, and Refresh waiting while one is open so a redraw cannot take it away.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { refusal } from "./boards-helpers";
import type { FakeElement } from "./fake-dom";
import { held, type Harness } from "./harness";
import { TOKENS, adminRoutes, asked, confirmTitle, managing, removeUrl, revokeUrl, rowNamed } from "./manage-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const AGENT = TOKENS[1]!.id;
const dialogs = (h: Harness): FakeElement[] => h.root.descendants().filter((e) => e.getAttribute("role") === "alertdialog");
const dangerIn = (panel: FakeElement) => panel.descendants().find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("danger"))!;

async function askRemove(h: Harness, name: string): Promise<void> {
  rowNamed(h, "members-title", name).button(MESSAGES.removeMember).click();
  await h.settle();
}
async function askRevoke(h: Harness, name: string): Promise<void> {
  rowNamed(h, "tokens-title", name).button(MESSAGES.revokeToken).click();
  await h.settle();
}

/** The ids on the page that more than one element has. */
const duplicateIds = (h: Harness): string[] => {
  const ids = h.root.descendants().map((e) => e.id).filter((id) => id !== "");
  return ids.filter((id, i) => ids.indexOf(id) !== i);
};

describe("confirmations across members and tokens", () => {
  it("opening one closes the other, and each is labelled by its own title", async () => {
    const h = await managing();
    await askRemove(h, "agent-x");
    const first = dialogs(h)[0]!;
    const firstTitle = confirmTitle(h, first);
    expect(firstTitle.textContent).toBe(MESSAGES.removeTitle("agent-x"));
    await askRevoke(h, "agent-x");
    expect(dialogs(h).length).toBe(1);
    expect(rowNamed(h, "members-title", "agent-x").button(MESSAGES.removeMember).disabled).toBe(false);
    const second = dialogs(h)[0]!;
    expect(second).not.toBe(first);
    expect(confirmTitle(h, second).textContent).toBe(MESSAGES.revokeTitle("agent-x", AGENT));
    expect(second.descendants()).toContain(confirmTitle(h, second));
    expect(second.getAttribute("aria-labelledby")).not.toBe(first.getAttribute("aria-labelledby"));
    expect(duplicateIds(h)).toEqual([]);
    await askRemove(h, "intake");
    expect(dialogs(h).length).toBe(1);
    expect(confirmTitle(h).textContent).toBe(MESSAGES.removeTitle("intake"));
    expect(duplicateIds(h)).toEqual([]);
  });

  it("a confirmation whose request is out stays, and no other opens meanwhile", async () => {
    const wait = held();
    const h = await managing(adminRoutes({ [removeUrl("agent-x")]: wait }));
    await askRemove(h, "agent-x");
    const panel = dialogs(h)[0]!;
    dangerIn(panel).click();
    await h.settle();
    await askRevoke(h, "agent-x");
    expect(dialogs(h)).toEqual([panel]);
    wait.release(refusal(403, "forbidden"));
    await h.settle();
    expect(h.root.contains(panel)).toBe(true);
    expect(panel.alerts()).toEqual([MESSAGES.manageForbidden]);
  });
});

describe("Refresh and an open confirmation", () => {
  it("is disabled while one is open, so the rows and the panel stay; enabled again once it closes", async () => {
    const h = await managing(adminRoutes({ [revokeUrl(AGENT)]: refusal(404, "not_found") }));
    await askRevoke(h, "agent-x");
    const panel = dialogs(h)[0]!;
    const before = h.calls.length;
    expect(h.root.button(MESSAGES.refresh).disabled).toBe(true);
    h.root.button(MESSAGES.refresh).click();
    await h.settle();
    expect(asked(h, before)).toEqual([]);
    dangerIn(panel).click();
    await h.settle();
    // The refusal lands in the panel on the page, not in a detached copy.
    expect(h.root.contains(panel)).toBe(true);
    expect(panel.alerts()).toEqual([MESSAGES.tokenGone]);
    await h.click(MESSAGES.cancel);
    expect(dialogs(h)).toEqual([]);
    expect(h.root.button(MESSAGES.refresh).disabled).toBe(false);
  });

  it("after a success the panel closes before the lists are read again", async () => {
    const h = await managing(adminRoutes({ [removeUrl("agent-x")]: { status: 204 } }));
    await askRemove(h, "agent-x");
    dangerIn(dialogs(h)[0]!).click();
    await h.settle();
    expect(dialogs(h)).toEqual([]);
    expect(h.root.button(MESSAGES.refresh).disabled).toBe(false);
    expect(h.doc.activeElement?.id).toBe("members-title");
  });
});
