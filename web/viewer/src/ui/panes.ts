// The Panes layout: channels | threads | conversation. Wide windows show the three side by side;
// at 820 px or less one pane shows at a time (channels, then threads, then the conversation)
// with a Back button, and Escape goes back too.
//
// Each pane keeps its heading, a polite status line ("Loading...", "Refreshing...") and an alert
// line on the page for its whole life, so screen readers announce changes to them; only the
// pane's body is redrawn, and only when what it shows has changed. While a pane reloads it keeps
// its content and is marked aria-busy. Keyboard focus is kept on the same item across a redraw,
// falls back to the pane's heading (never to the page) when its item is gone, moves to a pane's
// heading when the pane opens, and returns to the item that opened it on Back.

import type { ThreadSummary } from "../api";
import type { BoardSnapshot, BoardState, Loadable } from "../board";
import type { MediaWatch } from "../env";
import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { channelList } from "./channels";
import { composerView, type ComposeDeps } from "./composer";
import { conversationView, replyLine, type ConversationView } from "./conversation";
import type { ItemList } from "./list";
import { button, readError } from "./parts";
import { threadList } from "./threads";

export type View = "channels" | "threads" | "conversation";

export type PanesOptions = {
  /** Whether the window is narrow enough to show one pane at a time. */
  narrow: MediaWatch;
  /** Called after Refresh asks the board to reload, so live updates can reconnect too. */
  onRefresh?: () => void;
  /** Posting: a composer under the conversation and "New thread" in the threads pane. */
  compose?: ComposeDeps;
};

type Pane = {
  root: HTMLElement;
  heading: HTMLElement;
  sub: HTMLElement;
  status: HTMLElement;
  alert: HTMLElement;
  body: HTMLElement;
  /** The item buttons of the body as last drawn, by key. */
  items: Map<string, HTMLButtonElement>;
  /** What the body was last drawn from, to skip a redraw that would change nothing. */
  drawnFrom: unknown[] | null;
};

type PaneSpec = {
  tag: "nav" | "section";
  /** The region's name, also its heading. */
  label: string;
  /** Controls before the heading (Back) and after it (Refresh). */
  before?: HTMLElement[];
  after?: HTMLElement[];
};

function makePane({ tag, label, before = [], after = [] }: PaneSpec): Pane {
  const name = label.toLowerCase();
  const heading = h("h2", { id: `${name}-title`, tabindex: "-1" }, label);
  const sub = h("p", { class: "pane-sub" });
  const status = h("p", { class: "status", role: "status" });
  const alert = h("p", { class: "error", role: "alert" });
  const body = h("div", { class: "pane-body" });
  const root = h(
    tag,
    { class: `pane pane-${name}`, "aria-label": label, "aria-busy": "false" },
    h("div", { class: "pane-head" }, ...before, h("div", { class: "pane-title" }, heading, sub), ...after),
    status,
    alert,
    body,
  );
  return { root, heading, sub, status, alert, body, items: new Map(), drawnFrom: null };
}

/** Sets a live region's text only when it changes, so it is not announced twice. */
function setLiveText(el: HTMLElement, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

/** True when `inputs` are the same values the pane was last drawn from. */
function unchanged(pane: Pane, inputs: unknown[]): boolean {
  const last = pane.drawnFrom;
  if (last !== null && last.length === inputs.length && last.every((x, i) => x === inputs[i])) return true;
  pane.drawnFrom = inputs;
  return false;
}

/**
 * Redraws `pane`'s body. Focus stays on the item with the same key; if the focused element was
 * in the body and has no successor, it goes to the pane's heading rather than to the page.
 */
function redraw(pane: Pane, content: HTMLElement[], items: Map<string, HTMLButtonElement> = new Map()): void {
  const active = document.activeElement;
  const hadFocus = active !== null && pane.body.contains(active);
  let focusedKey: string | null = null;
  for (const [key, b] of pane.items) if (b === active) focusedKey = key;
  pane.body.replaceChildren(...content);
  pane.items = items;
  if (!hadFocus) return;
  const next = focusedKey === null ? undefined : items.get(focusedKey);
  if (next !== undefined) next.focus();
  else pane.heading.focus();
}

/** The status line and aria-busy for `data`: loading, refreshing, or neither. */
function showProgress(pane: Pane, data: Loadable<unknown> | null, extraLoading = false): void {
  const refreshing = data?.state === "ready" && data.refreshing;
  const loading = data?.state === "loading" || extraLoading;
  setLiveText(pane.status, loading ? MESSAGES.loading : refreshing ? MESSAGES.refreshing : "");
  setAttr(pane.root, "aria-busy", loading || refreshing ? "true" : "false");
}

/** Focuses the item with `key` in `pane`, or the pane's heading when it is not listed. */
function focusItem(pane: Pane, key: string | null): void {
  const item = key === null ? undefined : pane.items.get(key);
  if (item === undefined) pane.heading.focus();
  else item.focus();
}

/** A Back button: shown only in the narrow layout. */
function backButton(label: string, onClick: () => void): HTMLButtonElement {
  const el = h("button", { type: "button", class: "button plain back" }, label) as HTMLButtonElement;
  el.addEventListener("click", onClick);
  return el;
}

const note = (text: string): HTMLElement => h("p", { class: "empty" }, text);

/** The panes and a dispose() that stops following the window width and the board. */
export function panesView(state: BoardState, options: PanesOptions): { root: HTMLElement; dispose(): void } {
  const narrow = (): boolean => options.narrow.matches();
  let view: View = "channels";
  let conversation: { id: string; view: ConversationView } | null = null;

  const refresh = button(
    "Refresh",
    () => {
      void state.refresh();
      options.onRefresh?.();
    },
    "plain",
  );
  const composer =
    options.compose === undefined
      ? null
      : composerView(state, options.compose, {
          onNewThread: () => show("conversation"),
          beforeReply: () => conversation?.view.follow(),
        });
  const channelsPane = makePane({ tag: "nav", label: "Channels", after: [refresh] });
  const threadsPane = makePane({
    tag: "section",
    label: "Threads",
    before: [backButton("Back to channels", () => back())],
    after: composer === null ? [] : [composer.newThread],
  });
  const conversationPane = makePane({ tag: "section", label: "Conversation", before: [backButton("Back to threads", () => back())] });
  // The composer sits under the conversation's scroller, not over it, so it never covers a message.
  const column = h("div", { class: "conversation-column" }, conversationPane.root);
  if (composer !== null) column.append(composer.root);
  const root = h("div", { class: "panes", "data-view": view }, channelsPane.root, threadsPane.root, column);

  /** Tells the board whether its selected channel is in view, for the unread counts. */
  const viewing = (): void => state.setViewing(!narrow() || view !== "channels");

  const show = (next: View): void => {
    view = next;
    setAttr(root, "data-view", view);
    viewing();
  };
  viewing();

  conversationPane.root.addEventListener("scroll", () => conversation?.view.scrolled());

  /** One pane back (narrow layout), focus on the item that opened the pane left. */
  const back = (): void => {
    const s = state.snapshot;
    if (view === "conversation") {
      show("threads");
      focusItem(threadsPane, s.threadId);
    } else if (view === "threads") {
      show("channels");
      focusItem(channelsPane, s.channel);
    }
  };

  root.addEventListener("keydown", (event) => {
    if ((event as KeyboardEvent).key === "Escape" && narrow() && view !== "channels") {
      event.preventDefault();
      back();
    }
  });

  const selectChannel = (path: string): void => {
    void state.selectChannel(path);
    // The threads are the pane in use now, in either layout, so a window that becomes narrow
    // shows them.
    show("threads");
    if (narrow()) threadsPane.heading.focus();
  };

  const openThread = (t: ThreadSummary): void => {
    void state.openThread(t.thread_id, t.channel);
    show("conversation");
    conversationPane.heading.focus();
  };

  /**
   * Shows a failed load: its plain words in the alert line and, when trying again can help, a
   * Try again button in the body. With `kept` the content stays and only the alert is set.
   */
  const showFailure = (pane: Pane, error: unknown, words: { fallback: string; notFound?: string }, retry: () => Promise<void>, kept = false): void => {
    const e = readError(error, words.fallback, words.notFound);
    setLiveText(pane.alert, e.text);
    if (kept) return;
    const again = button("Try again", () => {
      pane.heading.focus();
      void retry();
    }, "plain");
    redraw(pane, e.retry ? [again] : []);
  };

  const loadMore = (): void => {
    const before = state.snapshot.threads;
    const n = before?.state === "ready" ? before.value.length : 0;
    void state.loadMoreThreads().then(() => {
      const after = state.snapshot.threads;
      const next = after?.state === "ready" ? after.value[n] : undefined;
      if (next !== undefined) threadsPane.items.get(next.thread_id)?.focus();
    });
  };

  const drawChannels = (s: BoardSnapshot): void => {
    const c = s.channels;
    showProgress(channelsPane, c);
    const words = { fallback: MESSAGES.channelsFailed };
    if (c.state === "ready" && c.refreshError !== undefined) showFailure(channelsPane, c.refreshError, words, () => state.loadChannels(), true);
    else if (c.state !== "failed") setLiveText(channelsPane.alert, "");
    if (unchanged(channelsPane, [c.state, c.state === "ready" ? c.value : c, s.channel, s.unread])) return;
    if (c.state === "failed") return showFailure(channelsPane, c.error, words, () => state.loadChannels());
    if (c.state === "loading") return redraw(channelsPane, []);
    if (c.value.length === 0) return redraw(channelsPane, [note(MESSAGES.noChannels)]);
    const { list, buttons }: ItemList = channelList(c.value, s.channel, s.unread, selectChannel);
    redraw(channelsPane, [list], buttons);
  };

  const drawThreads = (s: BoardSnapshot): void => {
    setLiveText(threadsPane.sub, s.channel === null ? "" : displayText(s.channel));
    const t = s.threads;
    showProgress(threadsPane, t, s.more.state === "loading");
    const words = { fallback: MESSAGES.threadsFailed };
    if (t?.state === "ready" && t.refreshError !== undefined) showFailure(threadsPane, t.refreshError, words, () => state.loadThreads(), true);
    else if (t?.state === "ready" && s.more.state === "failed") setLiveText(threadsPane.alert, MESSAGES.moreThreadsFailed);
    else if (t?.state !== "failed") setLiveText(threadsPane.alert, "");
    if (unchanged(threadsPane, [s.channel, t?.state, t?.state === "ready" ? t.value : t, s.moreThreads, s.more.state, s.threadId])) return;
    if (t === null) return redraw(threadsPane, [note(MESSAGES.chooseChannel)]);
    if (t.state === "failed") return showFailure(threadsPane, t.error, words, () => state.loadThreads());
    if (t.state === "loading") return redraw(threadsPane, []);
    if (t.value.length === 0) return redraw(threadsPane, [note(MESSAGES.noThreads)]);
    const { list, buttons } = threadList(t.value, s.channel, s.threadId, openThread);
    const content = [list];
    if (s.moreThreads) {
      const more = button(s.more.state === "failed" ? "Try loading more again" : "Load more", loadMore, "plain");
      more.disabled = s.more.state === "loading";
      content.push(h("div", { class: "more" }, more));
    }
    redraw(threadsPane, content, buttons);
  };

  const drawConversation = (s: BoardSnapshot): void => {
    const t = s.thread;
    showProgress(conversationPane, t);
    const words = { fallback: MESSAGES.threadFailed, notFound: MESSAGES.threadNotFound };
    if (t?.state === "ready" && t.refreshError !== undefined) showFailure(conversationPane, t.refreshError, words, () => state.loadThread(), true);
    else if (t?.state !== "failed") setLiveText(conversationPane.alert, "");
    if (unchanged(conversationPane, [s.threadId, t?.state, t?.state === "ready" ? t.value : t])) return;
    if (s.threadId === null) {
      conversation = null;
      setLiveText(conversationPane.sub, "");
      return redraw(conversationPane, [note(MESSAGES.chooseThread)]);
    }
    if (t === null || t.state === "loading") {
      conversation = null;
      return redraw(conversationPane, []);
    }
    if (t.state === "failed") {
      conversation = null;
      return showFailure(conversationPane, t.error, words, () => state.loadThread());
    }
    const thread = t.value;
    const listed = s.threads?.state === "ready" ? s.threads.value.find((x) => x.thread_id === thread.root.id) : undefined;
    setLiveText(conversationPane.sub, `${displayText(thread.root.channel)} · ${replyLine(thread.replies.length, thread.has_more_before, listed?.reply_count)}`);
    // The same thread with only new replies: append them, keeping everything drawn and the place.
    if (conversation !== null && conversation.id === s.threadId && conversation.view.update(thread)) return;
    conversation = { id: s.threadId, view: conversationView(thread, conversationPane.root, conversationPane.heading, () => state.loadEarlier()) };
    redraw(conversationPane, [conversation.view.root]);
  };

  const draw = (s: BoardSnapshot): void => {
    drawChannels(s);
    drawThreads(s);
    drawConversation(s);
  };
  const stopDrawing = state.subscribe(draw);
  draw(state.snapshot);
  // The unread rule depends on what is in view, which changes with the window's width.
  const stopWidth = options.narrow.subscribe(viewing);
  return {
    root,
    dispose(): void {
      stopWidth();
      stopDrawing();
      composer?.dispose();
    },
  };
}
