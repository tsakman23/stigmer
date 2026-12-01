// A list of item buttons, one per entry, keyed so a redraw can keep focus on the same entry.
// The current entry carries aria-current.

import { h, type Child } from "../dom";

export type ItemList = { list: HTMLElement; buttons: Map<string, HTMLButtonElement> };

export type ItemSpec<T> = {
  /** The entry's key: a channel path or a thread id. */
  key: (entry: T) => string;
  /** The key of the current entry, if any. */
  current: string | null;
  /** Extra class of each button, beside "item". */
  kind: string;
  content: (entry: T) => Child[];
  onPick: (entry: T) => void;
};

export function itemList<T>(entries: T[], spec: ItemSpec<T>): ItemList {
  const buttons = new Map<string, HTMLButtonElement>();
  const list = h(
    "ul",
    { class: "items" },
    ...entries.map((entry) => {
      const key = spec.key(entry);
      const props: Record<string, string> = { type: "button", class: `item ${spec.kind}` };
      if (key === spec.current) props["aria-current"] = "true";
      const button = h("button", props, ...spec.content(entry)) as HTMLButtonElement;
      button.addEventListener("click", () => spec.onPick(entry));
      buttons.set(key, button);
      return h("li", null, button);
    }),
  );
  return { list, buttons };
}
