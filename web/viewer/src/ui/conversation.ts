// The conversation: a thread's messages, oldest first (the root, then the replies in log order).
//
// Only the latest MESSAGE_PAGE messages are drawn at first; "Show earlier messages" adds the
// MESSAGE_PAGE before them each time, above the ones shown, keeping the reader's place. The
// thread may hold only its newest replies (ADR 0025): once the ones held are all drawn, the
// button asks for the page before them (loadEarlier), and the root is drawn only when no earlier
// reply is left on the server. A refresh that only adds replies appends them, and earlier ones
// read go above unseen until revealed; nothing already drawn is drawn again.
//
// The person's own reply (follow()) always scrolls to the bottom, where it appears. Other new
// replies (live updates or a refresh) keep the reader's place: a reader at the bottom follows
// them; a reader scrolled up stays where they are and gets a "N new messages" button that jumps
// to the bottom, announced by a polite status line ("N new messages in this thread"). Following
// along at the bottom is not announced: the reader is already where the messages appear. While
// the button shows, the conversation keeps room under the last message so the button never
// covers it.

import type { Message, Thread } from "../api";
import { MESSAGE_PAGE } from "../board";
import { h, setAttr } from "../dom";
import { messageItem } from "./message";

export { MESSAGE_PAGE };

const NUMBER = new Intl.NumberFormat("en-US");

/**
 * The conversation's reply count: `loaded` replies, or, when earlier ones are on the server
 * only, the thread's size (`total`, from the thread list, when known) and how many are shown.
 */
export function replyLine(loaded: number, more: boolean, total: number | undefined): string {
  const n = (k: number): string => `${NUMBER.format(k)} ${k === 1 ? "reply" : "replies"}`;
  if (!more) return n(loaded);
  const size = total !== undefined && total > loaded ? n(total) : `more than ${n(loaded)}`;
  return `${size} · showing the newest ${NUMBER.format(loaded)}`;
}

/** A thread as the conversation gets it: `has_more_before` when earlier replies are on the server only. */
type Held = Thread & { has_more_before?: boolean };

/** How close to the bottom (px) still counts as at the bottom. */
const BOTTOM_SLACK_PX = 32;

export type ConversationView = {
  root: HTMLElement;
  /**
   * Shows `thread` by appending its new replies and holding its earlier ones; false when that is
   * not possible (draw anew).
   */
  update(thread: Held): boolean;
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
 * messages are added above); `heading` takes the focus when the new-messages button is used;
 * `loadEarlier` reads the page before the held replies, which then arrives through update().
 */
export function conversationView(
  thread: Held,
  scroller: HTMLElement,
  heading: HTMLElement,
  loadEarlier: () => Promise<void> = async () => {},
): ConversationView {
  const pane = scroller as Scroller;
  let messages: Message[] = [thread.root, ...thread.replies];
  /** Earlier replies are on the server only, so the root (index 0) is not drawn yet. */
  let more = thread.has_more_before === true;
  const first = (): number => (more ? 1 : 0);
  let start = Math.max(first(), messages.length - MESSAGE_PAGE);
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
      // With earlier replies on the server only, how many are not shown is not known here.
      setAttr(earlier, "aria-label", more ? "Show earlier messages" : `Show earlier messages (${start} not shown)`);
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

  const reveal = (): void => {
    const n = Math.min(MESSAGE_PAGE, start - first());
    if (n === 0) return;
    const before = scroller.scrollHeight;
    const added = messages.slice(start - n, start).map(messageItem);
    list.prepend(...added);
    start -= n;
    mark();
    // Keep the messages that were on screen where they were.
    if (typeof before === "number" && typeof scroller.scrollHeight === "number") scroller.scrollTop += scroller.scrollHeight - before;
    // The button is gone: focus the first message it brought, without scrolling away from the place kept.
    if (start === 0 && added[0] !== undefined) {
      setAttr(added[0], "tabindex", "-1");
      added[0].focus({ preventScroll: true });
    }
  };

  /** A page read is under way: the button stays enabled (disabling it would drop its focus), and a click waits for it. */
  let loading = false;
  earlier.addEventListener("click", () => {
    if (start > first()) return reveal();
    if (loading) return;
    loading = true;
    setAttr(earlier, "aria-busy", "true");
    void loadEarlier().finally(() => {
      loading = false;
      setAttr(earlier, "aria-busy", "false");
      reveal();
    });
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
    update(next: Held): boolean {
      const all = [next.root, ...next.replies];
      // Where the replies held start in `all`: after any earlier ones read since.
      const k = messages.length > 1 ? all.findIndex((m) => m.id === messages[1]?.id) : 1;
      if (all[0]?.id !== messages[0]?.id || k < 1 || messages.slice(1).some((m, i) => all[k + i]?.id !== m.id)) return false;
      // Earlier replies go above the drawn ones, not drawn until revealed.
      start += k - 1;
      more = next.has_more_before === true;
      const held = messages.length + k - 1;
      const added = all.length - held;
      if (added === 0) {
        messages = all;
        mark();
        return true;
      }
      // Measured before the new messages make the list taller.
      const toEnd = following || atBottom(pane);
      following = false;
      list.append(...all.slice(held).map(messageItem));
      messages = all;
      mark();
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
