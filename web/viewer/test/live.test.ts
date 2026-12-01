// Live updates on their own: the request sequence (ADR 0005), the pin, stop() and a hidden page.
// A fake feed and fake timers: no real time passes.

import { afterEach, describe, expect, it, vi } from "vitest";

import { settle } from "./harness";
import { inFlight, page, setup, shapes } from "./live-setup";

afterEach(() => vi.restoreAllMocks());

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
});
