// The signed-in frame: a header naming the board, who you are and how to leave, and the board's
// panes below it. Every name here comes from the server or the person and is only ever text.

import { h } from "../dom";
import { Network } from "../api";
import { BoardState } from "../board";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import type { SessionStore, SignInState } from "../session";
import { panesView, type PanesOptions } from "./panes";
import { alertLine, brand, busy, button, heading, type Screen } from "./parts";

/** What the header says the session covers. */
function scopeText(state: SignInState): string {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== undefined) return `board ${displayText(state.me.board)}`;
  return "whole server";
}

/**
 * The board this session reads: its own board for a board credential, `main` in local mode
 * (which has only that board for now), none for the instance credential, which the server does
 * not let read board data.
 */
export function boardOf(state: SignInState): string | null {
  if (state.mode === "local") return "main";
  return state.me?.scope === "board" ? (state.me.board ?? null) : null;
}

/** The open board's panes, loading as soon as they are made; a note when there is no board. */
function boardBody(store: SessionStore, state: SignInState, options: PanesOptions): HTMLElement {
  const board = boardOf(state);
  if (board === null) return h("p", { class: "placeholder" }, MESSAGES.boardsLater);
  const boardState = new BoardState(store.api, board);
  const view = panesView(boardState, options);
  void boardState.loadChannels();
  return view;
}

export function shellScreen(store: SessionStore, state: SignInState, options: PanesOptions = {}): Screen {
  const error = alertLine();
  // The header's heading names what is open; focus lands on it after sign-in.
  const title = heading(scopeText(state), { class: "scope" });
  const me = state.me;
  const who = h("span", { class: "you" }, "you: ", h("strong", null, displayText(me?.principal ?? "unknown")));
  if (me?.kind !== undefined) who.append(" ", h("span", { class: "tag" }, me.kind));
  const leave =
    state.mode === "local"
      ? button("Change name", () => void store.signOut(), "plain")
      : button(
          "Sign out",
          () =>
            void busy([leave], async () => {
              error.textContent = "";
              try {
                await store.signOut();
              } catch (err) {
                // A 401 already took us back to sign-in; anything else is said here.
                error.textContent = err instanceof Network ? MESSAGES.unreachable : MESSAGES.signOutFailed;
              }
            }),
          "plain",
        );
  const root = h(
    "div",
    { class: "shell" },
    h(
      "header",
      { class: "topbar" },
      brand(),
      title,
      h("span", { class: "spacer" }),
      who,
      leave,
    ),
    h("main", { class: "board" }, error, boardBody(store, state, options)),
  );
  return { root, focus: title };
}
