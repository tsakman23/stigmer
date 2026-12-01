// Sign-in state: the small interface the rest of the viewer asks who is signed in (design
// section 10). In a browser it is the server's session cookie, which the page cannot read; the
// page keeps only what the server says about the session and its request token. A native shell
// could later implement the same interface with a token from the system keychain.

import { Api, ApiError, Network, Unauthorized, type JoinResponse, type Mode, type SessionInfo, type WhoAmI } from "./api";
import { isValidName, loadLocalName, saveLocalName } from "./local-name";

/** Who is signed in, as the screens see it. */
export type Me = {
  principal: string;
  /** `human`, `agent` or `bridge`; absent in local mode. */
  kind?: string;
  /** The role on the board; null for the instance credential. */
  role: string | null;
  scope: "board" | "instance";
  board?: string;
};

export type SignInState = { mode: Mode; me?: Me; csrf?: string };

/** Where the app is. */
export type Phase =
  | { kind: "loading" }
  /** Local mode, asking for the name to post under; `current` is the saved one, if any. */
  | { kind: "local-name"; current: string | null }
  /** Network mode with no session. `notice` explains why, when the session ended under us. */
  | { kind: "signed-out"; notice: string | null }
  | { kind: "signed-in"; state: SignInState }
  | { kind: "error"; message: string };

export const SESSION_ENDED = "Your session ended. Sign in again.";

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
  return { mode: "network", me: meOf(info), csrf: info.csrf };
}

function localState(name: string, who: { role: string | null }): SignInState {
  return { mode: "local", me: { principal: name, role: who.role, scope: "instance" } };
}

export class SessionStore {
  #phase: Phase = { kind: "loading" };
  readonly #listeners = new Set<(phase: Phase) => void>();
  /** whoami's role in local mode, kept for the name prompt's result. */
  #localRole: string | null = null;

  constructor(readonly api: Api) {}

  get phase(): Phase {
    return this.#phase;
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
      if (err instanceof Unauthorized) this.#set({ kind: "signed-out", notice: null });
      else this.#set({ kind: "error", message: loadError(err) });
      return;
    }
    if (modeOf(who) === "local") {
      this.#localRole = who.role;
      const name = loadLocalName();
      this.#set(name === null ? { kind: "local-name", current: null } : { kind: "signed-in", state: localState(name, who) });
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
    await this.guard(() => this.api.endSession());
    this.#set({ kind: "signed-out", notice: null });
  }

  /** Local mode: checks and saves the name, then shows the board. Throws on an invalid name. */
  setLocalName(name: string): void {
    if (!isValidName(name)) throw new Error("not a valid name");
    saveLocalName(name);
    this.#set({ kind: "signed-in", state: localState(name, { role: this.#localRole }) });
  }

  /** Network mode: asks the server whether the session still holds (on returning to the page). */
  async check(): Promise<void> {
    const phase = this.#phase;
    if (phase.kind !== "signed-in" || phase.state.mode !== "network") return;
    try {
      const info = await this.guard(() => this.api.session());
      this.#set({ kind: "signed-in", state: networkState(info) });
    } catch {
      // Unreachable for now: the next request tells. A 401 was handled by guard.
    }
  }

  /**
   * Runs a call made while signed in. A 401 means the session is gone (signed out elsewhere,
   * expired, or its token revoked): back to sign-in with a note, and the error is rethrown.
   */
  async guard<T>(fn: () => Promise<T>): Promise<T> {
    try {
      return await fn();
    } catch (err) {
      if (err instanceof Unauthorized) {
        this.api.forget();
        this.#set({ kind: "signed-out", notice: SESSION_ENDED });
      }
      throw err;
    }
  }
}

/** Plain words for a failure to find out who the page is. */
function loadError(err: unknown): string {
  if (err instanceof Network) return "Could not reach the server.";
  if (err instanceof ApiError && (err.status < 200 || err.status > 299)) {
    return `The server answered ${err.status}.`;
  }
  return "The server's answer was not understood.";
}
