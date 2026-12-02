// The composer, under the conversation: a reply to the open thread, or (after "New thread" in
// the threads pane) the first message of a new thread in a channel, with labels set at post time.
//
// Ctrl+Enter or Cmd+Enter sends; Enter alone starts a new line. A send while the same draft is
// already being sent does nothing, so a double click or a repeated shortcut sends one request;
// other threads can be posted to meanwhile. While a draft is sending, its fields are read-only,
// Send reads "Sending..." and the composer is aria-busy. A post unanswered after
// POST_TIMEOUT_MS is abandoned with a plain message; trying again reuses its idempotency key,
// so a post that did land is answered as a replay and shows once. A success clears the draft,
// puts the focus back in the text and says "Message posted" politely; the message is shown at
// once (BoardState.posted). A failure keeps everything exactly as typed and says why in an
// alert; the reason stays with that draft, so it shows again when the person comes back to it.
// The checks the server makes (compose.ts) are made first, with the same limits; the counter
// shows from 90% of the limit and is announced only when it crosses 90% and 100%.
//
// Layout: the fields scroll inside the composer, and a footer with the alert and one action row
// (the Labels button, the chips, the counter and Send) stays at its bottom, so Send is reachable
// however short the window. The label field lives in a popover the Labels button opens
// (label-chips.ts); it closes after a send and when another thread opens. The keyboard
// hint is part of the text field's description and shows only while the text field has focus.
//
// On an archived board everything is disabled and the alert line gives the reason. What is
// typed lives in the drafts (compose.ts): in memory, per target, never in storage.

import type { Posted } from "../api";
import type { BoardSnapshot, BoardState } from "../board";
import {
  POST_TIMEOUT_MS,
  channelProblem,
  keyForSend,
  keyRefused,
  parseLabel,
  postFailure,
  randomKey,
  targetKey,
  textProblem,
  type Draft,
  type Drafts,
  type KeyMaker,
  type PostRequest,
  type Target,
} from "../compose";
import { h, setAttr } from "../dom";
import { realTimers, type Timers } from "../env";
import { COUNTER_FROM, LIMITS, charCount } from "../limits";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { labelChips } from "./label-chips";
import { button } from "./parts";

/** What the composer needs from the page: a way to post, and the board's drafts. */
export type ComposeDeps = {
  /** Sends one post with idempotency key `key`; `signal` aborts it. */
  send(request: PostRequest, key: string, signal: AbortSignal): Promise<Posted>;
  drafts: Drafts;
  makeKey?: KeyMaker;
  /** The timers the post timeout runs on (tests give fake ones). */
  timers?: Timers;
  timeoutMs?: number;
};

export type ComposerHooks = {
  /** "New thread" was chosen: show the conversation column (narrow layout). */
  onNewThread(): void;
  /** A reply is about to be shown: the conversation should follow it to the bottom. */
  beforeReply(): void;
};

export type ComposerView = {
  /** Goes under the conversation pane; empty when there is nothing to post to. */
  root: HTMLElement;
  /** Goes in the threads pane's header. */
  newThread: HTMLButtonElement;
  dispose(): void;
};

type Level = "under" | "near" | "over";
const levelOf = (n: number): Level => (n > LIMITS.textChars ? "over" : n >= COUNTER_FROM ? "near" : "under");

export function composerView(state: BoardState, deps: ComposeDeps, hooks: ComposerHooks): ComposerView {
  const makeKey = deps.makeKey ?? (() => randomKey());
  const timers = deps.timers ?? realTimers;
  const timeoutMs = deps.timeoutMs ?? POST_TIMEOUT_MS;
  let mode: "reply" | "new" = "reply";
  let threadId = state.snapshot.threadId;
  let archived = state.snapshot.archived;
  /** The targets (by targetKey) with a send under way. */
  const sending = new Set<string>();
  let level: Level = "under";

  const text = h("textarea", { id: "compose-text", name: "compose-text", rows: "2", "aria-describedby": "compose-counter compose-send-hint" }) as HTMLTextAreaElement;
  const textLabel = h("label", { for: "compose-text" }, MESSAGES.replyLabel);
  const counter = h("p", { id: "compose-counter", class: "counter", "data-level": "under" });
  const channel = h("input", {
    id: "compose-channel",
    name: "compose-channel",
    type: "text",
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off",
    "aria-describedby": "compose-channel-hint",
  }) as HTMLInputElement;
  const channelField = h(
    "div",
    { class: "field" },
    h("label", { for: "compose-channel" }, MESSAGES.channelLabel),
    channel,
    h("p", { id: "compose-channel-hint", class: "hint" }, MESSAGES.channelHint),
  );
  const cancel = button(MESSAGES.cancel, () => leaveNewThread(), "plain");
  const head = h("div", { class: "composer-head" }, h("h3", null, MESSAGES.newThreadIn), cancel);
  const alert = h("p", { class: "error", role: "alert" });
  const said = h("p", { class: "visually-hidden", role: "status" });
  const send = button(MESSAGES.send, () => void submit());
  const hint = h("p", { id: "compose-send-hint", class: "hint send-hint" }, MESSAGES.sendHint);
  const chips = labelChips({ onAdd: () => addLabel(), onRemove: (i) => removeLabel(i), keepOpenOn: [send], fallbackFocus: text });
  const fields = h("div", { class: "composer-fields" });
  const foot = h("div", { class: "composer-foot" });
  const actions = h("div", { class: "composer-send" }, chips.root, chips.list, counter, send);
  const root = h("section", { class: "composer", "aria-label": MESSAGES.replyRegion, "aria-busy": "false" });
  const newThread = button(MESSAGES.newThread, () => enterNewThread(), "plain");

  const target = (): Target | null => (mode === "new" ? { kind: "new" } : threadId === null ? null : { kind: "reply", thread: threadId });
  const sameTarget = (a: Target | null, b: Target | null): boolean => a !== null && b !== null && targetKey(a) === targetKey(b);
  const draft = (): Draft | null => {
    const t = target();
    return t === null ? null : deps.drafts.get(t);
  };
  /** True when the open target's draft is being sent. */
  const busyHere = (): boolean => {
    const t = target();
    return t !== null && sending.has(targetKey(t));
  };

  /** Disables, makes read-only or opens every control for the current state. */
  const applyLocks = (): void => {
    const busy = busyHere();
    const closed = archived;
    text.readOnly = busy;
    channel.readOnly = busy;
    text.disabled = closed;
    channel.disabled = closed;
    chips.lock(closed ? "closed" : busy ? "sending" : "open");
    cancel.disabled = busy;
    send.disabled = closed || busy || level === "over";
    send.textContent = busy ? MESSAGES.sending : MESSAGES.send;
    newThread.disabled = closed;
    setAttr(root, "aria-busy", busy ? "true" : "false");
    if (closed) alert.textContent = MESSAGES.archived;
  };

  const updateCounter = (announce: boolean): void => {
    const n = charCount(text.value);
    const next = levelOf(n);
    counter.textContent = next === "under" ? "" : next === "over" ? MESSAGES.counterOver(n) : MESSAGES.counter(n);
    setAttr(counter, "data-level", next);
    if (announce && next !== level && next !== "under") said.textContent = next === "over" ? MESSAGES.counterOver(n) : MESSAGES.counterNear(n);
    level = next;
  };

  /** Lays the composer out for the current target and fills it from that target's draft. */
  const layout = (): void => {
    const d = draft();
    chips.close();
    if (d === null) {
      // Nothing to post to; on an archived board the reason still shows.
      foot.replaceChildren(alert);
      root.replaceChildren(...(archived ? [foot] : []));
      applyLocks();
      return;
    }
    setAttr(root, "aria-label", mode === "new" ? MESSAGES.newThread : MESSAGES.replyRegion);
    textLabel.textContent = mode === "new" ? MESSAGES.firstMessageLabel : MESSAGES.replyLabel;
    text.value = d.text;
    channel.value = d.channel;
    chips.input.value = d.labelInput;
    chips.draw(d.labels);
    alert.textContent = d.error ?? "";
    updateCounter(false);
    fields.replaceChildren(...(mode === "new" ? [head, channelField] : []), textLabel, text);
    // The hint shows only while the text has focus, so it sits above the action row: a click on
    // Labels or Send blurs the text and hides it, and nothing under the pointer may move then.
    foot.replaceChildren(hint, alert, actions);
    root.replaceChildren(fields, foot, said);
    applyLocks();
  };

  const showError = (message: string, focus: HTMLElement | null): void => {
    alert.textContent = message;
    focus?.focus();
  };

  /** Adds what the label field holds. False when it was refused (the reason is shown). */
  const addLabel = (): boolean => {
    const d = draft();
    if (d === null || busyHere() || archived) return false;
    const raw = chips.input.value;
    if (raw.trim() === "") return true;
    const parsed = parseLabel(raw, d.labels);
    if ("error" in parsed) {
      chips.refuse(parsed.error);
      return false;
    }
    if ("label" in parsed) d.labels = [...d.labels, parsed.label];
    d.labelInput = "";
    chips.input.value = "";
    chips.draw(d.labels);
    chips.input.focus();
    return true;
  };

  const removeLabel = (index: number): void => {
    const d = draft();
    if (d === null || busyHere() || archived) return;
    d.labels = d.labels.filter((_, i) => i !== index);
    chips.draw(d.labels, index);
  };

  const enterNewThread = (): void => {
    if (archived) return;
    mode = "new";
    const d = deps.drafts.get({ kind: "new" });
    if (d.channel === "") d.channel = state.snapshot.channel ?? "";
    layout();
    hooks.onNewThread();
    (d.channel === "" ? channel : text).focus();
  };

  const leaveNewThread = (): void => {
    mode = "reply";
    layout();
    newThread.focus();
  };

  async function submit(): Promise<void> {
    const t = target();
    const d = draft();
    if (t === null || d === null || archived || sending.has(targetKey(t))) return;
    // A label typed but not added is never posted unseen: with the popover open Send adds it as a
    // chip; with the popover closed Send stops and shows it.
    const pending = chips.input.value.trim();
    if (pending !== "") {
      if (!chips.isOpen) return chips.refuse(MESSAGES.pendingLabel(displayText(pending)));
      if (!addLabel()) return;
    }
    const problem = t.kind === "new" ? channelProblem(d.channel) : null;
    if (problem !== null) return showError(problem, channel);
    const textIssue = textProblem(d.text);
    if (textIssue !== null) return showError(textIssue, text);
    const request: PostRequest = t.kind === "new" ? { channel: d.channel, text: d.text, labels: d.labels } : { thread: t.thread, text: d.text, labels: d.labels };
    const abort = new AbortController();
    let timedOut = false;
    let timer: unknown = null;
    const tk = targetKey(t);
    /** False until the key is made: a key maker that throws is reported plainly, not as a crash. */
    let keyed = false;
    let posted: Posted;
    try {
      const key = keyForSend(t, d, makeKey);
      keyed = true;
      sending.add(tk);
      d.error = null;
      alert.textContent = "";
      said.textContent = "";
      applyLocks();
      timer = timers.setTimeout(() => {
        timedOut = true;
        abort.abort();
      }, timeoutMs);
      posted = await deps.send(request, key, abort.signal);
    } catch (err) {
      const failure = !keyed ? { text: MESSAGES.postKeyFailed, archived: false } : timedOut ? { text: MESSAGES.postTimedOut, archived: false } : postFailure(err, t);
      sending.delete(tk);
      if (timer !== null) timers.clearTimeout(timer);
      if (keyRefused(err)) d.key = null;
      if (failure.archived) state.markArchived();
      else d.error = failure.text;
      applyLocks();
      if (sameTarget(t, target())) showError(failure.text, null);
      return;
    }
    sending.delete(tk);
    timers.clearTimeout(timer);
    deps.drafts.drop(t);
    const here = sameTarget(t, target());
    if (t.kind === "new") {
      mode = "reply";
      void state.postedThread(posted.message);
    } else {
      if (here) hooks.beforeReply();
      state.posted(posted.message);
    }
    if (here || t.kind === "new") {
      layout();
      text.focus();
      said.textContent = MESSAGES.posted;
    } else {
      applyLocks();
    }
  }

  text.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.text = text.value;
    updateCounter(true);
    applyLocks();
  });
  text.addEventListener("keydown", (event) => {
    const e = event as KeyboardEvent;
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void submit();
    }
  });
  channel.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.channel = channel.value;
  });
  chips.input.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.labelInput = chips.input.value;
  });
  chips.input.addEventListener("keydown", (event) => {
    const e = event as KeyboardEvent;
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) void submit();
    else addLabel();
  });

  const follow = (s: BoardSnapshot): void => {
    const opened = s.threadId !== threadId;
    const closed = s.archived !== archived;
    threadId = s.threadId;
    archived = s.archived;
    // Opening a thread shows its reply composer; the new thread's draft is kept for later.
    if (opened) mode = "reply";
    if (opened || closed) layout();
  };
  const stop = state.subscribe(follow);
  layout();

  return {
    root,
    newThread,
    dispose(): void {
      chips.close();
      stop();
    },
  };
}
