// The signed-in frame: a header naming the board, who you are, the live-update status and how to
// leave, and the board's panes below it. Every name here comes from the server or the person and
// is only ever text.

import { h } from "../dom";
import { Network } from "../api";
import { BoardState } from "../board";
import { Live, type LiveOptions, type Timers, type Visibility } from "../live";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import type { SessionStore, SignInState } from "../session";
import { liveIndicator } from "./live-status";
import { panesView, type PanesOptions } from "./panes";
import { alertLine, brand, busy, button, heading, type Screen } from "./parts";

/** What the shell needs from its surroundings: the panes' options, timers and the page's visibility. */
export type ShellOptions = PanesOptions & {
  timers?: Timers;
  visibility?: Visibility;
  /** Overrides for the live updates (chunk length, backoff); tests use them. */
  live?: Pick<LiveOptions, "chunkSeconds" | "backoff">;
};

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

type BoardBody = { root: HTMLElement; status: HTMLElement | null; dispose(): void };

/**
 * The open board's panes, loading as soon as they are made, and its live updates: one Live per
 * board, started once the first channel list has loaded and stopped by dispose(). A note when
 * there is no board.
 */
function boardBody(store: SessionStore, state: SignInState, options: ShellOptions, title: HTMLElement): BoardBody {
  const board = boardOf(state);
  if (board === null) return { root: h("p", { class: "placeholder" }, MESSAGES.boardsLater), status: null, dispose: () => {} };
  const timers = options.timers;
  const boardState = new BoardState(store.api, board, { me: state.me?.principal ?? null, ...(timers ? { timers } : {}) });
  let live: Live | null = null;
  const indicator = liveIndicator(() => live?.retry(), title);
  live = new Live(
    store.api,
    board,
    {
      onEvents: (events) => boardState.applyEvents(events),
      onStatus: (status) => indicator.set(status),
      onResync: () => void boardState.refresh(),
    },
    {
      ...options.live,
      ...(timers ? { timers } : {}),
      ...(options.visibility ? { visibility: options.visibility } : {}),
    },
  );
  const unsubscribe = boardState.subscribe((s) => {
    if (s.channels.state === "ready") live?.start();
  });
  const panesOptions: PanesOptions = {
    ...(options.narrow ? { narrow: options.narrow } : {}),
    // Refresh reloads the lists; a feed that is not live reconnects now.
    onRefresh: () => {
      if (live !== null && live.status !== "live") live.retry();
    },
  };
  const view = panesView(boardState, panesOptions);
  void boardState.loadChannels();
  return {
    root: view,
    status: indicator.root,
    dispose: () => {
      live?.stop();
      unsubscribe();
      boardState.dispose();
    },
  };
}

export function shellScreen(store: SessionStore, state: SignInState, options: ShellOptions = {}): Screen {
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
  const body = boardBody(store, state, options, title);
  const bar = h("header", { class: "topbar" }, brand(), title);
  if (body.status !== null) bar.append(body.status);
  bar.append(h("span", { class: "spacer" }), who, leave);
  const root = h("div", { class: "shell" }, bar, h("main", { class: "board" }, error, body.root));
  return { root, focus: title, dispose: body.dispose };
}
