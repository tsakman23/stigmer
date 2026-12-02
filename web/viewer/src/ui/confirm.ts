// A confirmation for an action that cannot be undone (removing a member, revoking a token): an
// inline panel (role alertdialog, labelled and described; dom.ts allows no <dialog>) that says
// what the action does. The focus starts on Cancel, the safe choice; Escape cancels; only Cancel,
// Escape or a finished action close it, never a click elsewhere. While the request is out nothing
// in it can be used; a refusal keeps it open with the reason. One is open at a time on a screen,
// so its ids are fixed.

import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { alertLine, button } from "./parts";

export type ConfirmOptions = {
  title: string;
  effect: string;
  /** The confirming button's words, and what it says while the request is out. */
  action: string;
  working: string;
  /** Sends the request and does what follows a success; a failure it throws is shown by `failure`. */
  run: () => Promise<void>;
  failure: (err: unknown) => string;
  onCancel: () => void;
};

export type ConfirmPanel = { root: HTMLElement; cancel: HTMLButtonElement };

export function confirmPanel(options: ConfirmOptions): ConfirmPanel {
  let working = false;
  const error = alertLine();
  const cancel = button(MESSAGES.cancel, () => {
    if (!working) options.onCancel();
  }, "plain");
  const confirm = button(options.action, () => void go(), "primary");
  setAttr(confirm, "class", "button danger");
  const sync = (): void => {
    confirm.disabled = working;
    cancel.disabled = working;
    confirm.textContent = working ? options.working : options.action;
  };
  const go = async (): Promise<void> => {
    if (working) return;
    working = true;
    error.textContent = "";
    sync();
    try {
      await options.run();
      working = false;
      sync();
    } catch (err) {
      working = false;
      sync();
      error.textContent = options.failure(err);
      cancel.focus();
    }
  };
  const root = h(
    "section",
    { class: "action-confirm", role: "alertdialog", "aria-labelledby": "confirm-title", "aria-describedby": "confirm-desc" },
    h("h3", { id: "confirm-title", class: "section-title" }, options.title),
    h("p", { id: "confirm-desc" }, options.effect),
    error,
    h("div", { class: "actions" }, cancel, confirm),
  );
  root.addEventListener("keydown", (event) => {
    if ((event as KeyboardEvent).key !== "Escape") return;
    event.preventDefault();
    if (!working) options.onCancel();
  });
  sync();
  return { root, cancel };
}
