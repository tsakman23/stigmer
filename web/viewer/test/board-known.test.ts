// BoardState remembers the messages this page posted, so their own live events reload nothing,
// but only the newest KNOWN_POSTS of them: a page left open for days does not grow without end.

import { describe, expect, it, vi } from "vitest";

import type { Api } from "../src/api";
import { BoardState, COALESCE_MS, KNOWN_POSTS } from "../src/board";
import { message, mid } from "./board-fixtures";
import { FakeFeed } from "./harness";
import { FakeTimers } from "./timers";

describe("BoardState's own posts", () => {
  it("forgets the oldest beyond KNOWN_POSTS, whose event then reloads as anyone's would", async () => {
    const channelList = vi.fn(async () => [{ path: "a", thread_count: 1, last_seq: 1 }]);
    const api = { channelList, threads: async () => [] } as unknown as Api;
    const timers = new FakeTimers();
    const board = new BoardState(api, "main", { timers });
    await board.loadChannels();
    expect(channelList).toHaveBeenCalledTimes(1);
    const posted = Array.from({ length: KNOWN_POSTS + 1 }, (_, i) => message({ id: mid(5000 + i), thread_id: mid(5000 + i), channel: "zzz", seq: i + 1 }));
    for (const m of posted) board.posted(m);
    const feed = new FakeFeed();
    const eventFor = (n: number) => feed.push({ message_id: posted[n]!.id, thread_id: posted[n]!.id, channel: "zzz" });
    // The newest is remembered: its event names a channel not listed, yet nothing reloads.
    board.applyEvents(eventFor(KNOWN_POSTS));
    timers.advance(COALESCE_MS);
    await Promise.resolve();
    expect(channelList).toHaveBeenCalledTimes(1);
    // The oldest was forgotten: its event reloads the channel list.
    board.applyEvents(eventFor(0));
    timers.advance(COALESCE_MS);
    await Promise.resolve();
    expect(channelList).toHaveBeenCalledTimes(2);
  });
});
