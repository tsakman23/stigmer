// The header's live-update status: a small pill reading "live", "reconnecting", "paused: too
// many open waits" or "Live updates stopped", announced politely when it changes. The dot's shape
// changes with the state (a filled circle, a ring, a square, a cross), so the state is never told
// by colour alone. When paused or stopped, a Retry button sits beside the pill; when stopped, a
// short note says why. When the session ended there is no pill: the page goes to sign-in.

import { h, setAttr } from "../dom";
import type { LiveStatus, StopReason } from "../live";
import { MESSAGES } from "../messages";
import { button } from "./parts";

export type LiveIndicator = {
  root: HTMLElement;
  set(status: LiveStatus, reason?: StopReason): void;
};

/** Why live updates stopped, in plain words. */
function stopNote(reason: StopReason | undefined): string {
  if (reason === "forbidden") return MESSAGES.stoppedForbidden;
  if (reason === "not_found") return MESSAGES.stoppedNotFound;
  return MESSAGES.stoppedOther;
}

/** `fallback` takes the focus when the focused Retry button goes away. */
export function liveIndicator(onRetry: () => void, fallback: HTMLElement): LiveIndicator {
  const text = h("span", { class: "live-text" });
  const pill = h("span", { class: "live-pill", "data-state": "none" }, h("span", { class: "live-dot", "aria-hidden": "true" }), text);
  const note = h("span", { class: "live-note" });
  const region = h("span", { class: "live-status", role: "status" }, pill, note);
  const retry = button(MESSAGES.retry, onRetry, "plain");
  setAttr(retry, "class", "button plain live-retry");
  setAttr(retry, "aria-describedby", "live-hint");
  const hint = h("span", { id: "live-hint", class: "visually-hidden" }, MESSAGES.limitedHint);
  const root = h("span", { class: "live" }, region);

  const setText = (el: HTMLElement, words: string): void => {
    if (el.textContent !== words) el.textContent = words;
  };
  const withRetry = (on: boolean): void => {
    if (on) {
      if (!root.contains(retry)) root.append(retry, hint);
      return;
    }
    if (!root.contains(retry)) return;
    const focused = document.activeElement === retry;
    root.replaceChildren(region);
    if (focused) fallback.focus();
  };

  return {
    root,
    set(status: LiveStatus, reason?: StopReason): void {
      if (status === "stopped" && reason === "signed_out") {
        setAttr(pill, "data-state", "none");
        setText(text, "");
        setText(note, "");
        withRetry(false);
        return;
      }
      setAttr(pill, "data-state", status);
      setText(text, MESSAGES[status]);
      setText(note, status === "stopped" ? stopNote(reason) : "");
      setAttr(pill, "title", status === "limited" ? MESSAGES.limitedHint : "");
      withRetry(status === "limited" || status === "stopped");
    },
  };
}
