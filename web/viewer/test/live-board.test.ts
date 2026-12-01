// Live updates in the whole app, the board's side: events reload only what they touch, new
// messages keep the reader's place, unread badges, coalescing and the window width.

import { afterEach, describe, expect, it, vi } from "vitest";

import { COALESCE_MS } from "../src/board";
import { CHANNELS, boardRoutes, channelListUrl, mid, ok, threadUrl, threadsUrl } from "./board-fixtures";
import { harness, held } from "./harness";
import { badges, burstEnds, items, longer, messages, open, openThread, pane, pill, reads, scrollable, urls } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("live updates in the board", () => {
  it("pin the feed's start before reading the board, then wait once the channel list has loaded", async () => {
    const h = await open();
    const events = urls(h).filter((u) => u.includes("/events"));
    expect(events).toEqual([
      "GET /v1/boards/main/events?from_now=true&timeout_s=0",
      "GET /v1/boards/main/events?after=ev_1&timeout_s=0",
      "GET /v1/boards/main/events?after=ev_1&timeout_s=25",
    ]);
    // ADR 0005: the position is read first, then the board, then the wait.
    expect(urls(h).indexOf(events[0]!)).toBeLessThan(urls(h).indexOf(channelListUrl));
    expect(urls(h).indexOf(channelListUrl)).toBeLessThan(urls(h).indexOf(events[1]!));
    expect(h.feed.open).toHaveLength(1);
    expect(pill(h)).toBe("live");
  });

  it("read the board only after the feed's position has been read", async () => {
    const pin = held();
    const h = harness(boardRoutes({ "GET /v1/boards/main/events?from_now=true&timeout_s=0": pin }));
    await h.load();
    expect(urls(h)).not.toContain(channelListUrl);
    pin.release(ok({ events: [], cursor: null, timed_out: false }));
    await h.settle();
    expect(urls(h)).toContain(channelListUrl);
  });

  it("show an event that lands while the board is being read", async () => {
    const h = harness(
      boardRoutes({
        [channelListUrl]: () => {
          // Posted after the feed's position was read, before the channel list answered.
          if (h.feed.log.length === 1) h.feed.push({ channel: "research/new", thread_id: mid(60) });
          return ok({ channels: CHANNELS });
        },
      }),
    );
    h.feed.push({});
    await h.load();
    h.routes[channelListUrl] = ok({ channels: [...CHANNELS, { path: "research/new", thread_count: 1, last_seq: 2 }] });
    await burstEnds(h);
    expect(items(pane(h, "Channels")).map((b) => b.textContent)).toContain("research/new1 thread11 unread in research/new");
  });

  it("append new messages of the open thread without drawing the others again, and follow at the bottom", async () => {
    const h = await open();
    await openThread(h);
    const drawn = messages(h);
    const el = scrollable(h, "bottom");
    h.routes[threadUrl(mid(1))] = ok(longer(2));
    h.feed.push({ thread_id: mid(1) }, { thread_id: mid(1) });
    await burstEnds(h);
    const now = messages(h);
    expect(now).toHaveLength(5);
    expect(now.slice(0, 3).every((e, i) => e === drawn[i])).toBe(true);
    expect(el.scrollTop).toBe(250);
    expect(() => h.root.button("2 new messages")).toThrow();
    // Following along needs no announcement: only the button's arrival is announced.
    const said = pane(h, "Conversation").descendants().find((e) => e.getAttribute("class") === "visually-hidden");
    expect(said?.getAttribute("role")).toBe("status");
    expect(said?.textContent).toBe("");
  });

  it("keep the place of a reader scrolled up and offer a button that jumps to the new messages", async () => {
    const h = await open();
    await openThread(h);
    const el = scrollable(h, 0);
    h.routes[threadUrl(mid(1))] = ok(longer(1));
    h.feed.push({ thread_id: mid(1) });
    await burstEnds(h);
    expect(el.scrollTop).toBe(0);
    expect(h.root.button("1 new message")).toBeDefined();
    // While the button shows, the conversation keeps room under the last message for it.
    const view = () => pane(h, "Conversation").descendants().find((e) => (e.getAttribute("class") ?? "").startsWith("conversation"));
    expect(view()?.getAttribute("class")).toBe("conversation has-new");
    h.routes[threadUrl(mid(1))] = ok(longer(3));
    h.feed.push({ thread_id: mid(1) }, { thread_id: mid(1) });
    await burstEnds(h);
    expect(el.scrollTop).toBe(0);
    const jump = h.root.button("3 new messages");
    const said = pane(h, "Conversation").descendants().find((e) => e.getAttribute("class") === "visually-hidden");
    expect(said?.textContent).toBe("3 new messages in this thread");
    jump.focus();
    jump.click();
    expect(el.scrollTop).toBe(300);
    expect(() => h.root.button("3 new messages")).toThrow();
    expect(view()?.getAttribute("class")).toBe("conversation");
    expect(h.doc.activeElement?.getAttribute("id")).toBe("conversation-title");
    // Scrolling to the bottom by hand clears the button too.
    h.routes[threadUrl(mid(1))] = ok(longer(4));
    el.scrollTop = 0;
    h.feed.push({ thread_id: mid(1) });
    await burstEnds(h);
    expect(h.root.button("1 new message")).toBeDefined();
    el.scrollTop = el.scrollHeight - 100;
    el.dispatch("scroll");
    expect(() => h.root.button("1 new message")).toThrow();
  });

  it("count an event in another channel as unread there and leave the open conversation alone", async () => {
    const h = await open();
    await openThread(h);
    const drawn = messages(h);
    const before = h.calls.length;
    h.feed.push({ channel: "ops/deploy", thread_id: mid(7) });
    await burstEnds(h);
    expect(reads(h, before)).toEqual([]);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
    const ops = items(pane(h, "Channels"))[1]!;
    expect(ops.textContent).toContain("1 unread in ops/deploy");
    expect(messages(h).every((e, i) => e === drawn[i])).toBe(true);
    h.feed.push({ channel: "ops/deploy", thread_id: mid(7) }, { channel: "cos/inbox", thread_id: mid(8) });
    await burstEnds(h);
    expect(badges(h)).toEqual(["22 unread in ops/deploy", "11 unread in cos/inbox"]);
  });

  it("show 99+ above 99 unread", async () => {
    const h = await open();
    h.feed.push(...Array.from({ length: 100 }, () => ({ channel: "cos/inbox", thread_id: mid(8) })));
    await burstEnds(h);
    expect(badges(h)).toEqual(["99+100 unread in cos/inbox"]);
  });

  it("clear a channel's unread count when it is selected", async () => {
    const h = await open();
    h.feed.push({ channel: "ops/deploy" }, { channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["22 unread in ops/deploy"]);
    items(pane(h, "Channels"))[1]!.click();
    await h.settle();
    expect(badges(h)).toEqual([]);
    // Now ops/deploy is in view: its events are seen as they arrive.
    h.feed.push({ channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
  });

  it("never count the person's own events as unread", async () => {
    const h = await open();
    h.feed.push({ channel: "ops/deploy", actor: "alice" }, { channel: "cos/inbox", actor: "alice" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
    h.feed.push({ channel: "ops/deploy", actor: "bob" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
  });

  it("count events in the selected channel as unread while only the channels pane shows (narrow)", async () => {
    const h = await open(boardRoutes(), { narrow: true });
    h.feed.push({ channel: "research/tls" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in research/tls"]);
    items(pane(h, "Channels"))[0]!.click();
    await h.settle();
    expect(badges(h)).toEqual([]);
  });

  it("never reload the channel list per event, and reload it once for a channel it does not list", async () => {
    const h = await open();
    await openThread(h);
    const before = h.calls.length;
    for (let i = 0; i < 4; i++) {
      h.feed.push({ channel: CHANNELS[i % 3]!.path, thread_id: mid(50 + i) });
      await burstEnds(h);
    }
    expect(reads(h, before).filter((u) => u === channelListUrl)).toEqual([]);
    h.routes[channelListUrl] = ok({ channels: [...CHANNELS, { path: "research/rust", thread_count: 1, last_seq: 9 }] });
    h.feed.push({ channel: "research/rust", thread_id: mid(60) }, { channel: "research/rust", thread_id: mid(60) });
    await burstEnds(h);
    expect(reads(h, before).filter((u) => u === channelListUrl)).toHaveLength(1);
    // The new channel is listed, with the events that arrived in it.
    expect(items(pane(h, "Channels")).map((b) => b.textContent)).toContain("research/rust1 thread22 unread in research/rust");
    // ...and further events there do not reload the list again.
    h.feed.push({ channel: "research/rust", thread_id: mid(60) });
    await burstEnds(h);
    expect(reads(h, before).filter((u) => u === channelListUrl)).toHaveLength(1);
  });

  it("coalesce a burst: five events within the window reload the threads and the thread once each", async () => {
    const h = await open();
    await openThread(h);
    const before = h.calls.length;
    h.routes[threadUrl(mid(1))] = ok(longer(5));
    for (let i = 0; i < 5; i++) {
      h.feed.push({ thread_id: mid(1) });
      await h.settle();
      h.timers.advance(COALESCE_MS / 5 - 1);
    }
    await burstEnds(h);
    expect(reads(h, before)).toEqual([threadsUrl("research/tls"), threadUrl(mid(1))]);
    expect(messages(h)).toHaveLength(8);
  });

  it("coalesce a burst with the browser's own timers too, as in production", async () => {
    const real = globalThis.setTimeout;
    const windows: (() => void)[] = [];
    vi.spyOn(globalThis, "setTimeout").mockImplementation(((fn: () => void, ms?: number) => {
      if (ms === COALESCE_MS) {
        windows.push(fn);
        return 0;
      }
      return real(fn, ms);
    }) as typeof setTimeout);
    const h = harness(boardRoutes(), {}, { browserTimers: true });
    h.feed.push({});
    await h.load();
    await openThread(h);
    const before = h.calls.length;
    h.routes[threadUrl(mid(1))] = ok(longer(5));
    for (let i = 0; i < 5; i++) {
      h.feed.push({ thread_id: mid(1) });
      await h.settle();
    }
    expect(reads(h, before)).toEqual([]);
    expect(windows).toHaveLength(1);
    windows[0]!();
    await h.settle();
    expect(reads(h, before)).toEqual([threadsUrl("research/tls"), threadUrl(mid(1))]);
    h.page.dispose();
  });

  it("follow the window width for the unread rule: a narrow window showing channels counts the selected channel", async () => {
    const h = await open();
    h.feed.push({ channel: "research/tls" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
    h.media.set(true);
    h.feed.push({ channel: "research/tls" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in research/tls"]);
    // Wide again: the threads are in view, so the channel's events are seen.
    h.media.set(false);
    await h.settle();
    expect(badges(h)).toEqual([]);
  });

  it("keep the threads in view when a wide window with a selected channel becomes narrow", async () => {
    const h = await open();
    items(pane(h, "Channels"))[1]!.click();
    await h.settle();
    h.media.set(true);
    expect(h.root.descendants().find((e) => e.getAttribute("class") === "panes")?.getAttribute("data-view")).toBe("threads");
    h.feed.push({ channel: "ops/deploy", thread_id: mid(7) });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
  });

  it("stop listening to the window width when the board goes", async () => {
    const h = await open();
    expect(h.media.listeners).toBe(1);
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    expect(h.media.listeners).toBe(0);
  });

  it("keep what is shown, with no alert, when a reload caused by an event fails", async () => {
    const h = await open();
    await openThread(h);
    const drawn = messages(h);
    h.routes[threadUrl(mid(1))] = { status: 500, body: {} };
    h.routes[threadsUrl("research/tls")] = "unreachable";
    h.routes[channelListUrl] = { status: 503, body: {} };
    h.feed.push({ thread_id: mid(1) }, { channel: "research/new", thread_id: mid(60) });
    await burstEnds(h);
    expect(h.root.alerts().filter((a) => a !== "")).toEqual([]);
    expect(messages(h).every((e, i) => e === drawn[i])).toBe(true);
    expect(items(pane(h, "Threads")).length).toBe(2);
    expect(items(pane(h, "Channels")).length).toBe(3);
    // A Refresh asked for by the person still says when it fails.
    await h.click("Refresh");
    expect(h.root.alerts().filter((a) => a !== "").length).toBeGreaterThan(0);
  });

  it("reload the selected channel's threads quietly, merged by id, keeping later pages", async () => {
    const first = Array.from({ length: 50 }, (_, i) => ({ thread_id: mid(i + 1), channel: "research/tls", root_text_preview: `thread ${i + 1}`, reply_count: 0, last_at_ms: 1 }));
    const h = await open(
      boardRoutes({
        [threadsUrl("research/tls")]: ok({ threads: first }),
        [threadsUrl("research/tls", mid(50))]: ok({ threads: [{ ...first[0]!, thread_id: mid(51), root_text_preview: "thread 51" }] }),
      }),
    );
    await h.click("Load more");
    expect(items(pane(h, "Threads"))).toHaveLength(51);
    const fresh = { ...first[9]!, reply_count: 4, root_text_preview: "thread 10" };
    h.routes[threadsUrl("research/tls")] = ok({ threads: [fresh, ...first.filter((t) => t !== first[9])] });
    h.feed.push({ thread_id: mid(10) });
    await h.settle();
    h.timers.advance(COALESCE_MS);
    const threads = pane(h, "Threads");
    // Quiet: not announced as refreshing.
    expect(threads.descendants().find((e) => e.getAttribute("role") === "status")?.textContent).toBe("");
    await h.settle();
    const listed = items(threads);
    expect(listed).toHaveLength(51);
    expect(listed[0]!.textContent).toContain("thread 10");
    expect(listed[0]!.textContent).toContain("4 replies");
    expect(listed[50]!.textContent).toContain("thread 51");
  });

});
