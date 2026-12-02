// Archiving a board, which cannot be undone: an inline panel (role alertdialog, labelled and
// described; dom.ts allows no <dialog>) that says what archiving does, in words true for the
// mode and the person, and asks for the board's name typed exactly (case matters) before Archive
// is enabled. The focus starts on Cancel, the safe choice; Escape cancels; only Cancel, Escape or
// a finished archive close it, never a click elsewhere. While the request is out nothing in it can
// be used; a refusal keeps it open with the reason.

import { h, setAttr } from "../dom";
import { archiveFailure } from "../boards";
import { MESSAGES } from "../messages";
import { alertLine, button, field, input, onEnter } from "./parts";

/** Whose archive this is: local mode, a board admin's own board, or the instance credential's. */
export type ArchiveEffect = "local" | "own" | "instance";

const EFFECT: Record<ArchiveEffect, string> = {
  local: MESSAGES.archiveEffectLocal,
  own: MESSAGES.archiveEffectOwn,
  instance: MESSAGES.archiveEffectInstance,
};

export type ArchivePanel = { root: HTMLElement; cancel: HTMLButtonElement };

/**
 * `archive` sends the request and does what follows a success (the panel is the caller's to
 * remove then); a failure it throws is shown here. `onCancel` removes the panel.
 */
export function archivePanel(board: string, effect: ArchiveEffect, archive: () => Promise<void>, onCancel: () => void): ArchivePanel {
  let working = false;
  const name = input("archive-confirm-name", "text");
  const error = alertLine();
  const cancel = button(MESSAGES.cancel, () => {
    if (!working) onCancel();
  }, "plain");
  const confirm = button(MESSAGES.archiveBoard, () => void run(), "primary");
  setAttr(confirm, "class", "button danger");
  const typed = (): boolean => name.value === board;
  const sync = (): void => {
    confirm.disabled = working || !typed();
    cancel.disabled = working;
    name.disabled = working;
    confirm.textContent = working ? MESSAGES.archiving : MESSAGES.archiveBoard;
  };
  const run = async (): Promise<void> => {
    if (working || !typed()) return;
    working = true;
    error.textContent = "";
    sync();
    try {
      await archive();
      working = false;
      sync();
    } catch (err) {
      working = false;
      sync();
      error.textContent = archiveFailure(err);
      name.focus();
    }
  };
  name.addEventListener("input", sync);
  onEnter(name, () => void run());
  const root = h(
    "section",
    { class: "archive-confirm", role: "alertdialog", "aria-labelledby": "archive-title", "aria-describedby": "archive-desc" },
    h("h2", { id: "archive-title", class: "section-title" }, MESSAGES.archiveTitle(board)),
    h("p", { id: "archive-desc" }, EFFECT[effect]),
    field(MESSAGES.archiveTypeLabel(board), name),
    error,
    h("div", { class: "actions" }, cancel, confirm),
  );
  root.addEventListener("keydown", (event) => {
    if ((event as KeyboardEvent).key !== "Escape") return;
    event.preventDefault();
    if (!working) onCancel();
  });
  sync();
  return { root, cancel };
}
