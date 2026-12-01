// The composer, under the conversation: a reply to the open thread, or (after "New thread" in
// the threads pane) the first message of a new thread in a channel, with labels set at post time.
//
// Ctrl+Enter or Cmd+Enter sends; Enter alone starts a new line. A send while one is under way
// does nothing, so a double click or a repeated shortcut sends one request. While sending, the
// fields are read-only, Send reads "Sending..." and the composer is aria-busy. A success clears
// the draft, puts the focus back in the text and says "Message posted" politely; the message is
// shown at once (BoardState.posted). A failure keeps everything exactly as typed and says why in
// an alert. The checks the server makes (compose.ts) are made first, with the same limits; the
// counter shows from 90% of the limit and is announced only when it crosses 90% and 100%.
//
// On an archived board everything is disabled and the alert line gives the reason. What is
// typed lives in the drafts (compose.ts): in memory, per target, never in storage.

import type { Label, Posted } from "../api";
import type { BoardSnapshot, BoardState } from "../board";
import { channelProblem, keyForSend, keyRefused, parseLabel, postFailure, randomKey, textProblem, type Draft, type Drafts, type KeyMaker, type Target } from "../compose";
import { h, setAttr } from "../dom";
import { COUNTER_FROM, LIMITS, charCount } from "../limits";
import { MESSAGES } from "../messages";
import { labelChips } from "./label-chips";
import { button } from "./parts";

/** What the composer needs from the page: a way to post, and the board's drafts. */
export type ComposeDeps = {
  /** Sends one post to `target` with idempotency key `key`. */
  send(target: Target, content: { channel: string; text: string; labels: Label[] }, key: string): Promise<Posted>;
  drafts: Drafts;
  makeKey?: KeyMaker;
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
  const makeKey = deps.makeKey ?? randomKey;
  let mode: "reply" | "new" = "reply";
  let threadId = state.snapshot.threadId;
  let archived = state.snapshot.archived;
  /** The target a send is under way for, by key; null when idle. */
  let sending: Target | null = null;
  let level: Level = "under";
  /** The alert says why a label was refused: editing the label field clears it. */
  let labelError = false;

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
  const actions = h("div", { class: "actions" }, send, h("p", { id: "compose-send-hint", class: "hint" }, MESSAGES.sendHint));
  const chips = labelChips(
    () => addLabel(),
    (i) => removeLabel(i),
  );
  const root = h("section", { class: "composer", "aria-label": "Reply", "aria-busy": "false" });
  const newThread = button(MESSAGES.newThread, () => enterNewThread(), "plain");

  const target = (): Target | null => (mode === "new" ? { kind: "new" } : threadId === null ? null : { kind: "reply", thread: threadId });
  const sameTarget = (a: Target | null, b: Target | null): boolean =>
    a !== null && b !== null && a.kind === b.kind && (a.kind === "new" || (b.kind === "reply" && a.thread === b.thread));
  const draft = (): Draft | null => {
    const t = target();
    return t === null ? null : deps.drafts.get(t);
  };

  /** Disables, makes read-only or opens every control for the current state. */
  const applyLocks = (): void => {
    const busy = sending !== null && sameTarget(sending, target());
    const closed = archived;
    text.readOnly = busy;
    channel.readOnly = busy;
    text.disabled = closed;
    channel.disabled = closed;
    chips.lock(closed ? "closed" : busy ? "sending" : "open");
    cancel.disabled = busy;
    send.disabled = closed || sending !== null || level === "over";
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
    if (d === null) {
      // Nothing to post to; on an archived board the reason still shows.
      root.replaceChildren(...(archived ? [alert] : []));
      applyLocks();
      return;
    }
    setAttr(root, "aria-label", mode === "new" ? MESSAGES.newThread : "Reply");
    textLabel.textContent = mode === "new" ? MESSAGES.firstMessageLabel : MESSAGES.replyLabel;
    text.value = d.text;
    channel.value = d.channel;
    chips.input.value = d.labelInput;
    chips.draw(d.labels);
    if (!archived) alert.textContent = "";
    updateCounter(false);
    const parts: HTMLElement[] = mode === "new" ? [head, channelField] : [];
    root.replaceChildren(...parts, textLabel, text, counter, chips.root, alert, said, actions);
    applyLocks();
  };

  const showError = (message: string, focus: HTMLElement | null): void => {
    alert.textContent = message;
    labelError = false;
    focus?.focus();
  };

  /** Adds what the label field holds. False when it was refused (the reason is shown). */
  const addLabel = (): boolean => {
    const d = draft();
    if (d === null || sending !== null || archived) return false;
    const raw = chips.input.value;
    if (raw.trim() === "") return true;
    const parsed = parseLabel(raw, d.labels);
    if ("error" in parsed) {
      showError(parsed.error, chips.input);
      labelError = true;
      return false;
    }
    if ("label" in parsed) d.labels = [...d.labels, parsed.label];
    d.labelInput = "";
    chips.input.value = "";
    alert.textContent = "";
    chips.draw(d.labels);
    chips.input.focus();
    return true;
  };

  const removeLabel = (index: number): void => {
    const d = draft();
    if (d === null || sending !== null || archived) return;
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
    if (t === null || d === null || sending !== null || archived) return;
    if (chips.input.value.trim() !== "" && !addLabel()) return;
    const problem = t.kind === "new" ? channelProblem(d.channel) : null;
    if (problem !== null) return showError(problem, channel);
    const textIssue = textProblem(d.text);
    if (textIssue !== null) return showError(textIssue, text);
    const key = keyForSend(t, d, makeKey);
    sending = t;
    alert.textContent = "";
    said.textContent = "";
    applyLocks();
    let posted: Posted;
    try {
      posted = await deps.send(t, { channel: d.channel, text: d.text, labels: d.labels }, key);
    } catch (err) {
      sending = null;
      if (keyRefused(err)) d.key = null;
      const failure = postFailure(err, t);
      if (failure.archived) state.markArchived();
      applyLocks();
      if (sameTarget(t, target())) showError(failure.text, null);
      return;
    }
    sending = null;
    deps.drafts.drop(t);
    const here = sameTarget(t, target());
    if (t.kind === "new") {
      mode = "reply";
      void state.postedThread(posted.message);
    } else {
      if (here) hooks.beforeReply();
      state.posted(posted.message);
    }
    layout();
    if (here || t.kind === "new") {
      text.focus();
      said.textContent = MESSAGES.posted;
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
    if (labelError && !archived) {
      labelError = false;
      alert.textContent = "";
    }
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
      stop();
    },
  };
}
