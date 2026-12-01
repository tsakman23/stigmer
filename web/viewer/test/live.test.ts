// Live updates on their own: the request sequence (ADR 0005), backoff, the wait cap, an invalid
// cursor, stop() and a hidden page. A fake feed and fake timers: no real time passes.

import { afterEach, describe, expect, it, vi } from "vitest";

import { Api, type ViewerEvent } from "../src/api";
import { Live, type LiveStatus, type StopReason, type Visibility } from "../src/live";
import { FakeFeed, serverFetch, settle, type FeedRequest, type Reply } from "./harness";
import { FakeTimers } from "./timers";

afterEach(() => vi.restoreAllMocks());

/** A page whose visibility the test sets. */
function page(): Visibility & { set(hidden: boolean): void } {
  let hidden = false;
  const fns = new Set<() => void>();
  return {
    hidden: () => hidden,
    subscribe(fn) {
      fns.add(fn);
      return () => fns.delete(fn);
    },
    set(next) {
      hidden = next;
      for (const fn of fns) fn();
    },
  };
}

function setup(options: { visibility?: Visibility } = {}) {
  const feed = new FakeFeed();
  const { fetchFn, calls } = serverFetch({}, feed);
  const timers = new FakeTimers();
  const seen: ViewerEvent[][] = [];
  const statuses: LiveStatus[] = [];
  const reasons: (StopReason | undefined)[] = [];
  let resyncs = 0;
  const live = new Live(
    new Api("", fetchFn),
    "main",
    {
      onEvents: (e) => void seen.push(e),
      onStatus: (s, reason) => {
        statuses.push(s);
        reasons.push(reason);
      },
      onResync: () => void resyncs++,
    },
    { timers, ...options },
  );
  return { feed, calls, timers, seen, statuses, reasons, live, resyncs: () => resyncs };
}

/** A request as a short string: where it starts and how long it may wait. */
const shape = (r: FeedRequest): string => `${r.fromNow ? "now" : (r.after ?? "start")}/${r.timeoutS}`;
const shapes = (feed: FakeFeed): string[] => feed.requests.map(shape);
/** Requests in flight: sent, not answered, not aborted. */
const inFlight = (feed: FakeFeed): number => feed.requests.filter((r) => !r.answered && !r.aborted).length;

describe("Live", () => {
  it("asks from_now first, then waits in chunks resuming after the last cursor", async () => {
    const t = setup();
    t.feed.push({}, {});
    t.live.start();
    await settle();
    expect(t.statuses).toEqual(["live"]);
    expect(t.calls.map((c) => c.url)).toEqual([
      "/v1/boards/main/events?from_now=true&timeout_s=0",
      "/v1/boards/main/events?after=ev_2&timeout_s=25",
    ]);
    t.feed.push({ channel: "ops" });
    await settle();
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[3]]);
    t.feed.expire();
    await settle();
    // Every request after the first resumes from the newest cursor; none asks from_now again.
    expect(shapes(t.feed)).toEqual(["now/0", "ev_2/25", "ev_3/25", "ev_3/25"]);
    expect(t.calls.slice(1).every((c) => !c.url.includes("from_now"))).toBe(true);
    expect(t.calls[0]!.init.signal).toBeInstanceOf(AbortSignal);
    t.live.stop();
  });

  it("starts from the beginning after from_now finds an empty board, like the SDK", async () => {
    const t = setup();
    t.live.start();
    await settle();
    expect(t.calls.map((c) => c.url)).toEqual([
      "/v1/boards/main/events?from_now=true&timeout_s=0",
      "/v1/boards/main/events?timeout_s=25",
    ]);
    t.feed.push({});
    await settle();
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[1]]);
    expect(shapes(t.feed)).toEqual(["now/0", "start/25", "ev_1/25"]);
    t.live.stop();
  });

  it("reconnects with backoff doubling from 1 s to 30 s, resets it after a success, and misses nothing", async () => {
    const t = setup();
    t.feed.push({});
    t.live.start();
    await settle();
    t.feed.fail("unreachable");
    await settle();
    expect(t.statuses).toEqual(["live", "reconnecting"]);
    // The server stays away for six more tries.
    t.feed.faults.push("unreachable", { status: 503, body: {} }, "unreachable", { status: 502, body: {} }, "unreachable", "unreachable");
    for (const ms of [1_000, 2_000, 4_000, 8_000, 16_000, 30_000]) {
      expect(t.timers.pending).toEqual([ms]);
      t.timers.advance(ms);
      await settle();
    }
    expect(t.timers.pending).toEqual([30_000]);
    // Meanwhile someone posted. The next try catches up from the last cursor, then waits.
    t.feed.push({ channel: "ops" });
    t.timers.advance(30_000);
    await settle();
    expect(t.timers.asked).toEqual([1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]);
    expect(t.statuses).toEqual(["live", "reconnecting", "live"]);
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[2]]);
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/25", ...Array(7).fill("ev_1/0"), "ev_2/25"]);
    // A success resets the backoff.
    t.feed.fail("unreachable");
    await settle();
    expect(t.timers.pending).toEqual([1_000]);
    t.live.stop();
  });

  it("pauses on a refused wait (the server's cap) without retrying, until retry()", async () => {
    const t = setup();
    t.live.start();
    await settle();
    t.feed.fail({ status: 429, body: { error: { code: "rate_limited", message: "too many requests; retry later" } } });
    await settle();
    expect(t.statuses).toEqual(["live", "limited"]);
    expect(t.timers.pending).toEqual([]);
    const sent = t.calls.length;
    t.timers.advance(10 * 60_000);
    await settle();
    expect(t.calls.length).toBe(sent);
    t.live.retry();
    await settle();
    expect(inFlight(t.feed)).toBe(1);
    // The first wait after "limited" is short (1 s): once it is answered, the slot was granted.
    expect(t.feed.requests.at(-1)?.timeoutS).toBe(1);
    t.feed.expire();
    await settle();
    expect(t.statuses).toEqual(["live", "limited", "live"]);
    expect(t.feed.requests.at(-1)?.timeoutS).toBe(25);
    t.live.stop();
  });

  it("asks for a resync and starts from now when the cursor is refused", async () => {
    const t = setup();
    t.feed.push({});
    t.live.start();
    await settle();
    t.feed.fail({ status: 400, body: { error: { code: "invalid_cursor", message: "x" } } });
    await settle();
    expect(t.resyncs()).toBe(1);
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/25", "now/0", "ev_1/0", "ev_1/25"]);
    expect(t.timers.pending).toEqual([]);
    t.live.stop();
  });

  it("stops on an answer that cannot be retried, saying why, and Retry starts again with a new pin", async () => {
    const cases: [Reply, StopReason][] = [
      [{ status: 403, body: { error: { code: "forbidden", message: "x" } } }, "forbidden"],
      [{ status: 404, body: { error: { code: "not_found", message: "x" } } }, "not_found"],
      [{ status: 400, body: { error: { code: "invalid_input", message: "x" } } }, "error"],
      [{ status: 409, body: {} }, "error"],
      [{ status: 200, body: { events: "not a list" } }, "error"],
    ];
    for (const [reply, reason] of cases) {
      const t = setup();
      t.feed.push({});
      t.live.start();
      await settle();
      t.feed.fail(reply);
      await settle();
      const label = JSON.stringify(reply);
      expect(t.statuses, label).toEqual(["live", "stopped"]);
      expect(t.reasons.at(-1), label).toBe(reason);
      expect(t.resyncs(), label).toBe(0);
      expect(t.timers.pending, label).toEqual([]);
      const sent = t.calls.length;
      t.timers.advance(10 * 60_000);
      await settle();
      expect(t.calls.length, label).toBe(sent);
      t.live.retry();
      await settle();
      expect(shapes(t.feed).slice(-3), label).toEqual(["now/0", "ev_1/0", "ev_1/25"]);
      expect(t.statuses.at(-1), label).toBe("live");
      t.live.stop();
    }
  });

  it("treats a 429 on a read that does not wait as an outage, not the cap, honouring Retry-After up to 30 s", async () => {
    const t = setup();
    t.feed.faults.push(
      { status: 429, body: {} },
      { status: 429, body: {}, headers: { "retry-after": "7" } },
      { status: 429, body: {}, headers: { "retry-after": "120" } },
    );
    t.live.start();
    await settle();
    expect(t.statuses).toEqual(["reconnecting"]);
    expect(t.timers.pending).toEqual([1_000]);
    t.timers.advance(1_000);
    await settle();
    expect(t.timers.pending).toEqual([7_000]);
    t.timers.advance(7_000);
    await settle();
    expect(t.timers.pending).toEqual([30_000]);
    t.timers.advance(30_000);
    await settle();
    expect(t.statuses).toEqual(["reconnecting", "live"]);
    expect(t.statuses).not.toContain("limited");
    t.live.stop();
  });

  it("stays paused through a Retry while the server is still full, and leaves it only when a wait is accepted", async () => {
    const t = setup();
    t.live.start();
    await settle();
    const full = { status: 429, body: { error: { code: "rate_limited", message: "x" } } };
    t.feed.fail(full);
    await settle();
    expect(t.statuses).toEqual(["live", "limited"]);
    // Still full: the read that does not wait succeeds, the wait is refused again.
    t.feed.faults.push({ status: 200, body: { events: [], cursor: null, timed_out: false } }, full);
    t.live.retry();
    await settle();
    expect(t.statuses).toEqual(["live", "limited"]);
    // A slot is free: the catch-up alone keeps "limited"; the accepted wait makes it live.
    t.live.retry();
    await settle();
    expect(t.statuses).toEqual(["live", "limited"]);
    expect(t.feed.open).toHaveLength(1);
    t.feed.expire();
    await settle();
    expect(t.statuses).toEqual(["live", "limited", "live"]);
    t.live.stop();
  });

  it("stops and reports when a handler throws, without the event data", async () => {
    const t = setup();
    t.live.handlers.onEvents = () => {
      throw new Error("secret event text");
    };
    t.live.start();
    await settle();
    t.feed.push({});
    await settle();
    expect(t.statuses).toEqual(["live", "stopped"]);
    expect(t.reasons.at(-1)).toBe("error");
    expect(inFlight(t.feed)).toBe(0);
    expect(t.timers.pending).toEqual([]);
  });

  it("stops: aborts the pending wait, cancels a retry, and calls no handler afterwards", async () => {
    const t = setup();
    t.live.start();
    await settle();
    expect(inFlight(t.feed)).toBe(1);
    t.live.stop();
    await settle();
    expect(t.feed.requests.at(-1)?.aborted).toBe(true);
    expect(inFlight(t.feed)).toBe(0);
    t.feed.push({});
    await settle();
    expect(t.seen).toEqual([]);
    expect(t.statuses).toEqual(["live"]);
    // Stopped while waiting to retry: the retry never happens.
    const u = setup();
    u.live.start();
    await settle();
    u.feed.fail("unreachable");
    await settle();
    u.live.stop();
    const sent = u.calls.length;
    expect(u.timers.pending).toEqual([]);
    u.timers.advance(60_000);
    await settle();
    expect(u.calls.length).toBe(sent);
    expect(u.statuses).toEqual(["live", "reconnecting"]);
    // start() after stop() does nothing.
    u.live.start();
    await settle();
    expect(u.calls.length).toBe(sent);
  });

  it("drops an answer that lands after stop()", async () => {
    const t = setup();
    t.live.start();
    t.live.stop();
    await settle();
    expect(t.statuses).toEqual([]);
    expect(t.seen).toEqual([]);
  });

  it("frees the wait while the page is hidden, then catches up and waits again", async () => {
    const vis = page();
    const t = setup({ visibility: vis });
    t.feed.push({});
    t.live.start();
    await settle();
    vis.set(true);
    await settle();
    expect(t.feed.requests.at(-1)?.aborted).toBe(true);
    expect(inFlight(t.feed)).toBe(0);
    expect(t.statuses).toEqual(["live"]);
    // Posted while hidden: nothing is asked for until the page shows again.
    t.feed.push({}, {});
    t.timers.advance(60_000);
    await settle();
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/25"]);
    vis.set(false);
    await settle();
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/25", "ev_1/0", "ev_3/25"]);
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[2, 3]]);
    expect(t.statuses).toEqual(["live"]);
    t.live.stop();
  });

  it("pins its start on a hidden page but waits only once it is shown, missing nothing", async () => {
    const vis = page();
    vis.set(true);
    const t = setup({ visibility: vis });
    t.feed.push({});
    await t.live.pin();
    t.live.start();
    t.feed.push({}, {});
    await settle();
    // The pin was read; no wait was sent while hidden.
    expect(shapes(t.feed)).toEqual(["now/0"]);
    expect(t.feed.requests.some((r) => r.timeoutS > 0)).toBe(false);
    vis.set(false);
    await settle();
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/0", "ev_3/25"]);
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[2, 3]]);
    t.live.stop();
  });

  it("resumes from the pinned cursor, so events between the pin and start() are delivered", async () => {
    const t = setup();
    t.feed.push({});
    await t.live.pin();
    // The page reads its lists here; meanwhile someone posts.
    t.feed.push({ channel: "ops" });
    t.live.start();
    await settle();
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/0", "ev_2/25"]);
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[2]]);
    t.live.stop();
  });

  it("pins from the beginning on an empty board, like the SDK", async () => {
    const t = setup();
    await t.live.pin();
    t.feed.push({});
    t.live.start();
    await settle();
    expect(shapes(t.feed)).toEqual(["now/0", "start/0", "ev_1/25"]);
    expect(t.seen.map((b) => b.map((e) => e.seq))).toEqual([[1]]);
    t.live.stop();
  });

  it("on a refused cursor pins again first, then asks for the resync, then resumes from the new pin", async () => {
    const order: string[] = [];
    const t = setup();
    t.feed.push({});
    t.live.start();
    await settle();
    const resync = t.live.handlers.onResync;
    t.live.handlers.onResync = () => {
      order.push(`resync after ${t.feed.requests.length} requests, last answered: ${t.feed.requests.at(-1)?.answered}`);
      resync();
    };
    t.feed.fail({ status: 400, body: { error: { code: "invalid_cursor", message: "x" } } });
    t.feed.push({});
    await settle();
    expect(order).toEqual(["resync after 3 requests, last answered: true"]);
    expect(shapes(t.feed)).toEqual(["now/0", "ev_1/25", "now/0", "ev_2/0", "ev_2/25"]);
    t.live.stop();
  });

  it("keeps exactly one request in flight through retries, visibility changes and errors", async () => {
    const vis = page();
    const t = setup({ visibility: vis });
    let most = 0;
    const check = async (): Promise<void> => {
      await settle();
      most = Math.max(most, inFlight(t.feed));
    };
    t.live.start();
    t.live.start();
    await check();
    t.live.retry();
    await check();
    t.live.retry();
    await check();
    vis.set(false);
    await check();
    vis.set(true);
    vis.set(false);
    await check();
    t.feed.fail("unreachable");
    t.live.retry();
    await check();
    t.feed.push({});
    await check();
    expect(most).toBe(1);
    expect(inFlight(t.feed)).toBe(1);
    t.live.stop();
  });

  it("stops on a 401, reporting it as signed out: no retry", async () => {
    const t = setup();
    t.live.start();
    await settle();
    t.feed.fail({ status: 401, body: { error: { code: "unauthorized", message: "x" } } });
    await settle();
    expect(t.statuses).toEqual(["live", "stopped"]);
    expect(t.reasons.at(-1)).toBe("signed_out");
    expect(t.timers.pending).toEqual([]);
    expect(inFlight(t.feed)).toBe(0);
  });
});
