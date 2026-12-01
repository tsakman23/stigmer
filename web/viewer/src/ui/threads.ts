// The threads pane's list: one button per thread, most recent first, with the root's preview
// (clamped to two lines by the stylesheet, never cut here), the reply count and the last
// activity. A thread from a channel below the selected one names its channel.

import type { ThreadSummary } from "../api";
import { h } from "../dom";
import { displayText } from "../text";
import { count, type ItemList } from "./channels";
import { timeLabel } from "./message";

export function threadList(
  threads: ThreadSummary[],
  channel: string | null,
  openId: string | null,
  onOpen: (id: string) => void,
): ItemList {
  const buttons = new Map<string, HTMLButtonElement>();
  const list = h(
    "ul",
    { class: "items" },
    ...threads.map((t) => {
      const props: Record<string, string> = { type: "button", class: "item thread" };
      if (t.thread_id === openId) props["aria-current"] = "true";
      const meta = h("span", { class: "meta" });
      if (t.channel !== channel) meta.append(h("span", { class: "path" }, displayText(t.channel)));
      meta.append(h("span", null, count(t.reply_count, "reply", "replies")), timeLabel(t.last_at_ms));
      const button = h(
        "button",
        props,
        h("span", { class: "preview" }, displayText(t.root_text_preview)),
        meta,
      ) as HTMLButtonElement;
      button.addEventListener("click", () => onOpen(t.thread_id));
      buttons.set(t.thread_id, button);
      return h("li", null, button);
    }),
  );
  return { list, buttons };
}
