// The viewer's client for the server's web API: whoami, browser sessions (ADR 0018), join, the
// board reads (channel list, threads, a thread) and the board's event feed (ADR 0005).
//
// The page never holds a credential after sign-in: the server keeps the session in an HttpOnly
// cookie the browser sends by itself (`credentials: "same-origin"`), and the page only keeps the
// session's request token (`csrf`), which it sends on every write. A token passed to
// `startSession` goes into one request body and nowhere else: never a URL, a header, a log line
// or an error message.
//
// The SDK (sdk/typescript) is a bearer-token client: it holds a token for every request, which
// the page must not do, and its error mapping is private to its client. So this module keeps its
// own small mapping from HTTP status to a typed error, using the same `code` strings as the SDK's
// `StigmerError`. It does reuse the SDK's wire types where the SDK has them (`WhoAmI`), by a
// type-only import that the bundler erases: nothing from the SDK runs in the page. The SDK has no
// session or join types, so those mirror crates/stigmer-core/src/wire.rs and the session routes.
//
// The server address (`base`) is a setting, but today it only works for the origin that served
// the page: the session cookie is `__Host-` and `SameSite=Strict`, and the content security
// policy allows connections to 'self' only (ADR 0018, ADR 0019). Talking to another origin needs
// a later, explicit decision on both sides.
//
// The wire types and their checks are in api-wire.ts, the typed errors in api-errors.ts; both are
// re-exported here, so the rest of the page imports from this module only.

import { ApiError, InvalidCursor, Network, RateLimited, errorFor } from "./api-errors";
import {
  isObject,
  isWhoAmI,
  isSessionInfo,
  isThread,
  isEventsBody,
  isChannelsBody,
  isChannelListBody,
  isJoinResponse,
  type WhoAmI,
  type Thread,
  type ThreadSummary,
  type ChannelSummary,
  type EventsResponse,
  type SessionInfo,
  type JoinResponse,
} from "./api-wire";

export * from "./api-errors";
export type {
  ChannelSummary,
  EventsResponse,
  JoinResponse,
  Label,
  Message,
  Mode,
  PrincipalKind,
  Role,
  SessionInfo,
  Thread,
  ThreadSummary,
  ViewerEvent,
  WhoAmI,
} from "./api-wire";

type Method = "GET" | "POST" | "DELETE";

/** The Retry-After header in whole seconds, if it is one. */
function retryAfter(response: Response): number | null {
  const raw = response.headers.get("retry-after");
  return raw !== null && /^\d+$/.test(raw.trim()) ? Number(raw.trim()) : null;
}

/** The error code of an error body, if it has one. */
async function errorCode(response: Response): Promise<string | null> {
  try {
    const body: unknown = await response.json();
    return isObject(body) && isObject(body.error) && typeof body.error.code === "string" ? body.error.code : null;
  } catch {
    return null;
  }
}

/** A query string from the parameters that are set, with a leading "?" when there are any. */
function query(params: Record<string, string | number | undefined>): string {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined) q.set(k, String(v));
  const s = q.toString();
  return s === "" ? "" : `?${s}`;
}

const boardPath = (board: string): string => `/v1/boards/${encodeURIComponent(board)}`;

/**
 * A client for one server. `base` is the server address setting: empty (the default) means the
 * origin that served the page.
 */
export class Api {
  readonly #base: string;
  readonly #fetch: typeof fetch;
  /** The request token of the current session, from the last sign-in or `session()`. */
  #csrf: string | null = null;
  /**
   * Called once when a session this client held ends under it: any call answered 401 while a
   * request token is held. Every screen and every later call (reads, waits, posts) is covered
   * without wrapping. A 401 with no session held (a refused token at sign-in) does not call it.
   */
  onSessionEnded: (() => void) | null = null;

  constructor(base: string = "", fetchFn: typeof fetch = (input, init) => fetch(input, init)) {
    this.#base = base;
    this.#fetch = fetchFn;
  }

  /** Who the caller is. A 401 means network mode with no session. */
  async whoami(): Promise<WhoAmI> {
    return this.#call("GET", "/v1/whoami", undefined, isWhoAmI);
  }

  /** Trades `token` for a session cookie (set by the server) and keeps the request token. */
  async startSession(token: string): Promise<SessionInfo> {
    const info = await this.#call("POST", "/v1/session", { token }, isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }

  /** The current session, with a fresh request token, which is kept for later writes. */
  async session(): Promise<SessionInfo> {
    const info = await this.#call("GET", "/v1/session", undefined, isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }

  /**
   * Ends the current session on the server; the server clears the cookie. The request token is
   * forgotten only once the server has ended the session: after a failure that leaves it open (no
   * answer, a 5xx) it is kept, so a retry and any other write still send it.
   */
  async endSession(): Promise<void> {
    await this.#call("DELETE", "/v1/session", undefined, null);
    this.#csrf = null;
  }

  /** Redeems an invite for a new member called `name` and a token, returned once. */
  async join(invite: string, name: string): Promise<JoinResponse> {
    return this.#call("POST", "/v1/join", { invite, name }, isJoinResponse);
  }

  /** The channels of `board` that hold a thread, in the server's order. */
  async channelList(board: string, options: { prefix?: string; limit?: number } = {}): Promise<ChannelSummary[]> {
    const path = `${boardPath(board)}/channel-list${query({ prefix: options.prefix, limit: options.limit })}`;
    return (await this.#call("GET", path, undefined, isChannelListBody)).channels;
  }

  /**
   * The threads of every channel under `prefix` (whole path segments), most recent first.
   * `before` is the id of the last thread of the previous page.
   */
  async threads(board: string, prefix: string, options: { limit?: number; before?: string } = {}): Promise<ThreadSummary[]> {
    const path = `${boardPath(board)}/channels${query({ prefix, limit: options.limit, before: options.before })}`;
    return (await this.#call("GET", path, undefined, isChannelsBody)).threads;
  }

  /** One thread: its root and its replies in log order. */
  async thread(board: string, id: string): Promise<Thread> {
    return this.#call("GET", `${boardPath(board)}/threads/${encodeURIComponent(id)}`, undefined, isThread);
  }

  /**
   * Board events after a position (ADR 0005): `after` a cursor, `fromNow` (after the head as
   * the server reads it when the request arrives), or neither (from the beginning). With
   * `timeoutS` above zero the server holds the request until an event lands or the time is up;
   * such a request takes one of the server's wait slots, and a 429 means they are all taken.
   */
  async events(
    board: string,
    options: { after?: string; fromNow?: boolean; timeoutS: number; signal?: AbortSignal },
  ): Promise<EventsResponse> {
    const params = { after: options.after, from_now: options.fromNow === true ? "true" : undefined, timeout_s: options.timeoutS };
    return this.#call("GET", `${boardPath(board)}/events${query(params)}`, undefined, isEventsBody, options.signal);
  }

  async #call<T>(
    method: Method,
    path: string,
    body: unknown,
    check: ((v: unknown) => v is T) | null,
    signal?: AbortSignal,
  ): Promise<T> {
    const headers: Record<string, string> = { accept: "application/json" };
    if (method !== "GET" && this.#csrf !== null) headers["x-stigmer-csrf"] = this.#csrf;
    const init: RequestInit = { method, headers, credentials: "same-origin", redirect: "error", cache: "no-store" };
    if (signal !== undefined) init.signal = signal;
    if (body !== undefined) {
      headers["content-type"] = "application/json";
      init.body = JSON.stringify(body);
    }
    let response: Response;
    try {
      response = await this.#fetch(`${this.#base}${path}`, init);
    } catch {
      throw new Network();
    }
    if (response.status === 401 && this.#csrf !== null) {
      this.#csrf = null;
      this.onSessionEnded?.();
    }
    if (response.status === 400 && (await errorCode(response)) === "invalid_cursor") throw new InvalidCursor();
    if (response.status === 429) throw new RateLimited(retryAfter(response));
    if (!response.ok) throw errorFor(response.status);
    if (check === null) return undefined as T;
    let parsed: unknown;
    try {
      parsed = await response.json();
    } catch {
      throw new ApiError("bad_response", response.status);
    }
    if (!check(parsed)) throw new ApiError("bad_response", response.status);
    return parsed;
  }
}
