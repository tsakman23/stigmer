// Live updates in the whole app, the feed's side: the header's status (live, reconnecting,
// paused, stopped), resync, and when the feed starts and stops.

import { afterEach, describe, expect, it, vi } from "vitest";

import { LOCAL_NAME_KEY } from "../src/local-name";
import { MESSAGES } from "../src/messages";
import { CHANNELS, boardRoutes, channelListUrl, ok, threadsUrl } from "./board-fixtures";
import { WHOAMI_LOCAL } from "./fixtures";
import { harness } from "./harness";
import { badges, burstEnds, items, open, pane, pill, urls } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the live status", () => {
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
