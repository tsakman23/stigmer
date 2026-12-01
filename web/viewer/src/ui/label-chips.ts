// The labels row of the composer: a field for "key=value", an Add button (Enter adds too), and
// the labels added so far as chips, each with a Remove button (Delete or Backspace on it removes
// too). A label's key and value come from the person and are untrusted text like any message:
// shown through displayText as text nodes, never put in an attribute (ADR 0020).

import type { Label } from "../api";
import { h } from "../dom";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { button } from "./parts";

export type LabelChips = {
  /** The label field, the Add button, its hint and the chips. */
  root: HTMLElement;
  input: HTMLInputElement;
  /** Draws `labels`; `focusAt` focuses the chip at that index (or the field when there is none). */
  draw(labels: readonly Label[], focusAt?: number): void;
  /** Read-only while sending, disabled when posting is closed. */
  lock(state: "open" | "sending" | "closed"): void;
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
  const list = h("ul", { class: "chips", "aria-label": MESSAGES.labelsToPost });
  let removers: HTMLButtonElement[] = [];
  let locked: "open" | "sending" | "closed" = "open";
  const root = h(
    "div",
    { class: "field compose-labels" },
    h("label", { for: "compose-label" }, MESSAGES.labelsLabel),
    h("div", { class: "label-entry" }, input, add),
    h("p", { id: "compose-label-hint", class: "hint" }, MESSAGES.labelsHint),
    list,
  );

  const apply = (): void => {
    input.readOnly = locked !== "open";
    input.disabled = locked === "closed";
    add.disabled = locked !== "open";
    for (const r of removers) r.disabled = locked !== "open";
  };

  return {
    root,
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
      apply();
      if (focusAt !== undefined) (removers[Math.min(focusAt, removers.length - 1)] ?? input).focus();
    },
    lock(state) {
      locked = state;
      apply();
    },
  };
}
