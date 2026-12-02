// Sign-in state: the small interface the rest of the viewer asks who is signed in (design
// section 10). In a browser it is the server's session cookie, which the page cannot read; the
// page keeps only what the server says about the session and its request token. A native shell
// could later implement the same interface with a token from the system keychain.

import {
  Api,
  ApiError,
  Network,
  Unauthorized,
  type JoinResponse,
  type Mode,
  type PrincipalKind,
  type Role,
  type SessionInfo,
  type WhoAmI,
} from "./api";
import { loadLocalName, saveLocalName } from "./local-name";
import { MESSAGES } from "./messages";

/** Who is signed in, as the screens see it. */
export type Me = {
  principal: string;
  /** Absent in local mode, which has no members. */
  kind?: PrincipalKind;
  /** The role on the board; null for the instance credential and in local mode. */
  role: Role | null;
  scope: "board" | "instance";
  board?: string;
};

/** The sign-in state. The session's request token is held by `Api`, not here. */
export type SignInState = { mode: Mode; me?: Me };

/** Where the app is. */
export type Phase =
  | { kind: "loading" }
  /** Local mode, asking for the name to post under; `current` is the saved one, if any. */
  | { kind: "local-name"; current: string | null }
  /** Network mode with no session. `notice` explains why, when the session ended under us. */
  | { kind: "signed-out"; notice: string | null }
  | { kind: "signed-in"; state: SignInState }
  | { kind: "error"; message: string };

/**
 * LEGACY FALLBACK, only for a server older than whoami's `mode` field: a local server answers
 * for every caller with no board and without instance_admin. Pinned by a server test in
 * crates/stigmer-api/tests/admin_identity.rs.
 */
function modeOf(who: WhoAmI): Mode {
  if (who.mode !== undefined) return who.mode;
  return who.board === null && !who.instance_admin ? "local" : "network";
}

function meOf(info: SessionInfo): Me {
  const me: Me = { principal: info.principal, kind: info.kind, role: info.role, scope: "instance" };
  if ("board" in info.scope) {
    me.scope = "board";
    me.board = info.scope.board;
  }
  return me;
}

function networkState(info: SessionInfo): SignInState {
  return { mode: "network", me: meOf(info) };
}

function localState(name: string): SignInState {
  return { mode: "local", me: { principal: name, role: null, scope: "instance" } };
}

export class SessionStore {
  #phase: Phase = { kind: "loading" };
  readonly #listeners = new Set<(phase: Phase) => void>();
  /** The server's mode, once known: a 401 from whoami means network mode. */
  #mode: Mode | null = null;
  /**
   * Local mode: the board the page shows, chosen with the board switcher. Kept in memory only (no
   * storage, nothing in the URL), so a reload opens `main` again; changing name keeps it.
   */
  localBoard = "main";
  /** What a session ending under the page says, while the page knows a better reason than the generic one. */
  #endedNotice: string | null = null;

  constructor(readonly api: Api) {
    api.onSessionEnded = () => this.#set({ kind: "signed-out", notice: this.#endedNotice ?? MESSAGES.sessionEnded });
  }

  get phase(): Phase {
    return this.#phase;
  }

  /** The server's mode, or null before the first answer. */
  get mode(): Mode | null {
    return this.#mode;
  }

  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn: (phase: Phase) => void): () => void {
    this.#listeners.add(fn);
    return () => this.#listeners.delete(fn);
  }

  #set(phase: Phase): void {
    this.#phase = phase;
    for (const fn of this.#listeners) fn(phase);
  }

  /** Asks the server who the page is and moves to the matching phase. Never throws. */
  async load(): Promise<void> {
    let who: WhoAmI;
    try {
      who = await this.api.whoami();
    } catch (err) {
      if (err instanceof Unauthorized) {
        this.#mode = "network";
        this.#set({ kind: "signed-out", notice: null });
      } else {
        this.#set({ kind: "error", message: loadError(err) });
      }
      return;
    }
    this.#mode = modeOf(who);
    if (this.#mode === "local") {
      const name = loadLocalName();
      this.#set(name === null ? { kind: "local-name", current: null } : { kind: "signed-in", state: localState(name) });
      return;
    }
    try {
      this.#set({ kind: "signed-in", state: networkState(await this.api.session()) });
    } catch (err) {
      if (err instanceof Unauthorized) this.#set({ kind: "signed-out", notice: null });
      else this.#set({ kind: "error", message: loadError(err) });
    }
  }

  /** Starts a session with `token`. Errors are thrown to the screen; the token is not kept. */
  async signIn(token: string): Promise<void> {
    const info = await this.api.startSession(token);
    this.#set({ kind: "signed-in", state: networkState(info) });
  }

  /** Redeems an invite; the caller shows the token once, then signs in with it. */
  async join(invite: string, name: string): Promise<JoinResponse> {
    return this.api.join(invite, name);
  }

  /** Network mode: ends the session on the server. Local mode: asks for a name again. */
  async signOut(): Promise<void> {
    const phase = this.#phase;
    if (phase.kind === "signed-in" && phase.state.mode === "local") {
      this.#set({ kind: "local-name", current: phase.state.me?.principal ?? null });
      return;
    }
    try {
      await this.api.endSession();
    } catch (err) {
      // Already gone: the client has reported the session ended.
      if (err instanceof Unauthorized) return;
      throw err;
    }
    this.#set({ kind: "signed-out", notice: null });
  }

  /**
   * The board this session's credential belongs to was archived from this page. The server ends
   * every session of an archived board (ADR 0018), so the page signs out at once, saying why, and
   * forgets the request token without a request: a 401 still on its way does not replace the
   * notice with the generic one.
   */
  boardArchived(board: string): void {
    this.api.forgetSession();
    this.#set({ kind: "signed-out", notice: MESSAGES.archivedSignedOut(board) });
  }

  /**
   * The signed-in admin removed themselves from `board`. The server revoked every token of theirs
   * on it in the same step, this page's own included, so the session has ended: sign out at once,
   * saying why, and forget the request token so a 401 on its way does not replace the notice.
   */
  removedSelf(board: string): void {
    this.api.forgetSession();
    this.#set({ kind: "signed-out", notice: MESSAGES.removedSelfSignedOut(board) });
  }

  /**
   * One of the signed-in person's own tokens was revoked. The server does not say which token a
   * session was started with, so the page asks whether its session still holds: if not, it was
   * this one, and the page signs out saying so (also when another request's 401 got there first).
   * True when signed out. Any other failure leaves the next request to tell.
   */
  async ownTokenRevoked(): Promise<boolean> {
    this.#endedNotice = MESSAGES.ownTokenSignedOut;
    try {
      await this.api.session();
      return false;
    } catch (err) {
      if (!(err instanceof Unauthorized)) return false;
      const phase = this.#phase;
      if (!(phase.kind === "signed-out" && phase.notice === MESSAGES.ownTokenSignedOut)) {
        this.api.forgetSession();
        this.#set({ kind: "signed-out", notice: MESSAGES.ownTokenSignedOut });
      }
      return true;
    } finally {
      this.#endedNotice = null;
    }
  }

  /** Local mode: checks and saves the name, then shows the board. Throws on an invalid name. */
  setLocalName(name: string): void {
    saveLocalName(name);
    this.#set({ kind: "signed-in", state: localState(name) });
  }

  /** Network mode: asks the server whether the session still holds (on returning to the page). */
  async check(): Promise<void> {
    const phase = this.#phase;
    if (phase.kind !== "signed-in" || phase.state.mode !== "network") return;
    try {
      this.#set({ kind: "signed-in", state: networkState(await this.api.session()) });
    } catch {
      // A 401 has already sent the app to sign-in; when unreachable, the next request tells.
    }
  }

}

/** Plain words for a failure to find out who the page is. */
function loadError(err: unknown): string {
  if (err instanceof Network) return MESSAGES.unreachable;
  if (err instanceof ApiError && (err.status < 200 || err.status > 299)) return MESSAGES.serverAnswered(err.status);
  return MESSAGES.notUnderstood;
}
