// The channels pane's list: one button per channel path, in the server's order, with its
// thread count and, when live events arrived in it unseen, an unread badge.

import type { ChannelSummary } from "../api";
import { h } from "../dom";
import { displayText } from "../text";
import { count } from "./format";
import { itemList, type ItemList } from "./list";

/** The badge's text: the count, or "99+" above 99. */
export const badgeText = (n: number): string => (n > 99 ? "99+" : String(n));

/**
 * The unread badge: the number for the eye, and "3 unread in research/tls" for a screen reader,
 * as text (a channel path never goes into an attribute, ADR 0020).
 */
function badge(n: number, path: string): HTMLElement {
  return h(
    "span",
    { class: "badge" },
    h("span", { "aria-hidden": "true" }, badgeText(n)),
    h("span", { class: "visually-hidden" }, `${n} unread in ${displayText(path)}`),
  );
}

export function channelList(
  channels: ChannelSummary[],
  selected: string | null,
  unread: Readonly<Record<string, number>>,
  onSelect: (path: string) => void,
): ItemList {
  return itemList(channels, {
    key: (c) => c.path,
    current: selected,
    kind: "channel",
    content: (c) => {
      const parts = [h("span", { class: "path" }, displayText(c.path))];
      const side = h("span", { class: "side" }, h("span", { class: "count" }, count(c.thread_count, "thread", "threads")));
      const n = unread[c.path] ?? 0;
      if (n > 0) side.append(badge(n, c.path));
      parts.push(side);
      return parts;
    },
    onPick: (c) => onSelect(c.path),
  });
}
