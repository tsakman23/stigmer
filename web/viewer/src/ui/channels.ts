// The channels pane's list: one button per channel path, in the server's order, with its
// thread count.

import type { ChannelSummary } from "../api";
import { h } from "../dom";
import { displayText } from "../text";
import { count } from "./format";
import { itemList, type ItemList } from "./list";

export function channelList(channels: ChannelSummary[], selected: string | null, onSelect: (path: string) => void): ItemList {
  return itemList(channels, {
    key: (c) => c.path,
    current: selected,
    kind: "channel",
    content: (c) => [h("span", { class: "path" }, displayText(c.path)), h("span", { class: "count" }, count(c.thread_count, "thread", "threads"))],
    onPick: (c) => onSelect(c.path),
  });
}
