// Live updates in the whole app: events reload only what they touch, new messages keep the
// reader's place, unread badges, the header's status, and when the feed starts and stops.

import { afterEach, describe, expect, it, vi } from "vitest";

import type { Thread } from "../src/api";
import { COALESCE_MS } from "../src/board";
import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { CHANNELS, THREAD, boardRoutes, channelListUrl, message, mid, ok, threadUrl, threadsUrl } from "./board-fixtures";
import type { FakeElement } from "./fake-dom";
import { WHOAMI_LOCAL } from "./fixtures";
import { harness, held, type Harness, type Routes } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function open(routes: Routes = boardRoutes(), options: { narrow?: boolean; saved?: Record<string, string> } = {}): Promise<Harness> {
  const h = harness(routes, options.saved ?? {}, { narrow: options.narrow ?? false });
  h.feed.push({ channel: "research/tls" });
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
const urls = (h: Harness, since = 0): string[] => h.calls.slice(since).map((c) => c.method + " " + c.url);
const reads = (h: Harness, since = 0): string[] => urls(h, since).filter((u) => !u.includes("/events"));
const badges = (h: Harness): string[] =>
  pane(h, "Channels")
    .descendants()
    .filter((e) => e.getAttribute("class") === "badge")
    .map((e) => e.textContent);
const messages = (h: Harness): FakeElement[] => pane(h, "Conversation").descendants().filter((e) => e.getAttribute("class") === "message");
const pill = (h: Harness): string => h.root.descendants().find((e) => e.getAttribute("class") === "live-status")?.textContent ?? "";

/** Lets the coalescing window pass and the reloads it starts finish. */
async function burstEnds(h: Harness): Promise<void> {
  await h.settle();
  h.timers.advance(COALESCE_MS);
  await h.settle();
}

/** THREAD with `n` more replies. */
function longer(n: number): Thread {
  const extra = Array.from({ length: n }, (_, i) => message({ id: mid(100 + i), author: "agent-c", text: `new ${i + 1}`, seq: 20 + i }));
  return { ...THREAD, replies: [...THREAD.replies, ...extra] };
}

/** Gives the conversation pane a scroll position: 50 px per message, a 100 px window. */
function scrollable(h: Harness, top: "bottom" | number) {
  const el = pane(h, "Conversation") as FakeElement & { scrollTop: number; scrollHeight: number; clientHeight: number };
  Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => 50 * messages(h).length });
  el.clientHeight = 100;
  el.scrollTop = top === "bottom" ? el.scrollHeight - 100 : top;
  return el;
}

async function openThread(h: Harness): Promise<void> {
  items(pane(h, "Threads"))[0]!.click();
  await h.settle();
}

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

  it("say reconnecting when the server goes away, then live again, catching up what was missed", async () => {
    const h = await open();
    expect(pill(h)).toBe("live");
    h.feed.fail("unreachable");
    await h.settle();
    expect(pill(h)).toBe("reconnecting");
    h.feed.push({ channel: "ops/deploy" });
    h.timers.advance(1_000);
    await burstEnds(h);
    expect(pill(h)).toBe("live");
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
  });

  it("reconnect at once on Refresh while reconnecting", async () => {
    const h = await open();
    h.feed.fail("unreachable");
    h.feed.faults.push("unreachable");
    await h.settle();
    h.timers.advance(1_000);
    await h.settle();
    expect(h.timers.pending).toEqual([2_000]);
    await h.click("Refresh");
    expect(pill(h)).toBe("live");
    expect(h.timers.pending).toEqual([]);
  });

  it("say paused when the server refuses the wait, with a Retry that works and no retry loop", async () => {
    const h = await open();
    h.feed.fail({ status: 429, body: { error: { code: "rate_limited", message: "too many requests; retry later" } } });
    await h.settle();
    expect(pill(h)).toBe(MESSAGES.limited);
    expect(pill(h)).toBe("paused: too many open waits");
    const before = h.calls.length;
    h.timers.advance(60 * 60_000);
    await h.settle();
    expect(h.calls.length).toBe(before);
    const retry = h.root.button("Retry");
    retry.focus();
    await h.click("Retry");
    // The first wait is short; once the server answers it, a slot was granted.
    h.feed.expire();
    await h.settle();
    expect(pill(h)).toBe("live");
    expect(() => h.root.button("Retry")).toThrow();
    expect(h.doc.activeElement?.getAttribute("id")).toBe("screen-title");
    expect(h.feed.open).toHaveLength(1);
  });

  it("stay paused, with no flip to live and no new announcement, when Retry finds the server still full", async () => {
    const h = await open();
    const full = { status: 429, body: { error: { code: "rate_limited", message: "too many requests; retry later" } } };
    h.feed.fail(full);
    await h.settle();
    const pillEl = h.root.descendants().find((e) => e.getAttribute("class") === "live-pill")!;
    const states = vi.spyOn(pillEl, "setAttribute");
    const retry = h.root.button("Retry");
    retry.focus();
    h.feed.faults.push({ status: 200, body: { events: [], cursor: "ev_1", timed_out: false } }, full);
    await h.click("Retry");
    expect(pill(h)).toBe(MESSAGES.limited);
    expect(states.mock.calls).toEqual([]);
    expect(h.root.button("Retry")).toBe(retry);
    expect(h.doc.activeElement).toBe(retry);
  });

  it("stop on an answer that cannot be retried, say why, and start again on Retry", async () => {
    const cases = [
      [403, MESSAGES.stoppedForbidden],
      [404, MESSAGES.stoppedNotFound],
      [400, MESSAGES.stoppedOther],
    ] as const;
    for (const [status, note] of cases) {
      const h = await open();
      h.feed.fail({ status, body: { error: { code: status === 400 ? "invalid_input" : "x", message: "x" } } });
      await h.settle();
      expect(pill(h), String(status)).toBe(MESSAGES.stopped + note);
      const before = h.calls.length;
      h.timers.advance(60 * 60_000);
      await h.settle();
      expect(h.calls.length, String(status)).toBe(before);
      await h.click("Retry");
      expect(urls(h, before)[0], String(status)).toBe("GET /v1/boards/main/events?from_now=true&timeout_s=0");
      expect(pill(h), String(status)).toBe("live");
      expect(() => h.root.button("Retry")).toThrow();
      vi.unstubAllGlobals();
    }
  });

  it("show no pill and stop when a 401 comes with no session to end (local mode)", async () => {
    const h = harness(
      { "GET /v1/whoami": ok(WHOAMI_LOCAL), [channelListUrl]: ok({ channels: CHANNELS }), [threadsUrl("research/tls")]: ok({ threads: [] }) },
      { [LOCAL_NAME_KEY]: "bob" },
    );
    await h.load();
    expect(pill(h)).toBe("live");
    h.feed.fail({ status: 401, body: { error: { code: "unauthorized", message: "x" } } });
    await h.settle();
    expect(pill(h)).toBe("");
    expect(h.root.descendants().find((e) => e.getAttribute("class") === "live-pill")?.getAttribute("data-state")).toBe("none");
    expect(() => h.root.button("Retry")).toThrow();
    h.timers.advance(60_000);
    await h.settle();
    expect(h.feed.open).toEqual([]);
  });

  it("resync on a refused cursor: pin again, then reload the lists, then resume from the new pin", async () => {
    const h = await open();
    const before = h.calls.length;
    h.feed.fail({ status: 400, body: { error: { code: "invalid_cursor", message: "x" } } });
    await h.settle();
    const after = urls(h, before);
    expect(after.filter((u) => u.includes("/events"))).toEqual([
      "GET /v1/boards/main/events?from_now=true&timeout_s=0",
      "GET /v1/boards/main/events?after=ev_1&timeout_s=0",
      "GET /v1/boards/main/events?after=ev_1&timeout_s=25",
    ]);
    expect(after.indexOf("GET /v1/boards/main/events?from_now=true&timeout_s=0")).toBeLessThan(after.indexOf(channelListUrl));
    expect(after).toEqual(expect.arrayContaining([channelListUrl, threadsUrl("research/tls")]));
  });

  it("go back to sign-in once on a 401 during a wait, and stop waiting", async () => {
    const h = await open();
    const ended: number[] = [];
    h.store.subscribe((p) => {
      if (p.kind === "signed-out" && p.notice === MESSAGES.sessionEnded) ended.push(1);
    });
    h.feed.fail({ status: 401, body: { error: { code: "unauthorized", message: "x" } } });
    await h.settle();
    expect(ended).toEqual([1]);
    expect(h.root.byId("token")).toBeDefined();
    const before = h.calls.length;
    h.timers.advance(60_000);
    await h.settle();
    expect(h.calls.length).toBe(before);
    expect(h.feed.open).toEqual([]);
  });

  it("free the wait while the tab is hidden and catch up when it is shown again", async () => {
    const h = await open();
    h.doc.visibilityState = "hidden";
    h.doc.dispatch("visibilitychange");
    await h.settle();
    expect(h.feed.open).toEqual([]);
    expect(h.feed.requests.at(-1)?.aborted).toBe(true);
    expect(pill(h)).toBe("live");
    h.feed.push({ channel: "ops/deploy" });
    await h.settle();
    h.doc.visibilityState = "visible";
    h.doc.dispatch("visibilitychange");
    await burstEnds(h);
    const events = urls(h).filter((u) => u.includes("/events"));
    expect(events.slice(-2)).toEqual(["GET /v1/boards/main/events?after=ev_1&timeout_s=0", "GET /v1/boards/main/events?after=ev_2&timeout_s=25"]);
    expect(badges(h)).toEqual(["11 unread in ops/deploy"]);
    // The session check on return found the same session: the board was not rebuilt.
    expect(urls(h).filter((u) => u === channelListUrl)).toHaveLength(1);
    expect(h.feed.open).toHaveLength(1);
  });

  it("stop on sign-out, and keep one wait per board", async () => {
    const h = await open();
    expect(h.feed.open).toHaveLength(1);
    h.routes["DELETE /v1/session"] = { status: 204 };
    await h.click("Sign out");
    expect(h.feed.open).toEqual([]);
    expect(h.feed.requests.at(-1)?.aborted).toBe(true);
  });

  it("stop when the page is disposed (unloaded)", async () => {
    const h = await open();
    h.page.dispose();
    await h.settle();
    expect(h.feed.open).toEqual([]);
    h.feed.push({ channel: "ops/deploy" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
  });

  it("works the same in local mode, counting the chosen name's events as one's own", async () => {
    const h = harness(
      {
        "GET /v1/whoami": ok(WHOAMI_LOCAL),
        [channelListUrl]: ok({ channels: CHANNELS }),
        [threadsUrl("research/tls")]: ok({ threads: [] }),
      },
      { [LOCAL_NAME_KEY]: "bob" },
    );
    await h.load();
    expect(pill(h)).toBe("live");
    expect(h.feed.open).toHaveLength(1);
    h.feed.push({ channel: "ops/deploy", actor: "bob" }, { channel: "cos/inbox", actor: "agent-a" });
    await burstEnds(h);
    expect(badges(h)).toEqual(["11 unread in cos/inbox"]);
  });

  it("do not wait before a channel list has loaded", async () => {
    const h = harness(boardRoutes({ [channelListUrl]: "unreachable" }));
    await h.load();
    expect(urls(h).filter((u) => u.includes("/events"))).toEqual(["GET /v1/boards/main/events?from_now=true&timeout_s=0"]);
    expect(pill(h)).toBe("");
    h.routes[channelListUrl] = ok({ channels: CHANNELS });
    await h.click("Try again");
    expect(h.feed.open).toHaveLength(1);
  });

  it("select the first channel when the first event lands on an empty board", async () => {
    const h = await open(boardRoutes({ [channelListUrl]: ok({ channels: [] }) }));
    h.routes[channelListUrl] = ok({ channels: CHANNELS });
    h.feed.push({ channel: "research/tls" });
    await burstEnds(h);
    expect(items(pane(h, "Channels"))).toHaveLength(3);
    expect(items(pane(h, "Threads")).length).toBeGreaterThan(0);
  });

  it("show a channel name from an event as text only", async () => {
    const markup = "<img src=x onerror=alert(1)>";
    const h = await open();
    h.routes[channelListUrl] = ok({ channels: [...CHANNELS, { path: markup, thread_count: 1, last_seq: 2 }] });
    h.feed.push({ channel: markup });
    await burstEnds(h);
    expect(badges(h)).toEqual([`11 unread in ${markup}`]);
    expect(h.doc.created.some((e) => e.tagName === "img")).toBe(false);
    expect(h.doc.created.some((e) => [...e.attributes.values()].some((v) => v.includes("onerror")))).toBe(false);
  });
});
