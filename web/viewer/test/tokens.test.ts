// The Tokens list: what each row shows (never a secret), Revoke behind a confirmation for active
// tokens only, the request it sends, and revoking your own token, which ends this page's session
// when it was the one the page signed in with.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { tokenState } from "../src/manage";
import { ok } from "./board-fixtures";
import { refusal } from "./boards-helpers";
import { CSRF, isSecret } from "./fixtures";
import type { Harness } from "./harness";
import { TOKENS, TOKENS_URL, adminRoutes, asked, confirmation, managing, notices, revokeUrl, rowNamed, rowsOf, section } from "./manage-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const ANN = TOKENS[0]!.id;
const AGENT = TOKENS[1]!.id;
const revokes = (h: Harness) => asked(h).filter((r) => r.startsWith("DELETE /v1/boards/team/tokens/"));
const confirmButton = (h: Harness) => confirmation(h)!.descendants().find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("danger"))!;
const revokeButtons = (h: Harness) => section(h, "tokens-title").descendants().filter((e) => e.tagName === "button" && e.textContent === MESSAGES.revokeToken);

async function askRevoke(h: Harness, name: string, nth = 0): Promise<void> {
  rowNamed(h, "tokens-title", name, nth).button(MESSAGES.revokeToken).click();
  await h.settle();
}

describe("the tokens list", () => {
  it("shows whose each token is, you, role, id, state, expiry and last use", async () => {
    const h = await managing();
    expect(rowsOf(h, "tokens-title").length).toBe(TOKENS.length);
    const ann = rowNamed(h, "tokens-title", "ann").textContent;
    for (const part of [MESSAGES.you, "admin", ANN, MESSAGES.tokenActive, MESSAGES.tokenExpires, MESSAGES.lastUsed]) expect(ann).toContain(part);
    const agent = rowNamed(h, "tokens-title", "agent-x").textContent;
    expect(agent).toContain(MESSAGES.neverUsed);
    expect(agent).not.toContain(MESSAGES.you);
    expect(rowNamed(h, "tokens-title", "agent-x", 1).textContent).toContain(MESSAGES.tokenRevoked);
    expect(rowNamed(h, "tokens-title", "intake").textContent).toContain(MESSAGES.tokenExpired);
    // The state is worded, and its data attribute is the page's own word, not the server's.
    const states = section(h, "tokens-title").descendants().filter((e) => (e.getAttribute("class") ?? "").includes("token-state"));
    expect(states.map((e) => e.getAttribute("data-state"))).toEqual(["active", "active", "revoked", "expired"]);
  });

  it("offers Revoke for active tokens only", async () => {
    const h = await managing();
    expect(revokeButtons(h).length).toBe(2);
    expect(rowNamed(h, "tokens-title", "agent-x", 1).descendants().some((e) => e.tagName === "button")).toBe(false);
    expect(rowNamed(h, "tokens-title", "intake").descendants().some((e) => e.tagName === "button")).toBe(false);
  });

  it("states: revoked before expired, expired at the expiry", () => {
    const t = { ...TOKENS[0]!, expires_at_ms: 100 };
    expect(tokenState(t, 99)).toBe("active");
    expect(tokenState(t, 100)).toBe("expired");
    expect(tokenState({ ...t, revoked: true }, 99)).toBe("revoked");
    expect(tokenState({ ...t, revoked: true }, 200)).toBe("revoked");
  });

  it("says so when there are none, and shows a 403 plainly", async () => {
    const h = await managing(adminRoutes({ [TOKENS_URL]: ok({ tokens: [] }) }));
    expect(section(h, "tokens-title").textContent).toContain(MESSAGES.tokensEmpty);
    const f = await managing(adminRoutes({ [TOKENS_URL]: refusal(403, "forbidden") }));
    expect(section(f, "tokens-title").alerts()).toEqual([MESSAGES.manageForbidden]);
  });

  it("Refresh reads both lists again and keeps the rows shown meanwhile", async () => {
    const h = await managing();
    const before = h.calls.length;
    await h.click(MESSAGES.refresh);
    expect(asked(h, before).sort()).toEqual(["GET /v1/boards/team/members", TOKENS_URL]);
    expect(rowsOf(h, "tokens-title").length).toBe(TOKENS.length);
  });

  it("a failed refresh keeps the rows and says so", async () => {
    const h = await managing();
    h.routes[TOKENS_URL] = "unreachable";
    await h.click(MESSAGES.refresh);
    expect(rowsOf(h, "tokens-title").length).toBe(TOKENS.length);
    expect(section(h, "tokens-title").alerts()).toEqual([MESSAGES.unreachable]);
  });
});

describe("revoking a token", () => {
  it("asks first, with Cancel focused, and sends nothing until confirmed", async () => {
    const h = await managing();
    await askRevoke(h, "agent-x");
    expect(h.root.byId("confirm-title").textContent).toBe(MESSAGES.revokeTitle("agent-x", AGENT));
    expect(h.root.byId("confirm-desc").textContent).toBe(MESSAGES.revokeEffect);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.cancel);
    confirmation(h)!.dispatch("keydown", { key: "Escape" });
    expect(confirmation(h)).toBeUndefined();
    expect(revokes(h)).toEqual([]);
  });

  it("sends one DELETE with the request token, then reads the tokens again", async () => {
    const h = await managing(adminRoutes({ [revokeUrl(AGENT)]: { status: 204 } }));
    await askRevoke(h, "agent-x");
    const before = h.calls.length;
    confirmButton(h).click();
    await h.settle();
    expect(asked(h, before)).toEqual([revokeUrl(AGENT), TOKENS_URL]);
    const call = h.calls.find((c) => `${c.method} ${c.url}` === revokeUrl(AGENT))!;
    expect(isSecret(call.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(call.headers["x-stigmer-as"]).toBeUndefined();
    expect(notices(h)).toEqual([MESSAGES.tokenRevokedDone(AGENT)]);
    expect(h.doc.activeElement?.id).toBe("tokens-title");
  });

  it.each([
    [403, "forbidden", MESSAGES.manageForbidden],
    [404, "not_found", MESSAGES.tokenGone],
  ] as const)("a %s keeps the panel open with the reason", async (status, code, text) => {
    const h = await managing(adminRoutes({ [revokeUrl(AGENT)]: refusal(status, code) }));
    await askRevoke(h, "agent-x");
    confirmButton(h).click();
    await h.settle();
    expect(confirmation(h)!.alerts()).toEqual([text]);
  });

  it("your own token: the confirmation warns; if it was this page's, the page signs out saying so", async () => {
    const h = await managing(adminRoutes({ [revokeUrl(ANN)]: { status: 204 } }));
    await askRevoke(h, "ann");
    expect(h.root.byId("confirm-desc").textContent).toBe(MESSAGES.revokeOwnEffect);
    // The server ended this page's session with the token.
    h.routes["GET /v1/session"] = refusal(401, "unauthorized");
    confirmButton(h).click();
    await h.settle();
    expect(asked(h).slice(-2)).toEqual([revokeUrl(ANN), "GET /v1/session"]);
    expect(h.root.byId("token")).toBeDefined();
    expect(h.root.alerts()).toEqual([MESSAGES.ownTokenSignedOut]);
    expect(h.feed.open).toEqual([]);
  });

  it("your own token: when a 401 from elsewhere got there first, the notice is still the specific one", async () => {
    const h = await managing(adminRoutes({ [revokeUrl(ANN)]: { status: 204 } }));
    await askRevoke(h, "ann");
    h.routes["GET /v1/session"] = refusal(401, "unauthorized");
    confirmButton(h).click();
    // The board's wait wakes with a 401 before the page asks about its session.
    h.feed.fail(refusal(401, "unauthorized"));
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.ownTokenSignedOut]);
  });

  it("your own token: when the session still holds, the page stays and reads the tokens again", async () => {
    const h = await managing(adminRoutes({ [revokeUrl(ANN)]: { status: 204 } }));
    await askRevoke(h, "ann");
    const before = h.calls.length;
    confirmButton(h).click();
    await h.settle();
    expect(asked(h, before)).toEqual([revokeUrl(ANN), "GET /v1/session", TOKENS_URL]);
    expect(section(h, "tokens-title")).toBeDefined();
    expect(notices(h)).toEqual([MESSAGES.tokenRevokedDone(ANN)]);
    // A later generic 401 has the generic words again.
    h.routes["GET /v1/boards/team"] = refusal(401, "unauthorized");
    await expect(h.store.api.board("team")).rejects.toMatchObject({ status: 401 });
    await h.settle();
    expect(h.root.alerts()).toEqual([MESSAGES.sessionEnded]);
  });
});
