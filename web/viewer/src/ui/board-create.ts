// The form that creates a board: one labelled field with the name rules as its hint, checked
// before sending (src/boards.ts), and the server's answer in plain words. The name typed is kept
// when anything fails, and cleared once the board exists.

import { h, setAttr } from "../dom";
import type { BoardInfo } from "../api";
import { boardNameProblem, createFailure } from "../boards";
import { MESSAGES } from "../messages";
import { alertLine, busy, button, field, input, onEnter } from "./parts";

export type CreateBoardForm = {
  root: HTMLElement;
  /** The name field, which takes the focus when the form is shown. */
  field: HTMLInputElement;
};

/**
 * `create` sends the request; `onCreated` is told the new board. Enter in the field sends only a
 * valid name: an invalid one shows why, like the button does, and sends nothing.
 */
export function createBoardForm(create: (name: string) => Promise<BoardInfo>, onCreated: (board: BoardInfo) => void): CreateBoardForm {
  const name = input("board-name", "text", { withHint: true });
  const error = alertLine();
  setAttr(error, "id", "board-name-error");
  setAttr(name, "aria-describedby", "board-name-hint board-name-error");
  const refuse = (text: string): void => {
    error.textContent = text;
    setAttr(name, "aria-invalid", "true");
    name.focus();
  };
  const submit = async (): Promise<void> => {
    // Exactly what was typed: the server does not trim, so neither does the page.
    const value = name.value;
    const problem = boardNameProblem(value);
    if (problem !== null) {
      refuse(problem);
      return;
    }
    error.textContent = "";
    setAttr(name, "aria-invalid", "false");
    let board: BoardInfo;
    try {
      board = await create(value);
    } catch (err) {
      refuse(createFailure(err));
      return;
    }
    name.value = "";
    onCreated(board);
  };
  const send = button(MESSAGES.createBoard, () => void busy([send], submit));
  onEnter(name, () => void busy([send], submit));
  const root = h(
    "section",
    { class: "board-create", "aria-labelledby": "board-create-title" },
    h("h2", { id: "board-create-title", class: "section-title" }, MESSAGES.createTitle),
    field(MESSAGES.boardNameLabel, name, MESSAGES.boardNameHint),
    error,
    h("div", { class: "actions" }, send),
  );
  return { root, field: name };
}
