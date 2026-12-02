// The composer: replying, the exact requests, the idempotency key across retries, the keyboard,
// one request per send, and what a failure keeps and says.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { held } from "./harness";
import { mid } from "./board-fixtures";
import { CSRF, isSecret } from "./fixtures";
import {
  FakePosts,
  KEY_FORMAT,
  POST_URL,
  chipTexts,
  composeRoutes,
  composerAlert,
  composerStatus,
  fill,
  labelsButton,
  openFirstThread,
  openLabels,
  press,
  sendButton,
} from "./compose-helpers";
import { messages } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function replying(posts = new FakePosts()) {
  const h = await openFirstThread(composeRoutes(posts));
  return { h, posts };
}

describe("replying", () => {
  it("sends one reply with the text, the labels, a valid key and the request token", async () => {
    const { h, posts } = await replying();
    expect(h.root.byId("compose-text")).toBeDefined();
    expect(h.text()).toContain(MESSAGES.replyLabel);
    fill(h, "compose-text", "rustls it is");
    openLabels(h);
    fill(h, "compose-label", "kind=decision");
    await press(h, "compose-label");
    openLabels(h);
    fill(h, "compose-label", "prio=high");
    await h.click("Add");
    expect(chipTexts(h)).toEqual(["kind=decision", "prio=high"]);
    await h.click("Send");
    expect(posts.bodies).toEqual([{ thread: mid(1), text: "rustls it is", labels: [{ key: "kind", value: "decision" }, { key: "prio", value: "high" }] }]);
    const call = posts.requests[0]!;
    expect(call.url).toBe("/v1/boards/main/messages");
    expect(call.headers["idempotency-key"]).toMatch(KEY_FORMAT);
    expect(isSecret(call.headers["x-stigmer-csrf"], CSRF)).toBe(true);
    expect(call.headers["x-stigmer-as"]).toBeUndefined();
  });

  it("shows the reply at once, clears the draft, focuses the text and says it was posted", async () => {
    const { h } = await replying();
    const before = messages(h).length;
    fill(h, "compose-text", "done");
    openLabels(h);
    fill(h, "compose-label", "k=v");
    await press(h, "compose-label");
    await h.click("Send");
    expect(messages(h).length).toBe(before + 1);
    expect(messages(h).at(-1)?.textContent).toContain("done");
    expect(h.root.byId("compose-text").value).toBe("");
    expect(chipTexts(h)).toEqual([]);
    expect(h.doc.activeElement).toBe(h.root.byId("compose-text"));
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    expect(composerAlert(h)).toBe("");
  });

  it("sends with Ctrl+Enter or Cmd+Enter, and Enter alone does not send", async () => {
    const { h, posts } = await replying();
    fill(h, "compose-text", "line one");
    expect(await press(h, "compose-text")).toBe(false);
    expect(posts.requests).toHaveLength(0);
    expect(await press(h, "compose-text", { ctrlKey: true })).toBe(true);
    expect(posts.requests).toHaveLength(1);
    fill(h, "compose-text", "two");
    await press(h, "compose-text", { metaKey: true });
    expect(posts.bodies.map((b) => b.text)).toEqual(["line one", "two"]);
  });

  it("sends one request for a double click or a repeated shortcut, and says Sending... meanwhile", async () => {
    const posts = new FakePosts();
    const hold = held();
    const { h } = await replying(posts);
    h.routes[POST_URL] = hold;
    fill(h, "compose-text", "once");
    openLabels(h);
    h.root.button("Send").click();
    await h.settle();
    const send = sendButton(h);
    expect(send.textContent).toBe(MESSAGES.sending);
    expect(send.disabled).toBe(true);
    expect(h.root.byId("compose-text").readOnly).toBe(true);
    expect(h.root.byId("compose-label").readOnly).toBe(true);
    expect(h.root.button(MESSAGES.add).disabled).toBe(true);
    expect(labelsButton(h).disabled).toBe(true);
    expect(h.root.descendants().find((e) => e.getAttribute("class") === "composer")?.getAttribute("aria-busy")).toBe("true");
    send.dispatch("click");
    await press(h, "compose-text", { ctrlKey: true });
    await press(h, "compose-text", { metaKey: true });
    expect(h.calls.filter((c) => c.method === "POST")).toHaveLength(1);
    hold.release("unreachable");
    await h.settle();
    expect(sendButton(h).textContent).toBe(MESSAGES.send);
    expect(h.root.byId("compose-text").readOnly).toBe(false);
  });
});

describe("retries and keys", () => {
  it("reuses the key after a network failure, and the retry posts once", async () => {
    const posts = new FakePosts();
    posts.next.push("unreachable", { status: 503, body: {} });
    const { h } = await replying(posts);
    fill(h, "compose-text", "retry me");
    await h.click("Send");
    expect(composerAlert(h)).toBe("Could not reach the server. Your message was not lost: try again.");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postServerFailed);
    await h.click("Send");
    expect(new Set(posts.keys).size).toBe(1);
    expect(posts.made).toHaveLength(1);
    expect(composerStatus(h)).toBe(MESSAGES.posted);
  });

  it("treats a replay as a success: the message shows once", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    const before = messages(h).length;
    fill(h, "compose-text", "lost answer");
    // The server takes the post but its answer is lost; the retry is replayed.
    posts.lose = 1;
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postUnreachable);
    await h.click("Send");
    expect(posts.made).toHaveLength(1);
    expect(posts.keys[0]).toBe(posts.keys[1]);
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    expect(messages(h).length).toBe(before + 1);
  });

  it("makes a new key after an edit, after a label change and after a success", async () => {
    const posts = new FakePosts();
    posts.next.push("unreachable", "unreachable");
    const { h } = await replying(posts);
    fill(h, "compose-text", "first");
    await h.click("Send");
    fill(h, "compose-text", "first, edited");
    await h.click("Send");
    openLabels(h);
    fill(h, "compose-label", "k=v");
    await press(h, "compose-label");
    await h.click("Send");
    fill(h, "compose-text", "second");
    await h.click("Send");
    const [a, b, c, d] = posts.keys;
    expect(new Set([a, b, c, d]).size).toBe(4);
    expect(posts.made.map((m) => m.text)).toEqual(["first, edited", "second"]);
  });

  it("drops a key the server says was reused for another request", async () => {
    const posts = new FakePosts();
    posts.next.push({ status: 409, body: { error: { code: "conflict", message: "conflict: idempotency key reused with a different request" } } });
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.postKeyReused);
    await h.click("Send");
    expect(posts.keys[0]).not.toBe(posts.keys[1]);
  });
});

describe("failures keep the draft", () => {
  const cases: [string, unknown, string][] = [
    ["no answer", "unreachable", "Could not reach the server. Your message was not lost: try again."],
    ["403", { status: 403, body: { error: { code: "forbidden", message: "forbidden" } } }, "You do not have permission to post here."],
    ["404", { status: 404, body: { error: { code: "not_found", message: "not found" } } }, "This thread was not found."],
    ["413", { status: 413, body: { error: { code: "too_large", message: "request body too large" } } }, MESSAGES.postTooLarge],
    ["429", { status: 429, body: { error: { code: "rate_limited", message: "x" } } }, "Too many requests. Wait a moment and try again."],
    ["400", { status: 400, body: { error: { code: "invalid_input", message: "invalid label: value for \"k\" must be 1 to 256 characters" } } }, 'The server refused the message: invalid label: value for "k" must be 1 to 256 characters'],
  ];
  for (const [name, reply, words] of cases) {
    it(`keeps text and labels and says why: ${name}`, async () => {
      const posts = new FakePosts();
      posts.next.push(reply as never);
      const { h } = await replying(posts);
      fill(h, "compose-text", "keep me\nexactly");
      openLabels(h);
      fill(h, "compose-label", "a=1");
      await press(h, "compose-label");
      await h.click("Send");
      expect(composerAlert(h)).toBe(words);
      expect(h.root.byId("compose-text").value).toBe("keep me\nexactly");
      expect(chipTexts(h)).toEqual(["a=1"]);
      expect(composerStatus(h)).toBe("");
    });
  }

  it("shows a 403 and nothing else", async () => {
    const posts = new FakePosts();
    posts.next.push({ status: 403, body: { error: { code: "forbidden", message: "forbidden" } } });
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    await h.click("Send");
    expect(h.root.alerts().filter((a) => a !== "")).toEqual(["You do not have permission to post here."]);
  });
});
