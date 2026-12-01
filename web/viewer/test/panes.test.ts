// The board's panes in the whole app: channels, threads and the conversation, their loading,
// empty and error states, paging, refresh, and the one-pane-at-a-time narrow layout.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import {
  AT,
  CHANNELS,
  SIGNED_IN,
  THREAD,
  boardRoutes,
  channelListUrl,
  mid,
  ok,
  summary,
  threadUrl,
  threadsUrl,
} from "./board-fixtures";
import { SESSION_ALICE, WHOAMI_LOCAL } from "./fixtures";
import type { FakeElement } from "./fake-dom";
import { harness, held, type Harness, type Routes } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function open(routes: Routes = boardRoutes(), narrow = false): Promise<Harness> {
  const h = harness(routes, {}, { narrow });
  await h.load();
  return h;
}

const pane = (h: Harness, label: string): FakeElement => {
  const found = h.root.descendants().find((e) => e.getAttribute("aria-label") === label);
  if (found === undefined) throw new Error("no pane " + label);
  return found;
};
const items = (p: FakeElement): FakeElement[] =>
  p.descendants().filter((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("item"));
const previews = (p: FakeElement): string[] =>
  p.descendants().filter((e) => e.getAttribute("class") === "preview").map((e) => e.textContent);
const current = (p: FakeElement): string[] => items(p).filter((e) => e.getAttribute("aria-current") === "true").map((e) => e.textContent);
const statusOf = (p: FakeElement): string => p.descendants().find((e) => e.getAttribute("role") === "status")?.textContent ?? "";
const alertOf = (p: FakeElement): string => p.descendants().find((e) => e.getAttribute("role") === "alert")?.textContent ?? "";
const buttonIn = (p: FakeElement, label: string): FakeElement => p.button(label);
const urls = (h: Harness): string[] => h.calls.map((c) => c.method + " " + c.url);

describe("the panes", () => {
  it("has three labelled regions: a Channels nav, Threads and Conversation", async () => {
    const h = await open();
    expect(pane(h, "Channels").tagName).toBe("nav");
    expect(pane(h, "Threads").tagName).toBe("section");
    expect(pane(h, "Conversation").tagName).toBe("section");
  });

  it("lists channels in the order received, selects the first and lists its threads", async () => {
    const h = await open();
    const channels = pane(h, "Channels");
    expect(items(channels).map((b) => b.textContent)).toEqual(["research/tls2 threads", "ops/deploy1 thread", "cos/inbox1 thread"]);
    expect(current(channels)).toEqual(["research/tls2 threads"]);
    expect(urls(h)).toContain(threadsUrl("research/tls"));
    const threads = pane(h, "Threads");
    expect(items(threads).map((b) => b.descendants().find((e) => e.getAttribute("class") === "preview")?.textContent)).toEqual([
      "thread 1",
      "thread 2",
    ]);
    expect(threads.textContent).toContain("1 reply");
    expect(threads.textContent).toContain("2 replies");
    expect(pane(h, "Conversation").textContent).toContain(MESSAGES.chooseThread);
  });

  it("lists a channel's threads when it is selected, and keeps focus on it in the wide layout", async () => {
    const h = await open();
    const channels = pane(h, "Channels");
    const deploy = items(channels)[1]!;
    deploy.focus();
    deploy.click();
    await h.settle();
    expect(current(pane(h, "Channels"))).toEqual(["ops/deploy1 thread"]);
    expect(items(pane(h, "Threads")).map((b) => b.textContent)).toEqual([expect.stringContaining("deploy at 5")]);
    // The list was redrawn; focus is on the new button for the same channel.
    expect(h.doc.activeElement?.textContent).toBe("ops/deploy1 thread");
    expect(h.doc.activeElement?.getAttribute("aria-current")).toBe("true");
  });

  it("opens a thread: its messages oldest first, focus on the conversation heading", async () => {
    const h = await open();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    const talk = pane(h, "Conversation");
    const texts = talk.descendants().filter((e) => e.getAttribute("class") === "message-text").map((e) => e.textContent);
    expect(texts).toEqual(["Which TLS library?", "rustls", "agreed"]);
    expect(talk.descendants().filter((e) => e.getAttribute("class") === "seq").map((e) => e.textContent)).toEqual(["#3", "#5", "#9"]);
    expect(talk.textContent).toContain("research/tls · 2 replies");
    expect(h.doc.activeElement?.getAttribute("id")).toBe("conversation-title");
    expect(current(pane(h, "Threads"))).toEqual([expect.stringContaining("thread 1")]);
    expect(talk.textContent).toContain("topic=tls");
  });

  it("pages threads with before = the last thread's id, and focuses the first new one", async () => {
    const first = Array.from({ length: 50 }, (_, i) => summary(i + 1));
    const second = [summary(51), summary(52)];
    const h = await open(
      boardRoutes({
        [threadsUrl("research/tls")]: ok({ threads: first }),
        [threadsUrl("research/tls", mid(50))]: ok({ threads: second }),
      }),
    );
    const threads = pane(h, "Threads");
    expect(items(threads)).toHaveLength(50);
    await h.click("Load more");
    expect(urls(h)).toContain(threadsUrl("research/tls", mid(50)));
    expect(items(pane(h, "Threads"))).toHaveLength(52);
    // A short page means there is no more.
    expect(() => h.root.button("Load more")).toThrow();
    expect(h.doc.activeElement?.textContent).toContain("thread 51");
  });

  it("updates a thread that comes again on the next page in place, never listing it twice", async () => {
    // Thread 1 got a reply between the pages, so the server lists it again on page 2.
    const first = Array.from({ length: 50 }, (_, i) => summary(i + 1));
    const second = [summary(1, { reply_count: 9, last_at_ms: AT + 1 }), summary(51)];
    const h = await open(
      boardRoutes({
        [threadsUrl("research/tls")]: ok({ threads: first }),
        [threadsUrl("research/tls", mid(50))]: ok({ threads: second }),
        [threadUrl(mid(1))]: ok(THREAD),
      }),
    );
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    await h.click("Load more");
    const listed = items(pane(h, "Threads"));
    expect(listed).toHaveLength(51);
    // Exactly one item per thread...
    expect(new Set(previews(pane(h, "Threads"))).size).toBe(51);
    expect(previews(pane(h, "Threads")).filter((p) => p === "thread 1")).toHaveLength(1);
    // ...updated where it was, still the open one, and the only one marked.
    expect(listed[0]!.textContent).toContain("9 replies");
    expect(current(pane(h, "Threads"))).toEqual([listed[0]!.textContent]);
  });

  it("sends one request when Load more is clicked twice", async () => {
    const first = Array.from({ length: 50 }, (_, i) => summary(i + 1));
    const page2 = held();
    const h = await open(
      boardRoutes({ [threadsUrl("research/tls")]: ok({ threads: first }), [threadsUrl("research/tls", mid(50))]: page2 }),
    );
    const more = h.root.button("Load more");
    more.click();
    more.click();
    h.root.button("Load more").click();
    await h.settle();
    expect(urls(h).filter((u) => u === threadsUrl("research/tls", mid(50)))).toHaveLength(1);
    page2.release(ok({ threads: [summary(51)] }));
    await h.settle();
    expect(items(pane(h, "Threads"))).toHaveLength(51);
  });

  it("keeps the threads listed and says so when Load more fails, whatever the status", async () => {
    for (const reply of [{ status: 500, body: {} }, { status: 404, body: {} }, "unreachable"] as const) {
      const first = Array.from({ length: 50 }, (_, i) => summary(i + 1));
      const h = await open(
        boardRoutes({ [threadsUrl("research/tls")]: ok({ threads: first }), [threadsUrl("research/tls", mid(50))]: reply }),
      );
      await h.click("Load more");
      expect(alertOf(pane(h, "Threads")), JSON.stringify(reply)).toBe("Could not load more threads. Try again.");
      expect(items(pane(h, "Threads"))).toHaveLength(50);
      expect(() => h.root.button("Try loading more again")).not.toThrow();
      vi.unstubAllGlobals();
    }
  });

  it("offers no Load more when the first page is short", async () => {
    const h = await open();
    expect(() => h.root.button("Load more")).toThrow();
  });

  it("says so when the board has no channels", async () => {
    const h = await open(boardRoutes({ [channelListUrl]: ok({ channels: [] }) }));
    expect(pane(h, "Channels").textContent).toContain(MESSAGES.noChannels);
    expect(pane(h, "Threads").textContent).toContain(MESSAGES.chooseChannel);
    expect(urls(h).filter((u) => u.includes("/channels?"))).toEqual([]);
  });

  it("says so when a channel has no threads", async () => {
    const h = await open(boardRoutes({ [threadsUrl("research/tls")]: ok({ threads: [] }) }));
    expect(pane(h, "Threads").textContent).toContain(MESSAGES.noThreads);
  });

  it("says Loading... politely while a list loads", async () => {
    const pending = held();
    const h = await open(boardRoutes({ [channelListUrl]: pending }));
    const channels = pane(h, "Channels");
    const status = channels.descendants().find((e) => e.getAttribute("role") === "status");
    expect(status?.textContent).toBe("Loading...");
    pending.release(ok({ channels: CHANNELS }));
    await h.settle();
    expect(statusOf(channels)).toBe("");
    expect(items(channels)).toHaveLength(3);
  });

  it("says the board was not found on a 404, with no retry", async () => {
    const h = await open(boardRoutes({ [channelListUrl]: { status: 404, body: { error: { code: "not_found", message: "x" } } } }));
    const channels = pane(h, "Channels");
    expect(alertOf(channels)).toBe(MESSAGES.boardNotFound);
    expect(() => buttonIn(channels, "Try again")).toThrow();
  });

  it("says permission is missing on a 403", async () => {
    const h = await open(boardRoutes({ [channelListUrl]: { status: 403, body: { error: { code: "forbidden", message: "x" } } } }));
    expect(alertOf(pane(h, "Channels"))).toBe(MESSAGES.boardForbidden);
  });

  it("offers a retry when the server cannot be reached, and recovers", async () => {
    let fail = true;
    const h = await open(boardRoutes({ [channelListUrl]: () => (fail ? "unreachable" : ok({ channels: CHANNELS })) }));
    const channels = pane(h, "Channels");
    expect(alertOf(channels)).toBe(MESSAGES.unreachableRetry);
    fail = false;
    buttonIn(channels, "Try again").click();
    expect(h.doc.activeElement?.getAttribute("id")).toBe("channels-title");
    await h.settle();
    expect(alertOf(channels)).toBe("");
    expect(items(channels)).toHaveLength(3);
  });

  it("says a thread or threads failed to load, each with a retry", async () => {
    const h = await open(
      boardRoutes({
        [threadsUrl("research/tls")]: { status: 500, body: {} },
        [threadUrl(mid(1))]: { status: 500, body: {} },
      }),
    );
    expect(alertOf(pane(h, "Threads"))).toBe(MESSAGES.threadsFailed);
    expect(() => buttonIn(pane(h, "Threads"), "Try again")).not.toThrow();
    // Open the thread another way: the list failed, so ask the state directly through a channel that works.
    items(pane(h, "Channels"))[1]!.click();
    await h.settle();
    h.routes[threadUrl(mid(7))] = { status: 404, body: {} };
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(alertOf(pane(h, "Conversation"))).toBe(MESSAGES.threadNotFound);
  });

  it("goes back to sign-in, saying the session ended, on a 401 while loading", async () => {
    const h = await open(boardRoutes({ [channelListUrl]: { status: 401, body: { error: { code: "unauthorized", message: "x" } } } }));
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: MESSAGES.sessionEnded });
    expect(h.root.alerts()).toEqual([MESSAGES.sessionEnded]);
  });

  it("reloads the lists and the open thread on Refresh", async () => {
    const h = await open();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    h.routes[channelListUrl] = ok({ channels: [...CHANNELS, { path: "research/rust", thread_count: 1, last_seq: 12 }] });
    h.routes[threadUrl(mid(1))] = ok({ ...THREAD, replies: [...THREAD.replies, { ...THREAD.replies[0]!, id: mid(4), text: "late", seq: 12 }] });
    const before = h.calls.length;
    await h.click("Refresh");
    const after = urls(h).slice(before);
    expect(after).toEqual(expect.arrayContaining([channelListUrl, threadsUrl("research/tls"), threadUrl(mid(1))]));
    expect(items(pane(h, "Channels")).map((b) => b.textContent)).toContain("research/rust1 thread");
    expect(current(pane(h, "Channels"))).toEqual(["research/tls2 threads"]);
    expect(pane(h, "Conversation").textContent).toContain("late");
  });

  it("ignores an answer for a channel that is no longer selected", async () => {
    const slow = held();
    const h = await open(boardRoutes({ [threadsUrl("ops/deploy")]: slow }));
    items(pane(h, "Channels"))[1]!.click();
    await h.settle();
    items(pane(h, "Channels"))[0]!.click();
    await h.settle();
    slow.release(ok({ threads: [summary(9, { root_text_preview: "stale" })] }));
    await h.settle();
    expect(pane(h, "Threads").textContent).not.toContain("stale");
    expect(current(pane(h, "Channels"))).toEqual(["research/tls2 threads"]);
  });
});

describe("the narrow layout", () => {
  const viewOf = (h: Harness): string | null =>
    h.root.descendants().find((e) => e.getAttribute("class") === "panes")?.getAttribute("data-view") ?? null;

  it("shows one pane at a time, with Back and Escape, and moves focus sensibly", async () => {
    const h = await open(boardRoutes(), true);
    expect(viewOf(h)).toBe("channels");
    items(pane(h, "Channels"))[0]!.click();
    await h.settle();
    expect(viewOf(h)).toBe("threads");
    expect(h.doc.activeElement?.getAttribute("id")).toBe("threads-title");
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(viewOf(h)).toBe("conversation");
    expect(h.doc.activeElement?.getAttribute("id")).toBe("conversation-title");
    // Back returns to the thread that was opened.
    await h.click("Back to threads");
    expect(viewOf(h)).toBe("threads");
    expect(h.doc.activeElement?.textContent).toContain("thread 1");
    // Escape goes back once more, to the selected channel.
    const panes = h.root.descendants().find((e) => e.getAttribute("class") === "panes")!;
    const esc = panes.dispatch("keydown", { key: "Escape" });
    expect(esc.defaultPrevented).toBe(true);
    expect(viewOf(h)).toBe("channels");
    expect(h.doc.activeElement?.textContent).toBe("research/tls2 threads");
    // Escape on the first pane does nothing.
    expect(panes.dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(false);
  });

  it("does not move between panes on Escape in the wide layout", async () => {
    const h = await open();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    const panes = h.root.descendants().find((e) => e.getAttribute("class") === "panes")!;
    expect(panes.dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(false);
  });
});

describe("which board opens", () => {
  it("shows a note and reads nothing for the instance credential", async () => {
    const h = await open({
      "GET /v1/whoami": ok({ principal: "root", kind: "human", board: null, role: null, instance_admin: true, mode: "network" }),
      "GET /v1/session": ok({ ...SESSION_ALICE, principal: "root", role: null, scope: { instance: true } }),
    });
    expect(h.text()).toContain(MESSAGES.boardsLater);
    expect(urls(h).some((u) => u.includes("/v1/boards/"))).toBe(false);
  });

  it("reads board main in local mode, showing names without kinds", async () => {
    const local = (m: typeof THREAD.root) => {
      const { author_kind: _k, ...rest } = m;
      return rest;
    };
    const h = harness(
      {
        "GET /v1/whoami": ok(WHOAMI_LOCAL),
        [channelListUrl]: ok({ channels: CHANNELS }),
        [threadsUrl("research/tls")]: ok({ threads: [summary(1)] }),
        [threadUrl(mid(1))]: ok({ root: local(THREAD.root), replies: THREAD.replies.map(local) }),
      },
      { [LOCAL_NAME_KEY]: "bob" },
    );
    await h.load();
    expect(urls(h)).toContain(channelListUrl);
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    const talk = pane(h, "Conversation");
    expect(talk.descendants().filter((e) => (e.getAttribute("class") ?? "").includes("kind-tag"))).toEqual([]);
    expect(talk.textContent).toContain("agent-c");
  });

  it("reads the session's own board in network mode", async () => {
    const h = await open({
      ...SIGNED_IN,
      "GET /v1/session": ok({ ...SESSION_ALICE, scope: { board: "ops" } }),
      "GET /v1/boards/ops/channel-list": ok({ channels: [] }),
    });
    expect(urls(h)).toContain("GET /v1/boards/ops/channel-list");
  });
});
