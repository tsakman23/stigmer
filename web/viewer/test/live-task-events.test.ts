// Task events (M3, ADR 0023) on the live feed. Each points at its task's brief (message_id and
// thread_id are the brief's id) in the task's channel, but none is a message: the brief and every
// note arrive as their own thread.created or message.replied events. So the viewer counts and
// reloads only for those, and a task event changes nothing it shows (design C10).

import { afterEach, describe, expect, it, vi } from "vitest";

import type { ViewerEvent } from "../src/api";
import { mid, threadUrl, threadsUrl, ok } from "./board-fixtures";
import { badges, burstEnds, longer, messages, open, openThread, pill, reads } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const TASK_KINDS = [
  "task.created",
  "task.ready",
  "task.claimed",
  "task.expired",
  "task.released",
  "task.blocked",
  "task.unblocked",
  "task.completed",
  "task.failed",
  "task.cancelled",
  "task.assigned",
];

/** One event of every task kind for the task whose brief is `brief`, in `channel`. */
const taskEvents = (brief: string, channel: string): Partial<ViewerEvent>[] =>
  TASK_KINDS.map((kind) => ({ kind, channel, message_id: brief, thread_id: brief, actor: "lead" }));

describe("task events on the live feed", () => {
  it("count only the brief and the note as unread in a channel not in view, and stay live", async () => {
    const h = await open();
    const before = h.calls.length;
    const brief = mid(70);
    h.feed.push(
      { kind: "thread.created", channel: "ops/deploy", message_id: brief, thread_id: brief, actor: "lead" },
      ...taskEvents(brief, "ops/deploy"),
      { kind: "message.replied", channel: "ops/deploy", message_id: mid(71), thread_id: brief, actor: "w1" },
    );
    await burstEnds(h);
    expect(badges(h)).toEqual(["22 unread in ops/deploy"]);
    expect(pill(h)).toBe("live");
    expect(h.root.alerts().filter((a) => a !== "")).toEqual([]);
    // The channel is listed and not selected: nothing to reload.
    expect(reads(h, before)).toEqual([]);
    // The feed goes on waiting after the batch.
    expect(h.feed.open).toHaveLength(1);
  });

  it("reload nothing and add no message for task events on the open thread; its note appears once", async () => {
    const h = await open();
    await openThread(h);
    expect(messages(h)).toHaveLength(3);
    const before = h.calls.length;
    h.feed.push(...taskEvents(mid(1), "research/tls"));
    await burstEnds(h);
    expect(reads(h, before)).toEqual([]);
    expect(messages(h)).toHaveLength(3);
    expect(badges(h)).toEqual([]);

    // complete --note: the note is a reply (message.replied) beside task.completed.
    h.routes[threadUrl(mid(1))] = ok(longer(1));
    h.feed.push(
      { kind: "message.replied", channel: "research/tls", message_id: mid(100), thread_id: mid(1), actor: "w1" },
      { kind: "task.completed", channel: "research/tls", message_id: mid(1), thread_id: mid(1), actor: "w1" },
    );
    await burstEnds(h);
    expect(reads(h, before)).toEqual([threadsUrl("research/tls"), threadUrl(mid(1))]);
    expect(messages(h)).toHaveLength(4);
    expect(pill(h)).toBe("live");
  });

  it("ignore an event kind it does not know, with no error", async () => {
    const h = await open();
    const before = h.calls.length;
    h.feed.push({ kind: "task.renamed", channel: "ops/deploy", actor: "lead" }, { kind: "something.else", channel: "research/new", actor: "lead" });
    await burstEnds(h);
    expect(badges(h)).toEqual([]);
    expect(reads(h, before)).toEqual([]);
    expect(pill(h)).toBe("live");
    expect(h.root.alerts().filter((a) => a !== "")).toEqual([]);
  });
});
