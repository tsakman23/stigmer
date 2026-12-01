// Pieces every screen uses: the brand, a panel with a heading, labelled fields, the alert line.

import { h } from "../dom";
import { Forbidden, Network, NotFound, RateLimited, Unauthorized } from "../api";
import { MESSAGES } from "../messages";

/**
 * A screen: its root element, what gets the keyboard focus when it appears (its first field, or
 * its heading), and a message to announce once it is on the page. The message goes into an
 * alert line that was attached empty, which screen readers announce reliably.
 */
export type Screen = {
  root: HTMLElement;
  focus?: HTMLElement;
  announce?: { line: HTMLElement; text: string };
  /** Called when the screen is replaced: stops what it started (live updates, timers). */
  dispose?: () => void;
};

/** The brand: a mark drawn by the stylesheet and the name. */
export function brand(): HTMLElement {
  return h("span", { class: "brand" }, h("span", { class: "brand-mark", "aria-hidden": "true" }), "stigmer");
}

/** A screen heading that can take focus from script (not from Tab). */
export function heading(title: string, props: Record<string, string> = {}): HTMLElement {
  return h("h1", { id: "screen-title", tabindex: "-1", ...props }, title);
}

/** A centred panel with the brand, `title` as its heading and `children`. */
export function panel(title: HTMLElement, ...children: (Node | string)[]): HTMLElement {
  return h(
    "section",
    { class: "panel", "aria-labelledby": "screen-title" },
    h("div", { class: "panel-brand" }, brand()),
    title,
    ...children,
  );
}

/** The id of the hint under the control with id `id`. */
const hintId = (id: string): string => `${id}-hint`;

/**
 * An input for secrets and names: no autocomplete, spellcheck or capitals. `withHint` ties it
 * to the hint `field` adds under it.
 */
export function input(
  id: string,
  type: "text" | "password",
  options: { withHint?: boolean; readOnly?: boolean } = {},
): HTMLInputElement {
  const props: Record<string, string> = {
    id,
    name: id,
    type,
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off",
  };
  if (options.withHint === true) props["aria-describedby"] = hintId(id);
  if (options.readOnly === true) props.readonly = "";
  return h("input", props) as HTMLInputElement;
}

/** A label tied to `control` by id, the control, and an optional hint tied by aria-describedby. */
export function field(label: string, control: HTMLInputElement, hint?: string): HTMLElement {
  const parts: HTMLElement[] = [h("label", { for: control.id }, label), control];
  if (hint !== undefined) parts.push(h("p", { id: hintId(control.id), class: "hint" }, hint));
  return h("div", { class: "field" }, ...parts);
}

/**
 * The line where a screen's errors appear; screen readers announce each change. It is always
 * made empty: text is set once it is on the page (see `Screen.announce`).
 */
export function alertLine(): HTMLElement {
  return h("p", { class: "error", role: "alert" });
}

/** A real button with a click handler. */
export function button(label: string, onClick: () => void, kind: "primary" | "plain" | "link" = "primary"): HTMLButtonElement {
  const el = h("button", { type: "button", class: `button ${kind}` }, label) as HTMLButtonElement;
  el.addEventListener("click", onClick);
  return el;
}

/** Runs `fn` when Enter is pressed in `control`. */
export function onEnter(control: HTMLElement, fn: () => void): void {
  control.addEventListener("keydown", (event) => {
    if ((event as KeyboardEvent).key === "Enter") {
      event.preventDefault();
      fn();
    }
  });
}

/**
 * Plain words for a failed board read, and whether trying again can help. `fallback` names
 * what failed; `notFound` is said for a 404.
 */
export function readError(err: unknown, fallback: string, notFound: string = MESSAGES.boardNotFound): { text: string; retry: boolean } {
  if (err instanceof NotFound) return { text: notFound, retry: false };
  if (err instanceof Forbidden) return { text: MESSAGES.boardForbidden, retry: false };
  // The app has already gone back to sign-in; this is only seen if it has not.
  if (err instanceof Unauthorized) return { text: MESSAGES.sessionEnded, retry: false };
  if (err instanceof RateLimited) return { text: MESSAGES.slowDown, retry: true };
  if (err instanceof Network) return { text: MESSAGES.unreachableRetry, retry: true };
  return { text: fallback, retry: true };
}

/** Disables `buttons` while `work` runs, so a request is not sent twice. */
export async function busy(buttons: HTMLButtonElement[], work: () => Promise<void>): Promise<void> {
  if (buttons.some((b) => b.disabled)) return;
  for (const b of buttons) b.disabled = true;
  try {
    await work();
  } finally {
    for (const b of buttons) b.disabled = false;
  }
}
