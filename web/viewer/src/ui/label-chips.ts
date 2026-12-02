// The composer's labels: a "Labels" button (with the count when labels are set) that opens a
// small popover holding the "key=value" field, an Add button (Enter adds too), the field's hint and
// its error; and, beside the button, the labels added so far as chips, each with a Remove button
// (Delete or Backspace on it removes too).
//
// The popover is a disclosure of plain elements (the button has aria-expanded and aria-controls,
// the popover follows it in the tab order), not a dialog or an ARIA menu. It is only on the page
// while open, so a closed field is never reached by Tab. Opening focuses the field; Enter adds and
// keeps it open, so several labels can be added in a row; Escape closes it and gives the focus back
// to the button; a click outside closes it and leaves the focus where the click put it.
//
// A label's key and value come from the person and are untrusted text like any message: shown
// through displayText as text nodes, never put in an attribute (ADR 0020).

import type { Label } from "../api";
import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { button } from "./parts";

export type LockState = "open" | "sending" | "closed";

export type LabelChips = {
  /** The Labels button and, while open, the popover after it. */
  root: HTMLElement;
  toggle: HTMLButtonElement;
  /** The chips, for the composer's action row. */
  list: HTMLElement;
  input: HTMLInputElement;
  /** Draws `labels`; `focusAt` focuses the chip at that index (or the Labels button when there is none). */
  draw(labels: readonly Label[], focusAt?: number): void;
  /** Read-only while sending (the Labels button disabled), disabled when posting is closed. */
  lock(state: LockState): void;
  open(): void;
  /** Closes the popover; `focusToggle` gives the focus back to the Labels button. */
  close(focusToggle?: boolean): void;
  readonly isOpen: boolean;
  /** Shows why a label was refused, inside the popover (opening it); editing the field clears it. */
  refuse(message: string): void;
};

export const labelText = (l: Label): string => `${displayText(l.key)}=${displayText(l.value)}`;

export function labelChips(onAdd: () => void, onRemove: (index: number) => void): LabelChips {
  const input = h("input", {
    id: "compose-label",
    name: "compose-label",
    type: "text",
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off",
    placeholder: "key=value",
    "aria-describedby": "compose-label-hint",
  }) as HTMLInputElement;
  const add = button(MESSAGES.add, onAdd, "plain");
  const error = h("p", { class: "error", role: "alert" });
  const toggle = h(
    "button",
    { type: "button", class: "button plain labels-toggle", "aria-expanded": "false", "aria-controls": "compose-labels" },
    MESSAGES.labelsLabel,
  ) as HTMLButtonElement;
  const popover = h(
    "div",
    { id: "compose-labels", class: "label-popover", role: "group", "aria-label": MESSAGES.labelsLabel },
    h("label", { for: "compose-label" }, MESSAGES.addLabelLabel),
    h("div", { class: "label-entry" }, input, add),
    h("p", { id: "compose-label-hint", class: "hint" }, MESSAGES.labelsHint),
    error,
  );
  const root = h("div", { class: "compose-labels" }, toggle);
  const list = h("ul", { class: "chips", "aria-label": MESSAGES.labelsToPost });
  let removers: HTMLButtonElement[] = [];
  let locked: LockState = "open";
  let isOpen = false;

  const apply = (): void => {
    input.readOnly = locked !== "open";
    input.disabled = locked === "closed";
    add.disabled = locked !== "open";
    toggle.disabled = locked !== "open";
    for (const r of removers) r.disabled = locked !== "open";
  };

  /** A click anywhere outside the button and the popover closes it; the focus stays put. */
  const outside = (event: Event): void => {
    if (!root.contains(event.target as Node | null)) close();
  };

  function open(): void {
    if (isOpen || locked === "closed") return;
    isOpen = true;
    setAttr(toggle, "aria-expanded", "true");
    root.append(popover);
    document.addEventListener("click", outside);
    input.focus();
  }

  function close(focusToggle = false): void {
    if (!isOpen) return;
    isOpen = false;
    setAttr(toggle, "aria-expanded", "false");
    root.replaceChildren(toggle);
    document.removeEventListener("click", outside);
    error.textContent = "";
    if (focusToggle) toggle.focus();
  }

  toggle.addEventListener("click", () => (isOpen ? close() : open()));
  for (const el of [toggle, input, add]) {
    el.addEventListener("keydown", (event) => {
      if ((event as KeyboardEvent).key !== "Escape" || !isOpen) return;
      // Escape closes the popover only, not the narrow layout's pane as well.
      event.preventDefault();
      event.stopPropagation();
      close(true);
    });
  }
  input.addEventListener("input", () => {
    error.textContent = "";
  });

  return {
    root,
    toggle,
    list,
    input,
    draw(labels, focusAt) {
      removers = [];
      list.replaceChildren(
        ...labels.map((l, i) => {
          const text = labelText(l);
          const remove = h(
            "button",
            { type: "button", class: "chip-remove" },
            h("span", { "aria-hidden": "true" }, "×"),
            h("span", { class: "visually-hidden" }, MESSAGES.removeLabel(text)),
          ) as HTMLButtonElement;
          remove.addEventListener("click", () => onRemove(i));
          remove.addEventListener("keydown", (event) => {
            const key = (event as KeyboardEvent).key;
            if (key === "Delete" || key === "Backspace") {
              event.preventDefault();
              onRemove(i);
            }
          });
          removers.push(remove);
          return h("li", { class: "chip compose-chip" }, h("span", { class: "chip-text" }, text), remove);
        }),
      );
      toggle.textContent = labels.length === 0 ? MESSAGES.labelsLabel : MESSAGES.labelsCount(labels.length);
      apply();
      if (focusAt !== undefined) (removers[Math.min(focusAt, removers.length - 1)] ?? toggle).focus();
    },
    lock(state) {
      locked = state;
      if (state === "closed") close();
      apply();
    },
    open,
    close,
    get isOpen() {
      return isOpen;
    },
    refuse(message) {
      open();
      error.textContent = message;
      input.focus();
    },
  };
}
