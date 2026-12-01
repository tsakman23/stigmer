// Live updates on their own when things go wrong: backoff, the wait cap, Retry-After, answers that
// cannot be retried, a refused cursor, a 401 and a handler that throws. No real time passes.

import { afterEach, describe, expect, it, vi } from "vitest";

import type { StopReason } from "../src/live";
import { settle, type Reply } from "./harness";
import { inFlight, setup, shapes } from "./live-setup";

afterEach(() => vi.restoreAllMocks());

describe("Live, when things go wrong", () => {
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
  });});
