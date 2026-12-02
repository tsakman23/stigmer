// Posting with live updates and in local mode: own posts never count as unread, a posted
// message shows once however the live refresh lands, the author header only in local mode, and
// what the person typed stays inert text that leaks nowhere.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { THREAD, mid, ok, threadUrl } from "./board-fixtures";
import { SESSION_ALICE, TOKEN } from "./fixtures";
import { harness, leaks } from "./harness";
import { FakePosts, composeRoutes, composerStatus, fill, localRoutes, openFirstThread, openLabels, savedName } from "./compose-helpers";
import { badges, burstEnds, items, messages, pane } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/** TAGS of src/dom.ts: nothing else may ever be made. */
const ALLOWED = new Set("div span p h1 h2 h3 h4 ul ol li button input textarea select option label strong em code pre small section nav header footer main aside".split(" "));

describe("own posts", () => {
  it("are not unread in network mode (the session's principal)", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts()));
    h.feed.push({ actor: "alice", channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
    h.feed.push({ actor: "agent-z", channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
  });

  it("are not unread in local mode (the saved name), and post under that name", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(localRoutes(posts), savedName("bob"));
    h.feed.push({ actor: "bob", channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
    h.feed.push({ actor: "alice", channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
    fill(h, "compose-text", "from bob");
    await h.click("Send");
    const call = posts.requests[0]!;
    expect(call.headers["x-stigmer-as"]).toBe("bob");
    expect(call.headers["x-stigmer-csrf"]).toBeUndefined();
    expect(posts.made[0]?.author).toBe("bob");
    expect(h.local.writes).toEqual([]);
  });

  it("never send X-Stigmer-As in network mode", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    fill(h, "compose-text", "x");
    await h.click("Send");
    await h.click(MESSAGES.newThread);
    fill(h, "compose-text", "y");
    await h.click("Send");
    expect(posts.requests).toHaveLength(2);
    for (const c of posts.requests) expect(c.headers["x-stigmer-as"]).toBeUndefined();
  });
});

describe("a posted message", () => {
  it("shows once when its own live event arrives, with no reload of the thread", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    const before = messages(h).length;
    fill(h, "compose-text", "mine");
    await h.click("Send");
    const mine = posts.made[0]!;
    h.routes[threadUrl(mid(1))] = ok({ ...THREAD, replies: [...THREAD.replies, mine] });
    const since = h.calls.length;
    h.feed.push({ actor: "alice", message_id: mine.id, thread_id: mid(1), channel: "research/tls", seq: mine.seq });
    await burstEnds(h);
    expect(messages(h).length).toBe(before + 1);
    expect(h.calls.slice(since).filter((c) => c.url.includes("/threads/"))).toEqual([]);
    expect(badges(h)).toEqual([]);
  });

  it("shows once when a live reload of the thread lands with it and another reply", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    const before = messages(h).length;
    fill(h, "compose-text", "mine");
    await h.click("Send");
    const mine = posts.made[0]!;
    const other = { ...mine, id: mid(900), author: "agent-c", text: "theirs", seq: mine.seq + 1 };
    h.routes[threadUrl(mid(1))] = ok({ ...THREAD, replies: [...THREAD.replies, mine, other] });
    h.feed.push({ actor: "agent-c", message_id: other.id, thread_id: mid(1), channel: "research/tls" });
    await burstEnds(h);
    const texts = messages(h).map((m) => m.textContent);
    expect(texts.length).toBe(before + 2);
    expect(texts.filter((t) => t.includes("mine"))).toHaveLength(1);
  });

  it("from the person renders as inert text: markup, a script and bidi controls", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    const hostile = '<script>window.__pwned=1</script><img src=x onerror="window.__pwned=1"> \u{202e}evil';
    fill(h, "compose-text", hostile);
    openLabels(h);
    fill(h, "compose-label", "x=<b>bold</b>\u{200b}");
    await h.click("Send");
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    const shown = messages(h).at(-1)!;
    expect(shown.textContent).toContain('<script>window.__pwned=1</script><img src=x onerror="window.__pwned=1"> \\u{202e}evil');
    expect(shown.textContent).toContain("x=<b>bold</b>\\u{200b}");
    for (const el of h.doc.created) expect(ALLOWED.has(el.tagName), el.tagName).toBe(true);
    for (const el of h.doc.created) for (const [name] of el.attributes) expect(name.startsWith("on"), name).toBe(false);
  });

  it("never puts the token anywhere it could leak", async () => {
    const posts = new FakePosts();
    const routes = composeRoutes(posts, {
      "GET /v1/whoami": { status: 401, body: { error: { code: "unauthorized", message: "x" } } },
      "POST /v1/session": ok(SESSION_ALICE),
    });
    delete routes["GET /v1/session"];
    const h = harness(routes);
    await h.load();
    const field = h.root.byId("token");
    h.type("token", TOKEN);
    await h.click("Sign in");
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    fill(h, "compose-text", "hello");
    await h.click("Send");
    await h.click(MESSAGES.newThread);
    fill(h, "compose-text", "again");
    await h.click("Send");
    expect(posts.made).toHaveLength(2);
    expect(leaks(h, TOKEN, field)).toEqual([]);
    for (const c of posts.requests) expect(c.body?.includes(TOKEN)).toBe(false);
  });
});
