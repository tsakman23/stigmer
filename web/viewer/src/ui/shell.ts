// The signed-in frame: a header naming the board, who you are, the live-update status and how to
// leave, and below it what the session reads (design decision 13, one credential per session):
// a board credential its own board's panes; the instance credential the boards screen (it may
// not read board content); local mode a board chosen with the header's switcher, `main` first.
// Switching board in local mode stops the old board's live updates and drops its unread counts
// and drafts before the new board opens. Every name here comes from the server or the person and
// is only ever text.

import { h } from "../dom";
import { Network } from "../api";
import { BoardState } from "../board";
import { Drafts } from "../compose";
import type { Env } from "../env";
import { Live } from "../live";
import { MESSAGES } from "../messages";
import { displayText } from "../text";
import type { SessionStore, SignInState } from "../session";
import { archivable } from "../boards";
import { archivePanel, type ArchiveEffect } from "./board-archive";
import { boardsScreen } from "./boards";
import { liveIndicator } from "./live-status";
import { panesView } from "./panes";
import { alertLine, brand, busy, button, heading, type Screen } from "./parts";
import { boardSwitcher, type Switcher } from "./switcher";

/** What the header says the session covers. */
function scopeText(state: SignInState): string {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== undefined) return `board ${displayText(state.me.board)}`;
  return "whole server";
}

/**
 * The board this session reads: its own board for a board credential, the chosen one in local
 * mode (`localBoard`, `main` until another is chosen), none for the instance credential, which
 * the server does not let read board data.
 */
export function boardOf(state: SignInState, localBoard = "main"): string | null {
  if (state.mode === "local") return localBoard;
  return state.me?.scope === "board" ? (state.me.board ?? null) : null;
}

type BoardBody = { root: HTMLElement; status: HTMLElement; state: BoardState; dispose(): void };

/**
 * The open board's panes, loading as soon as they are made, and its live updates: one Live per
 * board, started once the first channel list has loaded and stopped by dispose(). A note when
 * there is no board.
 */
function boardBody(store: SessionStore, board: string, state: SignInState, env: Env, title: HTMLElement): BoardBody {
  const boardState = new BoardState(store.api, board, { me: state.me?.principal ?? null, timers: env.timers });
  const live = new Live(
    store.api,
    board,
    {
      onEvents: (events) => boardState.applyEvents(events),
      onStatus: (status, reason) => indicator.set(status, reason),
      onResync: () => void boardState.refresh(),
    },
    env,
  );
  const indicator = liveIndicator(() => live.retry(), title);
  const unsubscribe = boardState.subscribe((s) => {
    if (s.channels.state === "ready") live.start();
  });
  // Drafts live as long as this board is open: signing out or changing name drops them.
  const drafts = new Drafts();
  // Local mode posts under the saved name (X-Stigmer-As); network mode never sends it.
  const as = state.mode === "local" ? (state.me?.principal ?? null) : null;
  const api = store.api;
  const view = panesView(boardState, {
    compose: {
      drafts,
      timers: env.timers,
      send: (request, key, signal) =>
        "thread" in request ? api.reply(board, request, { key, as, signal }) : api.post(board, request, { key, as, signal }),
    },
    narrow: env.narrow,
    // Refresh reloads the lists; a feed that is not live reconnects now.
    onRefresh: () => {
      if (live.status !== "live") live.retry();
    },
  });
  // ADR 0005: read the feed's position first, then the board; the wait starts from that position.
  let gone = false;
  void live.pin().then(() => {
    if (gone) return;
    void boardState.loadChannels();
    void boardState.loadInfo();
  });
  return {
    root: view.root,
    status: indicator.root,
    state: boardState,
    dispose: () => {
      gone = true;
      live.stop();
      unsubscribe();
      boardState.dispose();
      view.dispose();
      drafts.clear();
    },
  };
}

export function shellScreen(store: SessionStore, state: SignInState, env: Env): Screen {
  const error = alertLine();
  // What just happened (a board created or archived), said politely.
  const notice = h("p", { class: "notice", role: "status" });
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
  const bar = h("header", { class: "topbar" }, brand(), title);
  const main = h("main", { class: "board" }, notice, error);
  const root = h("div", { class: "shell" }, bar, main);
  /** The spacer, then `extra` (the board admin's action), who you are and how to leave. */
  const tail = (...extra: Node[]): void => bar.append(h("span", { class: "spacer" }), ...extra, who, leave);

  const board = boardOf(state, store.localBoard);
  if (board === null) {
    // The instance credential: the boards screen, and no board, so no live status.
    const screen = boardsScreen(store.api, notice);
    tail();
    main.append(screen.root);
    return { root, focus: title, dispose: screen.dispose };
  }

  // The live status of the open board; local mode swaps it when the board changes.
  const liveSlot = h("span", { class: "live-slot" });
  // Where the archive confirmation shows, above the board.
  const confirmSlot = h("div", { class: "confirm-slot" });
  let switcher: Switcher | null = null;
  let body: BoardBody | null = null;
  let unwatch = (): void => {};
  const open = (name: string): void => {
    unwatch();
    body?.dispose();
    const next = boardBody(store, name, state, env, title);
    body = next;
    liveSlot.replaceChildren(next.status);
    confirmSlot.replaceChildren();
    main.replaceChildren(notice, error, confirmSlot, next.root);
    if (switcher !== null) {
      const shown = switcher;
      let archived = next.state.snapshot.archived;
      shown.show(name, archived);
      unwatch = next.state.subscribe((snap) => {
        if (snap.archived === archived) return;
        archived = snap.archived;
        shown.show(name, archived);
      });
    }
  };

  /**
   * Asks to archive the open board, in the confirmation above it; `done` follows a success.
   * `back` takes the focus when the confirmation closes without archiving.
   */
  const confirmArchive = (effect: ArchiveEffect, back: () => HTMLElement, done: (name: string) => void): void => {
    if (body === null) return;
    const name = body.state.board;
    const close = (): void => confirmSlot.replaceChildren();
    const panel = archivePanel(
      name,
      effect,
      async () => {
        await store.api.archiveBoard(name);
        close();
        done(name);
      },
      () => {
        close();
        back().focus();
      },
    );
    notice.textContent = "";
    confirmSlot.replaceChildren(panel.root);
    panel.cancel.focus();
  };

  if (state.mode === "local") {
    switcher = boardSwitcher(store.api, {
      onSelect: (name) => {
        notice.textContent = "";
        store.localBoard = name;
        open(name);
      },
      onCreated: (created) => {
        store.localBoard = created.id;
        open(created.id);
        notice.textContent = MESSAGES.boardCreated(created.id);
      },
      boardActions: () => {
        if (body === null || body.state.snapshot.archived) return null;
        if (!archivable(body.state.board)) return h("p", { class: "hint protected" }, MESSAGES.mainProtected);
        return button(
          MESSAGES.archiveBoard,
          () => {
            const shown = switcher;
            if (shown === null) return;
            shown.close();
            // Local mode: the board stays open, read-only.
            confirmArchive("local", () => shown.toggle, (name) => {
              if (body?.state.board === name) body.state.markArchived();
              notice.textContent = MESSAGES.boardArchivedDone(name);
              shown.toggle.focus();
            });
          },
          "plain",
        );
      },
    });
    bar.append(switcher.root);
  }
  bar.append(liveSlot);
  const extra: Node[] = [];
  if (state.mode === "network" && state.me?.role === "admin") {
    // A board admin may archive their own board, never main; members and bridges see nothing.
    if (!archivable(board)) {
      extra.push(h("span", { class: "hint protected" }, MESSAGES.mainProtected));
    } else {
      const archive = button(
        MESSAGES.archiveBoard,
        // The server ends this session once its board is archived: sign out, saying why.
        () => confirmArchive("own", () => archive, (name) => store.boardArchived(name)),
        "plain",
      );
      extra.push(archive);
    }
  }
  tail(...extra);
  open(board);
  return {
    root,
    focus: title,
    dispose: () => {
      unwatch();
      body?.dispose();
    },
  };
}
