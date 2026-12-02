// The composer beyond a plain reply: starting a thread (in a new channel too), the archived
// board, drafts per target, the labels row and the character counter.

import { afterEach, describe, expect, it, vi } from "vitest";

import type { Call } from "./harness";
import { MESSAGES } from "../src/messages";
import { CHANNELS, THREAD, message, mid, ok, summary, threadUrl, threadsUrl, channelListUrl } from "./board-fixtures";
import { TOKEN } from "./fixtures";
import {
  BOARD_URL,
  FakePosts,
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
import { items, messages, pane } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const ARCHIVED = ok({ id: "main", archived: true, created_at_ms: 1 });

describe("a new thread", () => {
  it("prefills the selected channel and posts to a new channel, which appears with the thread open", async () => {
    const posts = new FakePosts();
    const created = () => posts.made.length > 0;
    const h = await openFirstThread(
      composeRoutes(posts, {
        [channelListUrl]: () => ok({ channels: created() ? [...CHANNELS, { path: "new/chan", thread_count: 1, last_seq: 41 }] : CHANNELS }),
        [threadsUrl("new/chan")]: () => ok({ threads: [summary(1, { thread_id: posts.made[0]!.id, channel: "new/chan", root_text_preview: "first words" })] }),
      }),
    );
    await h.click(MESSAGES.newThread);
    expect(h.root.byId("compose-channel").value).toBe("research/tls");
    expect(h.text()).toContain(MESSAGES.firstMessageLabel);
    expect(h.text()).toContain(MESSAGES.channelHint);
    fill(h, "compose-channel", "new/chan");
    fill(h, "compose-text", "first words");
    await h.click("Send");
    expect(posts.bodies).toEqual([{ channel: "new/chan", text: "first words", labels: [] }]);
    expect(items(pane(h, "Channels")).map((b) => b.textContent)).toContain("new/chan1 thread");
    const current = items(pane(h, "Channels")).find((b) => b.getAttribute("aria-current") === "true");
    expect(current?.textContent).toContain("new/chan");
    expect(items(pane(h, "Threads")).map((b) => b.textContent.startsWith("first words"))).toEqual([true]);
    expect(messages(h).map((m) => m.textContent.includes("first words"))).toEqual([true]);
    // The composer now replies to the new thread.
    expect(h.text()).toContain(MESSAGES.replyLabel);
    expect(h.root.byId("compose-text").value).toBe("");
    expect(composerStatus(h)).toBe(MESSAGES.posted);
    // No thread read was needed to show it.
    expect(h.calls.some((c: Call) => c.url === threadUrl(posts.made[0]!.id).slice(4))).toBe(false);
  });

  it("checks the channel with the server's rules before sending", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    await h.click(MESSAGES.newThread);
    fill(h, "compose-text", "hello");
    for (const [bad, words] of [["Eng", MESSAGES.channelChars], ["a//b", MESSAGES.channelEmptyPart], ["", MESSAGES.channelEmpty], ["a/b/c/d/e/f/g/h/i", MESSAGES.channelTooDeep]]) {
      fill(h, "compose-channel", bad!);
      await h.click("Send");
      expect(composerAlert(h), bad).toBe(words);
      expect(h.doc.activeElement).toBe(h.root.byId("compose-channel"));
    }
    expect(posts.requests).toHaveLength(0);
  });

  it("opens the conversation column in a narrow window, and Cancel goes back to the reply", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts()), {}, { narrow: true });
    const panes = h.root.descendants().find((e) => e.getAttribute("class") === "panes")!;
    await h.click("Back to threads");
    expect(panes.getAttribute("data-view")).toBe("threads");
    await h.click(MESSAGES.newThread);
    expect(panes.getAttribute("data-view")).toBe("conversation");
    expect(h.doc.activeElement).toBe(h.root.byId("compose-text"));
    await h.click(MESSAGES.cancel);
    expect(h.text()).toContain(MESSAGES.replyLabel);
    expect(h.doc.activeElement?.textContent).toBe(MESSAGES.newThread);
  });
});

describe("an archived board", () => {
  it("disables the composer and New thread at open, with the reason", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts, { [BOARD_URL]: ARCHIVED }));
    expect(composerAlert(h)).toBe("This board is archived. You can still read it.");
    expect(h.root.byId("compose-text").disabled).toBe(true);
    expect(labelsButton(h).disabled).toBe(true);
    labelsButton(h).dispatch("click");
    expect(() => h.root.byId("compose-label")).toThrow();
    expect(sendButton(h).disabled).toBe(true);
    expect(h.root.button(MESSAGES.newThread).disabled).toBe(true);
    await press(h, "compose-text", { ctrlKey: true });
    expect(posts.requests).toHaveLength(0);
  });

  it("says why before any thread is open", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts(), { [BOARD_URL]: ARCHIVED, [threadUrl(mid(1))]: { status: 404, body: {} } }));
    expect(composerAlert(h)).toBe(MESSAGES.archived);
  });

  it("switches to the archived state when a post is refused as archived, keeping the draft", async () => {
    const posts = new FakePosts();
    posts.next.push({ status: 409, body: { error: { code: "board_archived", message: "conflict: board is archived" } } });
    const h = await openFirstThread(composeRoutes(posts));
    fill(h, "compose-text", "too late");
    openLabels(h);
    fill(h, "compose-label", "k=v");
    await press(h, "compose-label");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.archived);
    expect(h.root.byId("compose-text").value).toBe("too late");
    expect(chipTexts(h)).toEqual(["k=v"]);
    expect(h.root.byId("compose-text").disabled).toBe(true);
    expect(sendButton(h).disabled).toBe(true);
    expect(h.root.button(MESSAGES.newThread).disabled).toBe(true);
  });

  it("leaves posting open when the board cannot be read (the server decides)", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts(), { [BOARD_URL]: "unreachable" }));
    expect(h.root.byId("compose-text").disabled).toBe(false);
  });
});

describe("drafts", () => {
  const second = { root: message({ id: mid(2), thread_id: mid(2), text: "second thread", seq: 6 }), replies: [] };

  it("are kept per thread and for the new thread while switching", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts(), { [threadUrl(mid(2))]: ok(second) }));
    fill(h, "compose-text", "for one");
    openLabels(h);
    fill(h, "compose-label", "half=typed");
    items(pane(h, "Threads"))[1]!.click();
    await h.settle();
    expect(h.root.byId("compose-text").value).toBe("");
    fill(h, "compose-text", "for two");
    await h.click(MESSAGES.newThread);
    fill(h, "compose-channel", "x/y");
    fill(h, "compose-text", "new one");
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(h.root.byId("compose-text").value).toBe("for one");
    openLabels(h);
    expect(h.root.byId("compose-label").value).toBe("half=typed");
    await h.click(MESSAGES.newThread);
    expect(h.root.byId("compose-channel").value).toBe("x/y");
    expect(h.root.byId("compose-text").value).toBe("new one");
    expect(h.local.writes).toEqual([]);
    expect(h.session.writes).toEqual([]);
  });

  it("are dropped on sign-out and never stored", async () => {
    const routes = composeRoutes(new FakePosts(), {
      "DELETE /v1/session": { status: 204 },
      "POST /v1/session": ok((await import("./fixtures")).SESSION_ALICE),
    });
    const h = await openFirstThread(routes);
    fill(h, "compose-text", "private words");
    await h.click("Sign out");
    h.routes["GET /v1/session"] = { status: 401, body: {} };
    h.type("token", TOKEN);
    await h.click("Sign in");
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(h.root.byId("compose-text").value).toBe("");
    expect([...h.local.writes, ...h.session.writes]).toEqual([]);
  });
});

describe("labels row", () => {
  it("adds chips with Enter or Add, ignores duplicates and refuses bad labels plainly", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts()));
    openLabels(h);
    fill(h, "compose-label", "kind=bug");
    expect(await press(h, "compose-label")).toBe(true);
    openLabels(h);
    fill(h, "compose-label", "kind=bug");
    await press(h, "compose-label");
    expect(chipTexts(h)).toEqual(["kind=bug"]);
    expect(h.root.byId("compose-label").value).toBe("");
    for (const [bad, words] of [["nope", MESSAGES.labelShape], ["Bad=x", MESSAGES.labelKey], ["k=", MESSAGES.labelValue]]) {
      openLabels(h);
      fill(h, "compose-label", bad!);
      await h.click("Add");
      expect(composerAlert(h), bad).toBe(words);
      expect(h.root.byId("compose-label").value).toBe(bad);
      expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
    }
    expect(chipTexts(h)).toEqual(["kind=bug"]);
    // Editing the label field clears its error; a send failure is not cleared that way.
    openLabels(h);
    fill(h, "compose-label", "kind=fine");
    expect(composerAlert(h)).toBe("");
  });

  it("caps at 32 and removes with the button or Delete, moving focus to the next chip", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts()));
    for (let i = 0; i < 32; i++) {
      openLabels(h);
      fill(h, "compose-label", `k${i}=v`);
      await press(h, "compose-label");
    }
    openLabels(h);
    fill(h, "compose-label", "one=more");
    await press(h, "compose-label");
    expect(composerAlert(h)).toBe(MESSAGES.tooManyLabels);
    expect(chipTexts(h)).toHaveLength(32);
    const removers = () => h.root.descendants().filter((e) => e.getAttribute("class") === "chip-remove");
    expect(removers()[0]!.textContent).toBe("×Remove label k0=v");
    removers()[0]!.click();
    await h.settle();
    expect(chipTexts(h)[0]).toBe("k1=v");
    expect(h.doc.activeElement).toBe(removers()[0]);
    removers()[0]!.dispatch("keydown", { key: "Delete" });
    removers()[0]!.dispatch("keydown", { key: "Backspace" });
    expect(chipTexts(h)[0]).toBe("k3=v");
    expect(chipTexts(h)).toHaveLength(29);
  });

  it("adds what the label field holds when sending, and does not send when it is refused", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    fill(h, "compose-text", "x");
    openLabels(h);
    fill(h, "compose-label", "bad label");
    await h.click("Send");
    expect(posts.requests).toHaveLength(0);
    expect(composerAlert(h)).toBe(MESSAGES.labelShape);
    openLabels(h);
    fill(h, "compose-label", "good=1");
    await h.click("Send");
    expect(posts.bodies[0]?.labels).toEqual([{ key: "good", value: "1" }]);
  });
});

describe("the character counter", () => {
  it("shows from 90%, is announced only at 90% and 100%, and past the limit Send is disabled", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    const counter = h.root.byId("compose-counter");
    fill(h, "compose-text", "a".repeat(8_999));
    expect(counter.textContent).toBe("");
    fill(h, "compose-text", "a".repeat(9_000));
    expect(counter.textContent).toBe("9,000 of 10,000");
    expect(composerStatus(h)).toBe("9,000 of 10,000 characters used.");
    fill(h, "compose-text", "a".repeat(9_812));
    expect(counter.textContent).toBe("9,812 of 10,000");
    expect(composerStatus(h)).toBe("9,000 of 10,000 characters used.");
    fill(h, "compose-text", "🙂".repeat(10_001));
    expect(counter.getAttribute("data-level")).toBe("over");
    expect(counter.textContent).toBe("1 character over the limit of 10,000. Shorten the message to send it.");
    expect(composerStatus(h)).toBe(counter.textContent);
    expect(sendButton(h).disabled).toBe(true);
    await press(h, "compose-text", { ctrlKey: true });
    expect(posts.requests).toHaveLength(0);
    expect(composerAlert(h)).toBe(counter.textContent);
    fill(h, "compose-text", "🙂".repeat(10_000));
    expect(sendButton(h).disabled).toBe(false);
    await h.click("Send");
    expect(posts.made).toHaveLength(1);
  });

  it("refuses empty text and a NUL character before sending", async () => {
    const posts = new FakePosts();
    const h = await openFirstThread(composeRoutes(posts));
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.textEmpty);
    fill(h, "compose-text", "a\0b");
    await h.click("Send");
    expect(composerAlert(h)).toBe(MESSAGES.textNul);
    expect(posts.requests).toHaveLength(0);
    expect(THREAD.replies).toHaveLength(2);
  });
});
