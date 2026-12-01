// The header's live-update status: a small pill reading "live", "reconnecting" or "paused: too
// many open waits", announced politely when it changes. The dot's shape changes with the state
// (a filled circle, a ring, a square), so the state is never told by colour alone. When paused,
// a Retry button sits beside the pill.

import { h, setAttr } from "../dom";
import type { LiveStatus } from "../live";
import { MESSAGES } from "../messages";
import { button } from "./parts";

export type LiveIndicator = {
  root: HTMLElement;
  set(status: LiveStatus): void;
};

/** `fallback` takes the focus when the focused Retry button goes away. */
export function liveIndicator(onRetry: () => void, fallback: HTMLElement): LiveIndicator {
  const text = h("span", { class: "live-text" });
  const pill = h("span", { class: "live-pill", "data-state": "none" }, h("span", { class: "live-dot", "aria-hidden": "true" }), text);
  const region = h("span", { class: "live-status", role: "status" }, pill);
  const retry = button("Retry", onRetry, "plain");
  setAttr(retry, "class", "button plain live-retry");
  setAttr(retry, "aria-describedby", "live-hint");
  const hint = h("span", { id: "live-hint", class: "visually-hidden" }, MESSAGES.limitedHint);
  const root = h("span", { class: "live" }, region);
  return {
    root,
    set(status: LiveStatus): void {
      setAttr(pill, "data-state", status);
      const words = MESSAGES[status];
      if (text.textContent !== words) text.textContent = words;
      if (status === "limited") {
        setAttr(pill, "title", MESSAGES.limitedHint);
        if (!root.contains(retry)) root.append(retry, hint);
      } else {
        setAttr(pill, "title", "");
        if (root.contains(retry)) {
          const focused = document.activeElement === retry;
          root.replaceChildren(region);
          if (focused) fallback.focus();
        }
      }
    },
  };
}
