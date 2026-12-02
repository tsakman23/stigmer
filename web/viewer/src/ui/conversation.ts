// The conversation: a thread's messages, oldest first (the root, then the replies in log order).
//
// Only the latest MESSAGE_PAGE messages are drawn at first; "Show earlier messages" adds the
// MESSAGE_PAGE before them each time, above the ones shown, keeping the reader's place. A
// refresh that only adds replies appends them; nothing already drawn is drawn again.
//
// The person's own reply (follow()) always scrolls to the bottom, where it appears. Other new
// replies (live updates or a refresh) keep the reader's place: a reader at the bottom follows
// them; a reader scrolled up stays where they are and gets a "N new messages" button that jumps
// to the bottom, announced by a polite status line ("N new messages in this thread"). Following
// along at the bottom is not announced: the reader is already where the messages appear. While
// the button shows, the conversation keeps room under the last message so the button never
// covers it.

import type { Message, Thread } from "../api";
import { h, setAttr } from "../dom";
import { messageItem } from "./message";

/** How many messages are drawn at first, and added per "Show earlier messages". */
export const MESSAGE_PAGE = 200;

/** How close to the bottom (px) still counts as at the bottom. */
const BOTTOM_SLACK_PX = 32;

export type ConversationView = {
  root: HTMLElement;
  /** Shows `thread` by appending its new replies; false when that is not possible (draw anew). */
  update(thread: Thread): boolean;
  /** Call when the scroller scrolls: reaching the bottom clears the new-messages button. */
  scrolled(): void;
  /** The next update follows its new messages to the bottom wherever the reader is (after posting). */
  follow(): void;
};

type Scroller = HTMLElement & { scrollTop: number; scrollHeight: number; clientHeight: number };

/** True when `el` is scrolled to (or near) its bottom; true too when it cannot tell. */
function atBottom(el: Scroller): boolean {
  const { scrollTop, scrollHeight, clientHeight } = el;
  if (typeof scrollTop !== "number" || typeof scrollHeight !== "number" || typeof clientHeight !== "number") return true;
  return scrollHeight - scrollTop - clientHeight <= BOTTOM_SLACK_PX;
}

function toBottom(el: Scroller): void {
  if (typeof el.scrollHeight === "number") el.scrollTop = el.scrollHeight;
}

const newMessages = (n: number): string => `${n} new ${n === 1 ? "message" : "messages"}`;

/**
 * The view of `thread`. `scroller` is the element that scrolls it (kept in place when earlier
 * messages are added above); `heading` takes the focus when a focused button goes away.
 */
export function conversationView(thread: Thread, scroller: HTMLElement, heading: HTMLElement): ConversationView {
  const pane = scroller as Scroller;
  let messages: Message[] = [thread.root, ...thread.replies];
  let start = Math.max(0, messages.length - MESSAGE_PAGE);
  /** Replies that arrived while the reader was scrolled up. */
  let unseen = 0;
  /** Set by follow(): the next update scrolls to its new messages. */
  let following = false;
  const list = h("ol", { class: "messages" }, ...messages.slice(start).map(messageItem));
  const earlier = h("button", { type: "button", class: "button plain earlier" }, "Show earlier messages") as HTMLButtonElement;
  const top = h("div", { class: "earlier-bar" });
  const jump = h("button", { type: "button", class: "button primary jump" }) as HTMLButtonElement;
  const bottom = h("div", { class: "new-bar" });
  const said = h("p", { class: "visually-hidden", role: "status" });
  const root = h("div", { class: "conversation" }, top, list, bottom, said);

  const mark = (): void => {
    setAttr(list, "class", start > 0 ? "messages has-earlier" : "messages");
    if (start > 0) {
      setAttr(earlier, "aria-label", `Show earlier messages (${start} not shown)`);
      if (top.childNodes.length === 0) top.append(earlier);
    } else {
      top.replaceChildren();
    }
  };

  /** Shows or hides the new-messages button for `unseen`. */
  const markUnseen = (): void => {
    setAttr(root, "class", unseen === 0 ? "conversation" : "conversation has-new");
    if (unseen === 0) {
      bottom.replaceChildren();
      return;
    }
    jump.textContent = newMessages(unseen);
    if (bottom.childNodes.length === 0) bottom.append(jump);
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

  jump.addEventListener("click", () => {
    unseen = 0;
    markUnseen();
    toBottom(pane);
    heading.focus({ preventScroll: true });
  });
  mark();

  return {
    root,
    update(next: Thread): boolean {
      const all = [next.root, ...next.replies];
      if (all.length < messages.length || messages.some((m, i) => all[i]?.id !== m.id)) return false;
      const added = all.length - messages.length;
      if (added === 0) return true;
      // Measured before the new messages make the list taller.
      const toEnd = following || atBottom(pane);
      following = false;
      list.append(...all.slice(messages.length).map(messageItem));
      messages = all;
      if (toEnd) {
        unseen = 0;
        markUnseen();
        toBottom(pane);
      } else {
        unseen += added;
        markUnseen();
        said.textContent = `${newMessages(unseen)} in this thread`;
      }
      return true;
    },
    follow(): void {
      following = true;
    },
    scrolled(): void {
      if (unseen > 0 && atBottom(pane)) {
        unseen = 0;
        markUnseen();
      }
    },
  };
}
