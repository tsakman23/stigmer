// The viewer's client for the server's web API: whoami, browser sessions (ADR 0018), join, the
// board reads (the board, channel list, threads, a thread), the board's event feed (ADR 0005),
// posting (a new thread or a reply), the boards themselves (list, create, archive) and a board's
// members, invites and tokens.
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

import { ApiError, BoardArchived, BoardExists, BoardProtected, Conflict, InvalidCursor, InvalidInput, NeedsNetworkMode, Network, RateLimited, errorFor } from "./api-errors";
import {
  isBoardInfo,
  isBoardsBody,
  isObject,
  isPosted,
  isWhoAmI,
  isSessionInfo,
  isThread,
  isEventsBody,
  isChannelsBody,
  isChannelListBody,
  isJoinResponse,
  isMembersBody,
  isTokensBody,
  isInviteCreated,
  type WhoAmI,
  type ThreadPage,
  type ThreadSummary,
  type ChannelSummary,
  type EventsResponse,
  type SessionInfo,
  type JoinResponse,
  type BoardInfo,
  type Label,
  type Posted,
  type MemberInfo,
  type TokenInfo,
  type InviteRequest,
  type InviteCreated,
} from "./api-wire";

export * from "./api-errors";
export type {
  BoardInfo,
  ChannelSummary,
  EventsResponse,
  InviteCreated,
  InviteRequest,
  JoinResponse,
  Label,
  MemberInfo,
  Message,
  Mode,
  Posted,
  PrincipalKind,
  Role,
  SessionInfo,
  Thread,
  ThreadPage,
  ThreadSummary,
  TokenInfo,
  ViewerEvent,
  WhoAmI,
} from "./api-wire";

type Method = "GET" | "POST" | "DELETE";

/** The Retry-After header in whole seconds, if it is one. */
function retryAfter(response: Response): number | null {
  const raw = response.headers.get("retry-after");
  return raw !== null && /^\d+$/.test(raw.trim()) ? Number(raw.trim()) : null;
}

/** The code and message of an error body, where it has them. */
async function errorDetail(response: Response): Promise<{ code: string | null; message: string | null }> {
  try {
    const body: unknown = await response.json();
    const error = isObject(body) && isObject(body.error) ? body.error : null;
    return {
      code: error !== null && typeof error.code === "string" ? error.code : null,
      message: error !== null && typeof error.message === "string" ? error.message : null,
    };
  } catch {
    return { code: null, message: null };
  }
}

/** The typed error for a refused answer: by status, refined by the body's code where it matters. */
async function refusal(response: Response): Promise<ApiError> {
  const { status } = response;
  if (status === 429) return new RateLimited(retryAfter(response));
  const { code, message } = await errorDetail(response);
  if (status === 400 && code === "invalid_cursor") return new InvalidCursor();
  if (status === 400 && code === "invalid_input" && message !== null) return new InvalidInput(message);
  if (status === 409 && code === "board_archived") return new BoardArchived();
  return errorFor(status);
}

/** A plain 409 `conflict` as the more precise error `make` gives; anything else as it is. */
function conflictAs(err: unknown, make: () => ApiError): unknown {
  return err instanceof Conflict && !(err instanceof BoardArchived) ? make() : err;
}

/** What a post sends besides its target: the text and the labels, set at post time. */
export type PostContent = { text: string; labels: Label[] };

/**
 * How a post is sent. `key`: the idempotency key, the same for every retry of one request, so
 * a retry never posts twice. `as`: local mode only, the name the message is posted under
 * (`X-Stigmer-As`); in network mode the server takes the author from the session, and the
 * header is never sent. `signal`: aborts the request (the page's post timeout).
 */
export type PostOptions = { key: string; as?: string | null; signal?: AbortSignal };

type CallOptions = { body?: unknown; signal?: AbortSignal; headers?: Record<string, string> };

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
    return this.#call("GET", "/v1/whoami", isWhoAmI);
  }

  /** Trades `token` for a session cookie (set by the server) and keeps the request token. */
  async startSession(token: string): Promise<SessionInfo> {
    const info = await this.#call("POST", "/v1/session", isSessionInfo, { body: { token } });
    this.#csrf = info.csrf;
    return info;
  }

  /** The current session, with a fresh request token, which is kept for later writes. */
  async session(): Promise<SessionInfo> {
    const info = await this.#call("GET", "/v1/session", isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }

  /**
   * Ends the current session on the server; the server clears the cookie. The request token is
   * forgotten only once the server has ended the session: after a failure that leaves it open (no
   * answer, a 5xx) it is kept, so a retry and any other write still send it.
   */
  async endSession(): Promise<void> {
    await this.#call("DELETE", "/v1/session", null);
    this.#csrf = null;
  }

  /**
   * Forgets the request token without asking the server, for a session the page knows has ended
   * (its board was archived from this page): a later 401 then does not report the session as
   * ended a second time, with the generic words.
   */
  forgetSession(): void {
    this.#csrf = null;
  }

  /** Redeems an invite for a new member called `name` and a token, returned once. */
  async join(invite: string, name: string): Promise<JoinResponse> {
    return this.#call("POST", "/v1/join", isJoinResponse, { body: { invite, name } });
  }

  /** The channels of `board` that hold a thread, in the server's order. */
  async channelList(board: string, options: { prefix?: string; limit?: number } = {}): Promise<ChannelSummary[]> {
    const path = `${boardPath(board)}/channel-list${query({ prefix: options.prefix, limit: options.limit })}`;
    return (await this.#call("GET", path, isChannelListBody)).channels;
  }

  /**
   * The threads of every channel under `prefix` (whole path segments), most recent first.
   * `before` is the id of the last thread of the previous page.
   */
  async threads(board: string, prefix: string, options: { limit?: number; before?: string } = {}): Promise<ThreadSummary[]> {
    const path = `${boardPath(board)}/channels${query({ prefix, limit: options.limit, before: options.before })}`;
    return (await this.#call("GET", path, isChannelsBody)).threads;
  }

  /**
   * One page of a thread (ADR 0025): its root and up to `limit` replies in log order, the newest
   * with `latest`, or the newest before the cursor `before`, and whether replies lie beyond it.
   */
  async thread(board: string, id: string, page: { latest?: boolean; before?: string; limit?: number } = {}): Promise<ThreadPage> {
    const q = query({ latest: page.latest === true ? "true" : undefined, before: page.before, limit: page.limit });
    return this.#call("GET", `${boardPath(board)}/threads/${encodeURIComponent(id)}${q}`, isThread);
  }

  /** The board itself: whether it is archived (it then takes no posts; reads still work). */
  async board(board: string): Promise<BoardInfo> {
    return this.#call("GET", boardPath(board), isBoardInfo);
  }

  /**
   * The boards the caller may see, archived ones included: every board for the instance
   * credential and in local mode, only its own board for a board credential.
   */
  async boards(): Promise<BoardInfo[]> {
    return (await this.#call("GET", "/v1/boards", isBoardsBody)).boards;
  }

  /**
   * Creates the board `name` (the instance credential, or anyone in local mode). A name taken by
   * any board, archived or not, is `BoardExists`; a name the server refuses is `InvalidInput`
   * with its explanation.
   */
  async createBoard(name: string): Promise<BoardInfo> {
    try {
      return await this.#call("POST", "/v1/boards", isBoardInfo, { body: { name } });
    } catch (err) {
      throw conflictAs(err, () => new BoardExists());
    }
  }

  /**
   * Archives `board` (its own admin, the instance credential, or anyone in local mode): it takes
   * no more posts, and in network mode its member and bridge tokens are revoked. `main` is
   * `BoardProtected`. Archiving an archived board answers it as it is.
   */
  async archiveBoard(board: string): Promise<BoardInfo> {
    try {
      return await this.#call("POST", `${boardPath(board)}/archive`, isBoardInfo);
    } catch (err) {
      throw conflictAs(err, () => new BoardProtected());
    }
  }

  // Members, invites and tokens (a board admin of that board; network mode only, where a local
  // server answers 409, given as `NeedsNetworkMode`). A 403 is `Forbidden`, a board the caller
  // cannot see `NotFound`.

  /** The members of `board`, by name. */
  async members(board: string): Promise<MemberInfo[]> {
    return (await this.#manage("GET", `${boardPath(board)}/members`, isMembersBody)).members;
  }

  /**
   * Removes the member `name` from `board`: every token of theirs on the board is revoked in the
   * same step, so every session started with one ends. An unknown member is `NotFound`.
   */
  async removeMember(board: string, name: string): Promise<void> {
    await this.#manage("DELETE", `${boardPath(board)}/members/${encodeURIComponent(name)}`, null);
  }

  /**
   * Mints a single-use invite into `board`. The answer holds the invite's secret, the only copy:
   * the caller shows it once and keeps it nowhere else. A request the server refuses (a kind and
   * role that do not go together, minutes out of range) is `InvalidInput` with its explanation.
   */
  async createInvite(board: string, request: InviteRequest): Promise<InviteCreated> {
    const body = { kind: request.kind, role: request.role, expires_in_minutes: request.expires_in_minutes };
    return this.#manage("POST", `${boardPath(board)}/invites`, isInviteCreated, { body });
  }

  /** The tokens of `board`, oldest first, revoked ones included: metadata only, never a secret. */
  async tokens(board: string): Promise<TokenInfo[]> {
    return (await this.#manage("GET", `${boardPath(board)}/tokens`, isTokensBody)).tokens;
  }

  /**
   * Revokes the token `id` of `board`, which ends every session started with it. Revoking a
   * revoked token succeeds; an unknown id, or another board's, is `NotFound`.
   */
  async revokeToken(board: string, id: string): Promise<void> {
    await this.#manage("DELETE", `${boardPath(board)}/tokens/${encodeURIComponent(id)}`, null);
  }

  /** A members, invites or tokens call: a plain 409 there means the server is in local mode. */
  async #manage<T>(method: Method, path: string, check: ((v: unknown) => v is T) | null, options: CallOptions = {}): Promise<T> {
    try {
      return await this.#call(method, path, check, options);
    } catch (err) {
      throw conflictAs(err, () => new NeedsNetworkMode());
    }
  }

  /** Starts a new thread in `channel` (which need not exist yet: a channel exists once it has a thread). */
  async post(board: string, content: PostContent & { channel: string }, options: PostOptions): Promise<Posted> {
    return this.#send(board, { channel: content.channel, text: content.text, labels: content.labels }, options);
  }

  /** Replies in thread `thread`. */
  async reply(board: string, content: PostContent & { thread: string }, options: PostOptions): Promise<Posted> {
    return this.#send(board, { thread: content.thread, text: content.text, labels: content.labels }, options);
  }

  /** A post: 201 for a new message, 200 when the server replays an earlier one with the same key. */
  async #send(board: string, body: Record<string, unknown>, options: PostOptions): Promise<Posted> {
    const headers: Record<string, string> = { "idempotency-key": options.key };
    if (options.as !== undefined && options.as !== null) headers["x-stigmer-as"] = options.as;
    return this.#call("POST", `${boardPath(board)}/messages`, isPosted, options.signal === undefined ? { body, headers } : { body, headers, signal: options.signal });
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
    return this.#call("GET", `${boardPath(board)}/events${query(params)}`, isEventsBody, options.signal === undefined ? {} : { signal: options.signal });
  }

  async #call<T>(method: Method, path: string, check: ((v: unknown) => v is T) | null, options: CallOptions = {}): Promise<T> {
    const headers: Record<string, string> = { accept: "application/json", ...options.headers };
    if (method !== "GET" && this.#csrf !== null) headers["x-stigmer-csrf"] = this.#csrf;
    const init: RequestInit = { method, headers, credentials: "same-origin", redirect: "error", cache: "no-store" };
    if (options.signal !== undefined) init.signal = options.signal;
    if (options.body !== undefined) {
      headers["content-type"] = "application/json";
      init.body = JSON.stringify(options.body);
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
    if (!response.ok) throw await refusal(response);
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
