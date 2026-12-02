// The boards screen, for the instance credential (design decision 13): every board on the server,
// active and archived, with when it was made, a form to create one, and Archive for an active
// board other than main. The instance credential cannot read board content (the server answers it
// 403), so a row has no "Open": reading a board needs that board's token, and the screen says so.
// It calls the board routes only (list, create, archive), never a board's content or its feed.

import { h, setAttr } from "../dom";
import type { Api, BoardInfo } from "../api";
import { begin, failed, loading, ready, type Loadable } from "../board-load";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import { createBoardForm } from "./board-create";
import { timeLabel } from "./format";
import { button, readError } from "./parts";

/** A board's state in words, with the state in a data attribute for the stylesheet. */
export function stateTag(archived: boolean): HTMLElement {
  return h("span", { class: "tag board-state", "data-state": archived ? "archived" : "active" }, archived ? MESSAGES.boardArchived : MESSAGES.boardActive);
}

/** What a row's actions may do: show a board as the server now has it, and say what happened. */
export type RowContext = { row: HTMLElement; update(board: BoardInfo): void; announce(text: string): void };

/** What a row offers besides its facts. */
export type RowActions = (board: BoardInfo, context: RowContext) => Node | null;

export type BoardsScreen = { root: HTMLElement; focus: HTMLElement; dispose(): void };

/** `status`: the page's polite status line, where "Board created" and the like are said. */
export function boardsScreen(api: Api, status: HTMLElement, rowActions: RowActions = () => null): BoardsScreen {
  let list: Loadable<BoardInfo[]> = loading;
  let gen = 0;
  let gone = false;
  const area = h("div", { class: "board-list-area" });
  const title = h("h2", { id: "boards-title", class: "screen-title", tabindex: "-1" }, MESSAGES.boardsTitle);

  const row = (board: BoardInfo): HTMLElement => {
    const li = h("li", { class: "board-row" });
    const facts = h(
      "div",
      { class: "board-facts" },
      h("span", { class: "board-name" }, displayText(board.id)),
      stateTag(board.archived),
      h("span", { class: "board-created" }, MESSAGES.boardCreatedAt, timeLabel(board.created_at_ms)),
    );
    li.append(facts);
    const actions = rowActions(board, { row: li, update: (next) => update(next), announce: (text) => void (status.textContent = text) });
    if (actions !== null) li.append(h("div", { class: "board-actions" }, actions));
    return li;
  };

  const draw = (): void => {
    if (list.state === "loading") {
      area.replaceChildren(h("p", { class: "hint" }, MESSAGES.boardsLoading));
      return;
    }
    if (list.state === "failed") {
      const { text, retry } = readError(list.error, MESSAGES.boardsFailed);
      const parts: Node[] = [h("p", { class: "error", role: "alert" }, text)];
      if (retry) parts.push(button("Retry", () => void load(), "plain"));
      area.replaceChildren(...parts);
      return;
    }
    const boards = list.value;
    const ul = h("ul", { class: "board-rows", "aria-labelledby": "boards-title" }, ...boards.map(row));
    area.replaceChildren(boards.length === 0 ? h("p", { class: "hint" }, MESSAGES.boardsEmpty) : ul);
    if (list.refreshing) setAttr(area, "aria-busy", "true");
    else setAttr(area, "aria-busy", "false");
  };

  const load = async (): Promise<void> => {
    const mine = ++gen;
    list = begin(list, true);
    draw();
    try {
      const boards = await api.boards();
      if (mine === gen && !gone) list = ready(boards);
    } catch (error) {
      if (mine === gen && !gone) list = failed(list, error);
    }
    if (!gone) draw();
  };

  /** Shows `board` as the server now has it: replaced in place, or added at the end (the list is oldest first). */
  const update = (board: BoardInfo): void => {
    gen++;
    if (list.state !== "ready") return void load();
    const has = list.value.some((x) => x.id === board.id);
    list = ready(has ? list.value.map((x) => (x.id === board.id ? board : x)) : [...list.value, board]);
    draw();
  };

  const create = createBoardForm(
    (name) => api.createBoard(name),
    (board) => {
      update(board);
      status.textContent = MESSAGES.boardCreated(board.id);
    },
  );

  const root = h(
    "section",
    { class: "boards-screen", "aria-labelledby": "boards-title" },
    title,
    h("p", { class: "lede" }, MESSAGES.boardsReadNote),
    area,
    create.root,
  );
  void load();
  return {
    root,
    focus: title,
    dispose: () => {
      gone = true;
    },
  };
}
