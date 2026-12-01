// The channels pane's list: one button per channel path, in the server's order, with its
// thread count. The selected one carries aria-current.

import type { ChannelSummary } from "../api";
import { h } from "../dom";
import { displayText } from "../text";

export type ItemList = { list: HTMLElement; buttons: Map<string, HTMLButtonElement> };

/** "1 thread", "3 threads". */
export const count = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

export function channelList(channels: ChannelSummary[], selected: string | null, onSelect: (path: string) => void): ItemList {
  const buttons = new Map<string, HTMLButtonElement>();
  const list = h(
    "ul",
    { class: "items" },
    ...channels.map((c) => {
      const props: Record<string, string> = { type: "button", class: "item channel" };
      if (c.path === selected) props["aria-current"] = "true";
      const button = h(
        "button",
        props,
        h("span", { class: "path" }, displayText(c.path)),
        h("span", { class: "count" }, count(c.thread_count, "thread", "threads")),
      ) as HTMLButtonElement;
      button.addEventListener("click", () => onSelect(c.path));
      buttons.set(c.path, button);
      return h("li", null, button);
    }),
  );
  return { list, buttons };
}

