// A confirmation for an action that cannot be undone (archiving a board, removing a member,
// revoking a token): an inline panel (role alertdialog, labelled and described; dom.ts allows no
// <dialog>) that says what the action does. The focus starts on Cancel, the safe choice; Escape
// cancels; only Cancel, Escape or a finished action close it, never a click elsewhere. While the
// request is out nothing in it can be used; a refusal keeps it open with the reason. An optional
// field (archive's typed name) sits above the buttons, and the action waits until `ready` says so.

import { h, setAttr } from "../dom";
import { MESSAGES } from "../messages";
import { alertLine, button } from "./parts";

export type ConfirmOptions = {
  /** The prefix of the panel's ids (`<id>-title`, `<id>-desc`): unique on the page. */
  id: string;
  /** The panel's class, for the stylesheet. */
  className?: string;
  title: string;
  effect: string;
  /** The confirming button's words, and what it says while the request is out. */
  action: string;
  working: string;
  /** Content between the effect and the buttons, such as a field to type a name into. */
  field?: HTMLElement;
  /** Controls in `field` that are disabled while the request is out. */
  controls?: (HTMLInputElement | HTMLButtonElement)[];
  /** Whether the action may be taken now; always, when not given. */
  ready?: () => boolean;
  /** Sends the request and does what follows a success; a failure it throws is shown by `failure`. */
  run: () => Promise<void>;
  failure: (err: unknown) => string;
  /** Where the focus goes after a refusal; Cancel when not given. */
  afterError?: () => HTMLElement;
  onCancel: () => void;
};

export type ConfirmPanel = {
  root: HTMLElement;
  cancel: HTMLButtonElement;
  /** Updates the buttons after something `ready` reads has changed. */
  sync(): void;
  /** Takes the action, if it may be taken now (as the confirming button does). */
  go(): Promise<void>;
  /** True while the request is out. */
  working(): boolean;
};

export function confirmPanel(options: ConfirmOptions): ConfirmPanel {
  let working = false;
  const ready = (): boolean => options.ready?.() ?? true;
  const error = alertLine();
  const cancel = button(MESSAGES.cancel, () => {
    if (!working) options.onCancel();
  }, "plain");
  const confirm = button(options.action, () => void go(), "primary");
  setAttr(confirm, "class", "button danger");
  const sync = (): void => {
    confirm.disabled = working || !ready();
    cancel.disabled = working;
    for (const control of options.controls ?? []) control.disabled = working;
    confirm.textContent = working ? options.working : options.action;
  };
  const go = async (): Promise<void> => {
    if (working || !ready()) return;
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
      (options.afterError?.() ?? cancel).focus();
    }
  };
  const parts: Node[] = [
    h("h2", { id: `${options.id}-title`, class: "section-title" }, options.title),
    h("p", { id: `${options.id}-desc` }, options.effect),
  ];
  if (options.field !== undefined) parts.push(options.field);
  const root = h(
    "section",
    {
      class: options.className ?? "action-confirm",
      role: "alertdialog",
      "aria-labelledby": `${options.id}-title`,
      "aria-describedby": `${options.id}-desc`,
    },
    ...parts,
    error,
    h("div", { class: "actions" }, cancel, confirm),
  );
  root.addEventListener("keydown", (event) => {
    if ((event as KeyboardEvent).key !== "Escape") return;
    event.preventDefault();
    if (!working) options.onCancel();
  });
  sync();
  return { root, cancel, sync, go, working: () => working };
}
