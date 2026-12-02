// The composer when things go wrong: no crypto.randomUUID (or no crypto at all), a post the
// server never answers, sending to one thread while another stalls, a failure that happens
// while the person is elsewhere, and a session that ends under the drafts.

import { afterEach, describe, expect, it, vi } from "vitest";

import { POST_TIMEOUT_MS, Drafts, keyForSend, randomKey, type Target } from "../src/compose";
import { MESSAGES } from "../src/messages";
import { message, mid, ok, threadUrl } from "./board-fixtures";
import { SESSION_ALICE, TOKEN } from "./fixtures";
import { held, type Harness } from "./harness";
import {
  FakePosts,
  KEY_FORMAT,
  POST_URL,
  chipTexts,
  composeRoutes,
  composerAlert,
  composerStatus,
  fill,
  openFirstThread,
  openLabels,
  press,
  sendButton,
} from "./compose-helpers";
import { items, messages, pane } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const realCrypto = globalThis.crypto;
const SECOND = { root: message({ id: mid(2), thread_id: mid(2), text: "second thread", seq: 6 }), replies: [] };
const routes = (posts: FakePosts) => composeRoutes(posts, { [threadUrl(mid(2))]: ok(SECOND) });
const openThread = async (h: Harness, i: number) => {
  items(pane(h, "Threads"))[i]!.click();
  await h.settle();
};
const posts = (h: Harness) => h.calls.filter((c) => c.method === "POST" && c.url.endsWith("/messages"));

describe("idempotency keys without crypto.randomUUID", () => {
  const paths: [string, Partial<Crypto> | undefined, RegExp][] = [
    ["randomUUID", realCrypto, /^[0-9a-f-]{36}$/],
    ["getRandomValues", { getRandomValues: realCrypto.getRandomValues.bind(realCrypto) }, /^[0-9a-f]{32}$/],
    ["no crypto at all", undefined, /^k-[0-9a-z]+-[0-9a-z]+-[0-9a-z]+$/],
  ];
  for (const [name, crypto, shape] of paths) {
    it(`makes valid keys, stable for a retry and new after an edit: ${name}`, () => {
      const keys = new Set(Array.from({ length: 50 }, () => randomKey({ crypto })));
      expect(keys.size).toBe(50);
      for (const k of keys) {
        expect(k).toMatch(KEY_FORMAT);
        expect(k).toMatch(shape);
      }
      const t: Target = { kind: "reply", thread: "msg_1" };
      const d = new Drafts().get(t);
      d.text = "a";
      const first = keyForSend(t, d, () => randomKey({ crypto }));
      expect(keyForSend(t, d, () => randomKey({ crypto }))).toBe(first);
      d.text = "b";
      expect(keyForSend(t, d, () => randomKey({ crypto }))).not.toBe(first);
    });
  }

  it("posts from a page without crypto.randomUUID, with a 32-hex key", async () => {
    vi.stubGlobal("crypto", { getRandomValues: realCrypto.getRandomValues.bind(realCrypto) });
    const p = new FakePosts();
    const h = await openFirstThread(routes(p));
    fill(h, "compose-text", "no uuid here");
    await h.click("Send");
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    expect(p.keys[0]).toMatch(/^[0-9a-f]{32}$/);
  });

  it("posts from a page without any crypto", async () => {
    vi.stubGlobal("crypto", undefined);
    const p = new FakePosts();
    const h = await openFirstThread(routes(p));
    fill(h, "compose-text", "no crypto here");
    await h.click("Send");
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    expect(p.keys[0]).toMatch(KEY_FORMAT);
  });

  it("says so plainly, and stays usable, when no key can be made", async () => {
    vi.stubGlobal("crypto", { randomUUID: () => { throw new Error("no"); } });
    const p = new FakePosts();
    const h = await openFirstThread(routes(p));
    fill(h, "compose-text", "kept");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postKeyFailed);
    expect(p.requests).toHaveLength(0);
    expect(sendButton(h).disabled).toBe(false);
    expect(h.root.byId("compose-text").value).toBe("kept");
  });
});

describe("a post the server does not answer", () => {
  it("times out with the plain message, keeps the draft, and the retry with the same key is replayed", async () => {
    const p = new FakePosts();
    const h = await openFirstThread(routes(p));
    const before = messages(h).length;
    const hold = held();
    h.routes[POST_URL] = hold;
    fill(h, "compose-text", "did it land?");
    openLabels(h);
    fill(h, "compose-label", "k=v");
    await press(h, "compose-label");
    await h.click("Send");
    expect(sendButton(h).textContent).toBe(MESSAGES.sending);
    // The server did take it; only the answer never comes.
    await p.route(posts(h)[0]!);
    h.timers.advance(POST_TIMEOUT_MS - 1);
    await h.settle();
    expect(sendButton(h).textContent).toBe(MESSAGES.sending);
    h.timers.advance(1);
    await h.settle();
    expect(composerAlert(h)).toBe("The server did not answer in time. Your message may or may not have been saved: try again (it will not be posted twice).");
    expect(sendButton(h).textContent).toBe(MESSAGES.send);
    expect(h.root.byId("compose-text").value).toBe("did it land?");
    expect(chipTexts(h)).toEqual(["k=v"]);
    h.routes[POST_URL] = p.route;
    await h.click("Send");
    const [first, retry] = posts(h);
    expect(retry!.headers["idempotency-key"]).toBe(first!.headers["idempotency-key"]);
    expect(p.made).toHaveLength(1);
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    expect(messages(h).length).toBe(before + 1);
  });

  it("blocks only its own draft: another thread posts meanwhile, and the stalled one still sends once", async () => {
    const p = new FakePosts();
    const h = await openFirstThread(routes(p));
    const hold = held();
    h.routes[POST_URL] = hold;
    fill(h, "compose-text", "stalled");
    await h.click("Send");
    await openThread(h, 1);
    expect(sendButton(h).textContent).toBe(MESSAGES.send);
    expect(h.root.byId("compose-text").readOnly).toBe(false);
    h.routes[POST_URL] = p.route;
    fill(h, "compose-text", "to the second thread");
    await h.click("Send");
    expect(p.made.map((m) => m.text)).toEqual(["to the second thread"]);
    await openThread(h, 0);
    expect(sendButton(h).textContent).toBe(MESSAGES.sending);
    expect(h.root.byId("compose-text").readOnly).toBe(true);
    await press(h, "compose-text", { ctrlKey: true });
    sendButton(h).dispatch("click");
    await h.settle();
    expect(posts(h).filter((c) => (c.body ?? "").includes("stalled"))).toHaveLength(1);
    hold.release("unreachable");
    await h.settle();
    expect(composerAlert(h)).toBe(MESSAGES.postUnreachable);
  });
});

describe("a failure's reason stays with its draft", () => {
  it("shows again on returning, and a success elsewhere does not clear it", async () => {
    const p = new FakePosts();
    p.next.push("unreachable");
    const h = await openFirstThread(routes(p));
    fill(h, "compose-text", "first fails");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postUnreachable);
    await openThread(h, 1);
    expect(composerAlert(h)).toBe("");
    fill(h, "compose-text", "second works");
    await h.click("Send");
    expect(composerAlert(h)).toBe("");
    await openThread(h, 0);
    expect(composerAlert(h)).toBe(MESSAGES.postUnreachable);
    expect(h.root.byId("compose-text").value).toBe("first fails");
  });

  it("is kept when the failure lands while the person is on another thread", async () => {
    const h = await openFirstThread(routes(new FakePosts()));
    const hold = held();
    h.routes[POST_URL] = hold;
    fill(h, "compose-text", "fails while away");
    await h.click("Send");
    await openThread(h, 1);
    hold.release({ status: 403, body: { error: { code: "forbidden", message: "forbidden" } } });
    await h.settle();
    expect(composerAlert(h)).toBe("");
    await openThread(h, 0);
    expect(composerAlert(h)).toBe(MESSAGES.postForbidden);
  });
});

describe("a session that ends under the drafts", () => {
  it("drops the drafts and their errors when a 401 ends it", async () => {
    const p = new FakePosts();
    p.next.push("unreachable");
    const h = await openFirstThread(composeRoutes(p, { "POST /v1/session": ok(SESSION_ALICE) }));
    fill(h, "compose-text", "private words");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postUnreachable);
    h.feed.fail({ status: 401, body: { error: { code: "unauthorized", message: "x" } } });
    await h.settle();
    expect(h.text()).toContain(MESSAGES.sessionEnded);
    h.type("token", TOKEN);
    await h.click("Sign in");
    await openThread(h, 0);
    expect(h.root.byId("compose-text").value).toBe("");
    expect(composerAlert(h)).toBe("");
  });
});

describe("the composer's layout", () => {
  it("keeps Send, the counter and the alert in a footer outside the scrolling fields", async () => {
    const h = await openFirstThread(routes(new FakePosts()));
    const byClass = (c: string) => h.root.descendants().find((e) => e.getAttribute("class") === c)!;
    const fields = byClass("composer-fields");
    const foot = byClass("composer-foot");
    expect(fields.contains(h.root.byId("compose-text"))).toBe(true);
    expect(foot.contains(sendButton(h))).toBe(true);
    expect(foot.contains(h.root.byId("compose-counter"))).toBe(true);
    expect(foot.descendants().some((e) => e.getAttribute("role") === "alert")).toBe(true);
    expect(h.root.byId("compose-send-hint").getAttribute("class")).toBe("hint send-hint");
    expect(h.root.byId("compose-text").getAttribute("aria-describedby")).toContain("compose-send-hint");
  });
});
