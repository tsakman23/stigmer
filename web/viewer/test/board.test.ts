import { describe, expect, it } from "vitest";

import { mergeThreads } from "../src/board";
import { summary } from "./board-fixtures";

describe("mergeThreads", () => {
  it("appends new threads and updates ones already listed in place", () => {
    const listed = [summary(1), summary(2), summary(3)];
    const page = [summary(2, { reply_count: 7 }), summary(4), summary(4)];
    const merged = mergeThreads(listed, page);
    expect(merged.map((t) => t.thread_id)).toEqual([1, 2, 3, 4].map((n) => summary(n).thread_id));
    expect(merged[1]!.reply_count).toBe(7);
  });
});
