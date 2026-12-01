// The Panes layout: channels | threads | conversation. Wide windows show the three side by side;
// at 820 px or less one pane shows at a time (channels, then threads, then the conversation)
// with a Back button, and Escape goes back too.
//
// Each pane keeps its heading, a polite status line ("Loading...") and an alert line on the page
// for its whole life, so screen readers announce changes to them; only the pane's body is
// redrawn, and only when what it shows has changed. Keyboard focus is kept on the same item
// across a redraw, moves to a pane's heading when the pane opens, and returns to the item that
// opened it on Back.

import type { BoardSnapshot, BoardState } from "../board";
import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { channelList, count } from "./channels";
import { conversation } from "./conversation";
import { button, readError } from "./parts";
import { threadList } from "./threads";

export type View = "channels" | "threads" | "conversation";

export type PanesOptions = {
  /** True when the window is narrow enough to show one pane at a time. */
  narrow?: () => boolean;
};

/** The browser's answer to the same width rule the stylesheet uses. */
export function narrowWindow(): boolean {
  return globalThis.matchMedia?.("(max-width: 820px)").matches ?? false;
}

type Pane = {
  root: HTMLElement;
  heading: HTMLElement;
  sub: HTMLElement;
  status: HTMLElement;
  alert: HTMLElement;
  body: HTMLElement;
  /** The item buttons of the body as last drawn, by key. */
  buttons: Map<string, HTMLButtonElement>;
};

function makePane(tag: "nav" | "section", label: string, id: string, title: string, head: HTMLElement[] = [], tools: HTMLElement[] = []): Pane {
  const heading = h("h2", { id, tabindex: "-1" }, title);
  const sub = h("p", { class: "pane-sub" });
  const status = h("p", { class: "status", role: "status" });
  const alert = h("p", { class: "error", role: "alert" });
  const body = h("div", { class: "pane-body" });
  const root = h(
    tag,
    { class: `pane pane-${label.toLowerCase()}`, "aria-label": label },
    h("div", { class: "pane-head" }, ...head, h("div", { class: "pane-title" }, heading, sub), ...tools),
    status,
    alert,
    body,
  );
  return { root, heading, sub, status, alert, body, buttons: new Map() };
}

/** Sets `el`'s text only when it changes, so a live region is not announced twice. */
function say(el: HTMLElement, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

/** Redraws `pane`'s body, keeping keyboard focus on the item with the same key. */
function redraw(pane: Pane, content: HTMLElement[], buttons: Map<string, HTMLButtonElement> = new Map()): void {
  const active = document.activeElement;
  let focusedKey: string | null = null;
  for (const [key, b] of pane.buttons) if (b === active) focusedKey = key;
  pane.body.replaceChildren(...content);
  pane.buttons = buttons;
  if (focusedKey !== null) buttons.get(focusedKey)?.focus();
}

/** A Back button: shown only in the narrow layout. */
function backButton(label: string, onClick: () => void): HTMLButtonElement {
  const el = h("button", { type: "button", class: "button plain back" }, label) as HTMLButtonElement;
  el.addEventListener("click", onClick);
  return el;
}

/** Focuses the item with `key` in `pane`, or the pane's heading when it is not listed. */
function focusItem(pane: Pane, key: string | null): void {
  const item = key === null ? undefined : pane.buttons.get(key);
  if (item === undefined) pane.heading.focus();
  else item.focus();
}

function emptyNote(text: string): HTMLElement {
  return h("p", { class: "empty" }, text);
}

export function panesView(state: BoardState, options: PanesOptions = {}): HTMLElement {
  const narrow = options.narrow ?? narrowWindow;
  let view: View = "channels";
  const drawn: { channels?: unknown[]; threads?: unknown[]; conversation?: unknown[] } = {};

  const refresh = button("Refresh", () => void state.refresh(), "plain");
  const channels = makePane("nav", "Channels", "channels-title", "Channels", [], [refresh]);
  const toChannels = backButton("Back to channels", () => back());
  const threads = makePane("section", "Threads", "threads-title", "Threads", [toChannels]);
  const toThreads = backButton("Back to threads", () => back());
  const talk = makePane("section", "Conversation", "conversation-title", "Conversation", [toThreads]);

  const root = h("div", { class: "panes", "data-view": view }, channels.root, threads.root, talk.root);

  const show = (next: View): void => {
    view = next;
    setAttr(root, "data-view", view);
  };

  /** One pane back (narrow layout), focus on the item that opened the pane left. */
  const back = (): void => {
    const s = state.snapshot;
    if (view === "conversation") {
      show("threads");
      focusItem(threads, s.threadId);
    } else if (view === "threads") {
      show("channels");
      focusItem(channels, s.channel);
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
    if (narrow()) {
      show("threads");
      threads.heading.focus();
    }
  };

  const openThread = (id: string): void => {
    void state.openThread(id);
    show("conversation");
    talk.heading.focus();
  };

  const retry = (pane: Pane, work: () => Promise<void>): HTMLButtonElement =>
    button("Try again", () => {
      pane.heading.focus();
      void work();
    }, "plain");

  const loadMore = (): void => {
    const before = state.snapshot.threads;
    const n = before?.state === "ready" ? before.value.length : 0;
    threads.heading.focus();
    void state.loadMoreThreads().then(() => {
      const after = state.snapshot.threads;
      const next = after?.state === "ready" ? after.value[n] : undefined;
      if (next !== undefined) threads.buttons.get(next.thread_id)?.focus();
    });
  };

  const same = (a: unknown[] | undefined, b: unknown[]): boolean => a !== undefined && a.length === b.length && a.every((x, i) => x === b[i]);

  const drawChannels = (s: BoardSnapshot): void => {
    const inputs = [s.channels, s.channel];
    if (same(drawn.channels, inputs)) return;
    drawn.channels = inputs;
    const c = s.channels;
    say(channels.status, c.state === "loading" ? MESSAGES.loading : "");
    if (c.state === "failed") {
      const e = readError(c.error, MESSAGES.channelsFailed);
      say(channels.alert, e.text);
      redraw(channels, e.retry ? [retry(channels, () => state.loadChannels())] : []);
      return;
    }
    say(channels.alert, "");
    if (c.state === "loading") return redraw(channels, []);
    if (c.value.length === 0) return redraw(channels, [emptyNote(MESSAGES.noChannels)]);
    const { list, buttons } = channelList(c.value, s.channel, selectChannel);
    redraw(channels, [list], buttons);
  };

  const drawThreads = (s: BoardSnapshot): void => {
    const inputs = [s.channel, s.threads, s.moreThreads, s.more, s.threadId];
    if (same(drawn.threads, inputs)) return;
    drawn.threads = inputs;
    say(threads.sub, s.channel === null ? "" : displayText(s.channel));
    const t = s.threads;
    say(threads.status, t?.state === "loading" || s.more.state === "loading" ? MESSAGES.loading : "");
    if (t === null) {
      say(threads.alert, "");
      return redraw(threads, [emptyNote(MESSAGES.chooseChannel)]);
    }
    if (t.state === "failed") {
      const e = readError(t.error, MESSAGES.threadsFailed);
      say(threads.alert, e.text);
      return redraw(threads, e.retry ? [retry(threads, () => state.reloadThreads())] : []);
    }
    say(threads.alert, s.more.state === "failed" ? readError(s.more.error, MESSAGES.moreThreadsFailed).text : "");
    if (t.state === "loading") return redraw(threads, []);
    if (t.value.length === 0) return redraw(threads, [emptyNote(MESSAGES.noThreads)]);
    const { list, buttons } = threadList(t.value, s.channel, s.threadId, openThread);
    const content = [list];
    if (s.moreThreads) {
      const more = button(s.more.state === "failed" ? "Try loading more again" : "Load more", loadMore, "plain");
      more.disabled = s.more.state === "loading";
      buttons.set("more", more);
      content.push(h("div", { class: "more" }, more));
    }
    redraw(threads, content, buttons);
  };

  const drawConversation = (s: BoardSnapshot): void => {
    const inputs = [s.threadId, s.thread];
    if (same(drawn.conversation, inputs)) return;
    drawn.conversation = inputs;
    const t = s.thread;
    say(talk.status, t?.state === "loading" ? MESSAGES.loading : "");
    if (t === null) {
      say(talk.sub, "");
      say(talk.alert, "");
      return redraw(talk, [emptyNote(MESSAGES.chooseThread)]);
    }
    if (t.state === "failed") {
      const e = readError(t.error, MESSAGES.threadFailed, MESSAGES.threadNotFound);
      say(talk.alert, e.text);
      return redraw(talk, e.retry ? [retry(talk, () => state.reloadThread())] : []);
    }
    say(talk.alert, "");
    if (t.state === "loading") return redraw(talk, []);
    const thread = t.value;
    say(talk.sub, `${displayText(thread.root.channel)} · ${count(thread.replies.length, "reply", "replies")}`);
    redraw(talk, [conversation(thread)]);
  };

  const draw = (s: BoardSnapshot): void => {
    drawChannels(s);
    drawThreads(s);
    drawConversation(s);
  };
  state.subscribe(draw);
  draw(state.snapshot);
  return root;
}
