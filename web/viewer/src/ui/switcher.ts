// Local mode's board switcher, in the header: a button naming the open board that shows or hides
// a panel listing every board (GET /v1/boards, read each time it opens), archived ones marked, the
// open one marked current. Choosing a board opens it; "New board" shows the create form in the
// panel. Below the list sits what the open board offers (Archive, or why not), given by the shell.
//
// It is a disclosure (a button with aria-expanded and the panel after it in the tab order), not an
// ARIA menu: every item is a plain button, so Tab and Enter work as everywhere else, and Escape
// closes the panel and returns to the button. Board names are only ever text nodes.

import { h, setAttr } from "../dom";
import type { Api, BoardInfo } from "../api";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { createBoardForm } from "./board-create";
import { button, readError } from "./parts";

export type SwitcherOptions = {
  /** Opens `board`; the panel has closed. */
  onSelect(board: string): void;
  /** A board was created here; the shell opens it and says so. */
  onCreated(board: BoardInfo): void;
  /** What the open board offers, drawn under the list each time the panel opens. */
  boardActions(): Node | null;
};

export type Switcher = {
  root: HTMLElement;
  toggle: HTMLButtonElement;
  /** Names the open board on the button, marked when archived. */
  show(board: string, archived: boolean): void;
  open(): void;
  close(focusToggle?: boolean): void;
  readonly isOpen: boolean;
};

export function boardSwitcher(api: Api, options: SwitcherOptions): Switcher {
  let current = "main";
  let open = false;
  let gen = 0;
  const label = h("span", { class: "switcher-label" });
  const toggle = h(
    "button",
    { type: "button", class: "button plain switcher-toggle", "aria-expanded": "false", "aria-controls": "board-menu" },
    h("span", { class: "switcher-caption" }, `${MESSAGES.boardMenu}: `),
    label,
  ) as HTMLButtonElement;
  const list = h("div", { class: "switcher-list" });
  const actions = h("div", { class: "switcher-actions" });
  const panel = h(
    "div",
    { id: "board-menu", class: "switcher-panel", role: "group", "aria-labelledby": "board-menu-title" },
    h("h2", { id: "board-menu-title", class: "switcher-title" }, MESSAGES.boardMenuTitle),
    list,
    actions,
  );
  const root = h("div", { class: "switcher" }, toggle);

  const item = (board: BoardInfo): HTMLElement => {
    const here = board.id === current;
    const choose = h("button", { type: "button", class: "switcher-item" }, h("span", { class: "board-name" }, displayText(board.id))) as HTMLButtonElement;
    if (board.archived) choose.append(" ", h("span", { class: "tag board-state", "data-state": "archived" }, MESSAGES.boardArchived));
    if (here) {
      setAttr(choose, "aria-current", "true");
      choose.append(" ", h("span", { class: "tag board-current" }, MESSAGES.boardCurrent));
    }
    choose.addEventListener("click", () => {
      close(true);
      if (!here) options.onSelect(board.id);
    });
    return h("li", null, choose);
  };

  const load = async (): Promise<void> => {
    const mine = ++gen;
    list.replaceChildren(h("p", { class: "hint" }, MESSAGES.boardsLoading));
    try {
      const boards = await api.boards();
      if (mine !== gen) return;
      list.replaceChildren(h("ul", { class: "switcher-items", "aria-labelledby": "board-menu-title" }, ...boards.map(item)));
    } catch (error) {
      if (mine !== gen) return;
      const { text, retry } = readError(error, MESSAGES.boardsFailed);
      list.replaceChildren(h("p", { class: "error", role: "alert" }, text));
      if (retry) list.append(button("Retry", () => void load(), "plain"));
    }
  };

  const showCreate = (): void => {
    const form = createBoardForm(
      (name) => api.createBoard(name),
      (board) => {
        close(true);
        options.onCreated(board);
      },
    );
    actions.replaceChildren(form.root);
    form.field.focus();
  };

  const drawActions = (): void => {
    const own = options.boardActions();
    actions.replaceChildren(button(MESSAGES.newBoard, showCreate, "plain"));
    if (own !== null) actions.append(own);
  };

  function close(focusToggle = false): void {
    if (!open) return;
    open = false;
    gen++;
    setAttr(toggle, "aria-expanded", "false");
    root.replaceChildren(toggle);
    if (focusToggle) toggle.focus();
  }

  function openPanel(): void {
    if (open) return;
    open = true;
    setAttr(toggle, "aria-expanded", "true");
    drawActions();
    root.append(panel);
    void load();
  }

  toggle.addEventListener("click", () => (open ? close() : openPanel()));
  for (const el of [toggle, panel]) {
    el.addEventListener("keydown", (event) => {
      if ((event as KeyboardEvent).key === "Escape" && open) {
        event.preventDefault();
        close(true);
      }
    });
  }

  return {
    root,
    toggle,
    show(board, archived) {
      current = board;
      label.replaceChildren(h("span", { class: "board-name" }, displayText(board)));
      if (archived) label.append(" ", h("span", { class: "tag board-state", "data-state": "archived" }, MESSAGES.boardArchived));
    },
    open: openPanel,
    close,
    get isOpen() {
      return open;
    },
  };
}
