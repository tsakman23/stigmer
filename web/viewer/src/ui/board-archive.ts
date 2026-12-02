// Archiving a board, which cannot be undone: the shared confirmation (ui/confirm.ts) saying what
// archiving does, in words true for the mode and the person, with the board's name to type
// exactly (case matters) before Archive is enabled. Enter in the field archives once the name
// matches; a refusal puts the focus back in the field.

import { archiveFailure } from "../boards";
import { MESSAGES } from "../messages";
import { confirmPanel } from "./confirm";
import { field, input, onEnter } from "./parts";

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
  const name = input("archive-confirm-name", "text");
  const panel = confirmPanel({
    id: "archive",
    className: "archive-confirm",
    title: MESSAGES.archiveTitle(board),
    effect: EFFECT[effect],
    action: MESSAGES.archiveBoard,
    working: MESSAGES.archiving,
    field: field(MESSAGES.archiveTypeLabel(board), name),
    controls: [name],
    ready: () => name.value === board,
    run: archive,
    failure: archiveFailure,
    afterError: () => name,
    onCancel,
  });
  name.addEventListener("input", () => panel.sync());
  onEnter(name, () => void panel.go());
  return { root: panel.root, cancel: panel.cancel };
}
