// Long threads read in pages (ADR 0025): the conversation opens at the newest replies, "Show
// earlier messages" reads the page before them, and live replies append, with every message
// drawn once and in log order.

import { afterEach, describe, expect, it, vi } from "vitest";

import type { Message, ThreadPage } from "../src/api";
import { MESSAGE_PAGE } from "../src/board";
import { boardRoutes, message, mid, ok, threadUrl } from "./board-fixtures";
import type { Routes } from "./harness";
import { burstEnds, messages, open, openThread, pane, reads } from "./live-helpers";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const ID = mid(1);
const cursor = (seq: number): string => `ev_${seq}`;
const reply = (seq: number): Message => message({ id: mid(1000 + seq), text: `reply at ${seq}`, seq });
const ROOT = message({ id: ID, text: "the root", seq: 1 });

/** A page as the server answers it, from the thread's replies `all` (ascending seq). */
function page(all: Message[], replies: Message[]): ThreadPage {
  const first = replies[0];
  const last = replies.at(-1);
  return {
    root: ROOT,
    replies,
    has_more_before: first !== undefined && all[0]!.seq < first.seq,
    has_more_after: last !== undefined && all.at(-1)!.seq > last.seq,
    ...(last === undefined ? {} : { next_after: cursor(last.seq), prev_before: cursor(first!.seq) }),
  };
}

/** Routes serving a thread of replies at seqs 2..=`lastSeq`: the newest page and every page before a reply. */
function threadRoutes(lastSeq: number): Routes {
  const all = Array.from({ length: lastSeq - 1 }, (_, i) => reply(i + 2));
  const routes: Routes = { [threadUrl(ID)]: ok(page(all, all.slice(-MESSAGE_PAGE))) };
  for (const r of all) {
    const older = all.filter((m) => m.seq < r.seq);
    routes[`GET /v1/boards/main/threads/${ID}?before=${cursor(r.seq)}&limit=${MESSAGE_PAGE}`] = ok(page(all, older.slice(-MESSAGE_PAGE)));
  }
  return routes;
}

describe("a thread longer than a page", () => {
  it("opens at the newest replies, pages back with before, and appends live replies, each once and in order", async () => {
    const h = await open(boardRoutes(threadRoutes(451)));
    await openThread(h);
    const drawn = (): number[] =>
      pane(h, "Conversation")
        .descendants()
        .filter((e) => e.getAttribute("class") === "seq")
        .map((e) => Number(e.textContent.slice(1)));
    const range = (from: number, to: number): number[] => Array.from({ length: to - from + 1 }, (_, i) => from + i);

    // The first read asks for the newest replies, not the first page; the root waits above them.
    expect(reads(h).filter((u) => u.includes("/threads/"))).toEqual([threadUrl(ID)]);
    expect(drawn()).toEqual(range(252, 451));
    expect(pane(h, "Conversation").textContent).not.toContain("the root");

    const before = h.calls.length;
    h.root.button("Show earlier messages").click();
    await h.settle();
    expect(reads(h, before)).toEqual([`GET /v1/boards/main/threads/${ID}?before=ev_252&limit=200`]);
    expect(drawn()).toEqual(range(52, 451));

    // Two live replies: the newest page reaches back to what is held, so they are appended.
    Object.assign(h.routes, threadRoutes(453));
    h.feed.push({ thread_id: ID }, { thread_id: ID });
    await burstEnds(h);
    expect(drawn()).toEqual(range(52, 453));

    h.root.button("Show earlier messages").click();
    await h.settle();
    expect(drawn()).toEqual(range(1, 453));
    expect(pane(h, "Conversation").textContent).toContain("the root");
    expect(() => h.root.button("Show earlier messages")).toThrow();
    expect(messages(h)).toHaveLength(453);
  });

  it("reads a short thread as before: one read of the newest page, every message, no button", async () => {
    const h = await open(boardRoutes(threadRoutes(11)));
    await openThread(h);
    expect(messages(h)).toHaveLength(11);
    expect(pane(h, "Conversation").textContent).toContain("the root");
    expect(() => h.root.button("Show earlier messages")).toThrow();
  });
});
