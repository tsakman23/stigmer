// The conversation: a thread's messages, oldest first (the root, then the replies in log order).
//
// Only the latest MESSAGE_PAGE messages are drawn at first; "Show earlier messages" adds the
// MESSAGE_PAGE before them each time, above the ones shown, keeping the reader's place. A
// refresh that only adds replies appends them; nothing already drawn is drawn again.

import type { Message, Thread } from "../api";
import { h, setAttr } from "../dom";
import { messageItem } from "./message";

/** How many messages are drawn at first, and added per "Show earlier messages". */
export const MESSAGE_PAGE = 200;

export type ConversationView = {
  root: HTMLElement;
  /** Shows `thread` by appending its new replies; false when that is not possible (draw anew). */
  update(thread: Thread): boolean;
};

/**
 * The view of `thread`. `scroller` is the element that scrolls it (kept in place when earlier
 * messages are added above); `heading` takes the focus when the button goes away.
 */
export function conversationView(thread: Thread, scroller: HTMLElement, heading: HTMLElement): ConversationView {
  let messages: Message[] = [thread.root, ...thread.replies];
  let start = Math.max(0, messages.length - MESSAGE_PAGE);
  const list = h("ol", { class: "messages" }, ...messages.slice(start).map(messageItem));
  const earlier = h("button", { type: "button", class: "button plain earlier" }, "Show earlier messages") as HTMLButtonElement;
  const top = h("div", { class: "earlier-bar" });
  const root = h("div", { class: "conversation" }, top, list);

  const mark = (): void => {
    setAttr(list, "class", start > 0 ? "messages has-earlier" : "messages");
    if (start > 0) {
      setAttr(earlier, "aria-label", `Show earlier messages (${start} not shown)`);
      if (top.childNodes.length === 0) top.append(earlier);
    } else {
      top.replaceChildren();
    }
  };

  earlier.addEventListener("click", () => {
    const n = Math.min(MESSAGE_PAGE, start);
    const before = scroller.scrollHeight;
    list.prepend(...messages.slice(start - n, start).map(messageItem));
    start -= n;
    mark();
    // Keep the messages that were on screen where they were.
    if (typeof before === "number" && typeof scroller.scrollHeight === "number") scroller.scrollTop += scroller.scrollHeight - before;
    // The button is gone: focus its pane's heading without scrolling away from the place kept.
    if (start === 0) heading.focus({ preventScroll: true });
  });
  mark();

  return {
    root,
    update(next: Thread): boolean {
      const all = [next.root, ...next.replies];
      if (all.length < messages.length || messages.some((m, i) => all[i]?.id !== m.id)) return false;
      list.append(...all.slice(messages.length).map(messageItem));
      messages = all;
      return true;
    },
  };
}
