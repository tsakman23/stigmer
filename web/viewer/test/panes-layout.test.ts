// The panes, continued: Refresh keeping the reader's place, channel switches, the narrow layout
// and which board opens.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import {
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
const urls = (h: Harness): string[] => h.calls.map((c) => c.method + " " + c.url);

describe("Refresh keeps your place", () => {
  it("keeps every pane's content while reloading, marked busy and Refreshing..., with focus on Refresh", async () => {
    const h = await open();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    const list = held();
    const thread = held();
    h.routes[channelListUrl] = list;
    h.routes[threadUrl(mid(1))] = thread;
    const refresh = h.root.button("Refresh");
    refresh.focus();
    refresh.click();
    await h.settle();
    const channels = pane(h, "Channels");
    const talk = pane(h, "Conversation");
    expect(items(channels)).toHaveLength(3);
    expect(statusOf(channels)).toBe("Refreshing...");
    expect(channels.getAttribute("aria-busy")).toBe("true");
    expect(talk.textContent).toContain("Which TLS library?");
    expect(talk.getAttribute("aria-busy")).toBe("true");
    const drawn = talk.descendants().filter((e) => e.getAttribute("class") === "message");
    list.release(ok({ channels: CHANNELS }));
    thread.release(ok({ ...THREAD, replies: [...THREAD.replies, { ...THREAD.replies[0]!, id: mid(4), text: "late", seq: 12 }] }));
    await h.settle();
    expect(statusOf(channels)).toBe("");
    expect(channels.getAttribute("aria-busy")).toBe("false");
    expect(talk.getAttribute("aria-busy")).toBe("false");
    // The new reply was appended; the messages already drawn are the same elements.
    const now = talk.descendants().filter((e) => e.getAttribute("class") === "message");
    expect(now).toHaveLength(4);
    expect(now.slice(0, 3).every((e, i) => e === drawn[i])).toBe(true);
    expect(h.doc.activeElement).toBe(refresh);
  });

  it("keeps the content and says so when a refresh fails", async () => {
    const h = await open();
    h.routes[channelListUrl] = "unreachable";
    await h.click("Refresh");
    const channels = pane(h, "Channels");
    expect(items(channels)).toHaveLength(3);
    expect(alertOf(channels)).toBe(MESSAGES.unreachableRetry);
    expect(statusOf(channels)).toBe("");
  });

  it("moves focus to the pane heading, never the page, when the focused item is gone", async () => {
    const h = await open();
    items(pane(h, "Threads"))[1]!.focus();
    h.routes[threadsUrl("research/tls")] = ok({ threads: [summary(1)] });
    await h.click("Refresh");
    expect(items(pane(h, "Threads"))).toHaveLength(1);
    expect(h.doc.activeElement?.getAttribute("id")).toBe("threads-title");
  });

  it("ends showing the newest answer when Refresh lands during a load", async () => {
    const first = held();
    const h = await open(boardRoutes({ [threadsUrl("research/tls")]: first }));
    h.routes[threadsUrl("research/tls")] = ok({ threads: [summary(5, { root_text_preview: "fresh" })] });
    await h.click("Refresh");
    first.release(ok({ threads: [summary(6, { root_text_preview: "stale" })] }));
    await h.settle();
    expect(previews(pane(h, "Threads"))).toEqual(["fresh"]);
  });

  it("shows only the last thread opened when threads are switched quickly", async () => {
    const slow = held();
    const h = await open(boardRoutes({ [threadUrl(mid(1))]: slow, [threadUrl(mid(2))]: ok({ ...THREAD, root: { ...THREAD.root, id: mid(2), text: "second" }, replies: [] }) }));
    items(pane(h, "Threads"))[0]!.click();
    items(pane(h, "Threads"))[1]!.click();
    await h.settle();
    slow.release(ok(THREAD));
    await h.settle();
    const talk = pane(h, "Conversation");
    expect(talk.textContent).toContain("second");
    expect(talk.textContent).not.toContain("Which TLS library?");
    expect(current(pane(h, "Threads"))).toEqual([expect.stringContaining("thread 2")]);
  });

  it("shows the last channel and its thread when a channel and a thread are switched quickly", async () => {
    const slow = held();
    const h = await open(boardRoutes({ [threadsUrl("ops/deploy")]: slow, [threadUrl(mid(7))]: ok({ ...THREAD, root: { ...THREAD.root, id: mid(7), channel: "ops/deploy", text: "deploy" } }) }));
    items(pane(h, "Channels"))[1]!.click();
    items(pane(h, "Channels"))[0]!.click();
    await h.settle();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    slow.release(ok({ threads: [summary(7, { channel: "ops/deploy", root_text_preview: "deploy at 5" })] }));
    await h.settle();
    expect(current(pane(h, "Channels"))).toEqual(["research/tls2 threads"]);
    expect(previews(pane(h, "Threads"))).toEqual(["thread 1", "thread 2"]);
    expect(pane(h, "Conversation").textContent).toContain("Which TLS library?");
  });

  it("goes to sign-in on a 401 in the middle of a race, and a late answer changes nothing", async () => {
    const slow = held();
    const h = await open(boardRoutes({ [threadUrl(mid(1))]: slow }));
    items(pane(h, "Threads"))[0]!.click();
    h.routes[channelListUrl] = { status: 401, body: { error: { code: "unauthorized", message: "x" } } };
    await h.click("Refresh");
    expect(h.store.phase).toEqual({ kind: "signed-out", notice: MESSAGES.sessionEnded });
    slow.release(ok(THREAD));
    await h.settle();
    expect(h.store.phase.kind).toBe("signed-out");
    expect(h.root.byId("token")).toBeDefined();
    expect(h.text()).not.toContain("Which TLS library?");
  });
});

describe("a channel switch", () => {
  it("clears a conversation that does not belong under the new channel", async () => {
    const h = await open();
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    items(pane(h, "Channels"))[1]!.click();
    await h.settle();
    const talk = pane(h, "Conversation");
    expect(talk.textContent).toContain("Select a thread to read it.");
    expect(talk.textContent).not.toContain("Which TLS library?");
  });

  it("keeps a conversation from a channel below the one selected", async () => {
    const parent = { path: "research", thread_count: 0, last_seq: 1 };
    const h = await open(
      boardRoutes({
        [channelListUrl]: ok({ channels: [...CHANNELS, parent] }),
        [threadsUrl("research")]: ok({ threads: [summary(1)] }),
      }),
    );
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    items(pane(h, "Channels"))[3]!.click();
    await h.settle();
    expect(pane(h, "Conversation").textContent).toContain("Which TLS library?");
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
  it("shows the boards screen and reads no board's content for the instance credential", async () => {
    const h = await open({
      "GET /v1/whoami": ok({ principal: "root", kind: "human", board: null, role: null, instance_admin: true, mode: "network" }),
      "GET /v1/session": ok({ ...SESSION_ALICE, principal: "root", role: null, scope: { instance: true } }),
    });
    expect(h.text()).toContain(MESSAGES.boardsReadNote);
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
        [threadUrl(mid(1))]: ok({ ...THREAD, root: local(THREAD.root), replies: THREAD.replies.map(local) }),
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
