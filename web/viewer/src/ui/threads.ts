// The threads pane's list: one button per thread, most recent first, with the root's preview
// (clamped to two lines by the stylesheet, never cut here), the reply count and the last
// activity. A thread from a channel below the selected one names its channel.

import type { ThreadSummary } from "../api";
import { h } from "../dom";
import { displayText } from "../text";
import { count, timeLabel } from "./format";
import { itemList, type ItemList } from "./list";

export function threadList(
  threads: ThreadSummary[],
  channel: string | null,
  openId: string | null,
  onOpen: (thread: ThreadSummary) => void,
): ItemList {
  return itemList(threads, {
    key: (t) => t.thread_id,
    current: openId,
    kind: "thread",
    content: (t) => {
      const meta = h("span", { class: "meta" });
      if (t.channel !== channel) meta.append(h("span", { class: "path" }, displayText(t.channel)));
      meta.append(h("span", null, count(t.reply_count, "reply", "replies")), timeLabel(t.last_at_ms));
      return [h("span", { class: "preview" }, displayText(t.root_text_preview)), meta];
    },
    onPick: onOpen,
  });
}
