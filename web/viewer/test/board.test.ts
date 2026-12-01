import { describe, expect, it } from "vitest";

import type { Api } from "../src/api";
import { BoardState, mergeThreads } from "../src/board";
import { summary } from "./board-fixtures";
import { FakeFeed } from "./harness";
import { FakeTimers } from "./timers";

describe("mergeThreads", () => {
  it("appends new threads and updates ones already listed in place", () => {
    const listed = [summary(1), summary(2), summary(3)];
    const page = [summary(2, { reply_count: 7 }), summary(4), summary(4)];
    const merged = mergeThreads(listed, page);
    expect(merged.map((t) => t.thread_id)).toEqual([1, 2, 3, 4].map((n) => summary(n).thread_id));
    expect(merged[1]!.reply_count).toBe(7);
  });
});

describe("BoardState.applyEvents", () => {
  it("counts a replayed event once: the feed may deliver an event again after a pin", () => {
    const board = new BoardState({} as Api, "main", { me: "dana", timers: new FakeTimers() });
    const feed = new FakeFeed();
    const events = feed.push({ channel: "ops" }, { channel: "ops" });
    board.applyEvents(events);
    board.applyEvents(events);
    board.applyEvents([events[1]!]);
    expect(board.snapshot.unread).toEqual({ ops: 2 });
  });
});
