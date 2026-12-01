// The viewer's client for the server's web API: whoami, browser sessions (ADR 0018) and join.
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

import type { WhoAmI as SdkWhoAmI } from "../../../sdk/typescript/src/types";

/** `GET /v1/whoami`, as the SDK types it. */
export type WhoAmI = SdkWhoAmI;

/** The server's mode, as whoami names it. */
export type Mode = NonNullable<WhoAmI["mode"]>;

/** A member's kind, as the server names it (`PrincipalKind` in crates/stigmer-core). */
export type PrincipalKind = "human" | "agent" | "bridge";

/** A role on a board, as the server names it (`Role` in crates/stigmer-core). */
export type Role = "admin" | "member" | "bridge";

const KINDS: readonly string[] = ["human", "agent", "bridge"] satisfies PrincipalKind[];
const ROLES: readonly string[] = ["admin", "member", "bridge"] satisfies Role[];
const isKind = (v: unknown): v is PrincipalKind => typeof v === "string" && KINDS.includes(v);
const isRole = (v: unknown): v is Role => typeof v === "string" && ROLES.includes(v);

/** The body of `POST` and `GET /v1/session`. `csrf` is the session's request token. */
export type SessionInfo = {
  principal: string;
  kind: PrincipalKind;
  /** Null for the instance credential. */
  role: Role | null;
  scope: { board: string } | { instance: true };
  csrf: string;
  expires_at_ms: number;
};

/** The body of `POST /v1/join`: the new token, shown once. */
export type JoinResponse = {
  token: string;
  board: string;
  role: Role;
  kind: PrincipalKind;
  expires_at_ms: number;
};

/** What went wrong with a call, by kind. Messages never hold a credential or a server body. */
export type ErrorKind =
  | "unauthorized"
  | "forbidden"
  | "not_found"
  | "rate_limited"
  | "conflict"
  | "bad_request"
  | "network"
  | "bad_response";

/** An error from a call. `status` is the HTTP status, or 0 when there was no usable answer. */
export class ApiError extends Error {
  constructor(
    readonly kind: ErrorKind,
    readonly status: number,
  ) {
    super(status === 0 ? kind : `${kind} (HTTP ${status})`);
    this.name = "ApiError";
  }
}

export class Unauthorized extends ApiError {
  constructor() {
    super("unauthorized", 401);
  }
}
export class Forbidden extends ApiError {
  constructor() {
    super("forbidden", 403);
  }
}
export class NotFound extends ApiError {
  constructor() {
    super("not_found", 404);
  }
}
export class RateLimited extends ApiError {
  constructor() {
    super("rate_limited", 429);
  }
}
export class Conflict extends ApiError {
  constructor() {
    super("conflict", 409);
  }
}
export class BadRequest extends ApiError {
  constructor(status: number) {
    super("bad_request", status);
  }
}
export class Network extends ApiError {
  constructor() {
    super("network", 0);
  }
}

/** The typed error for a refused answer with `status`. */
export function errorFor(status: number): ApiError {
  switch (status) {
    case 401:
      return new Unauthorized();
    case 403:
      return new Forbidden();
    case 404:
      return new NotFound();
    case 409:
      return new Conflict();
    case 429:
      return new RateLimited();
    default:
      return status >= 400 && status < 500 ? new BadRequest(status) : new ApiError("bad_response", status);
  }
}

type Method = "GET" | "POST" | "DELETE";

const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

function isWhoAmI(v: unknown): v is WhoAmI {
  return (
    isObject(v) &&
    typeof v.principal === "string" &&
    typeof v.kind === "string" &&
    (v.board === null || typeof v.board === "string") &&
    (v.role === null || typeof v.role === "string") &&
    typeof v.instance_admin === "boolean" &&
    (v.mode === undefined || v.mode === "local" || v.mode === "network")
  );
}

function isScope(v: unknown): v is SessionInfo["scope"] {
  return isObject(v) && (typeof v.board === "string" || v.instance === true);
}

function isSessionInfo(v: unknown): v is SessionInfo {
  return (
    isObject(v) &&
    typeof v.principal === "string" &&
    isKind(v.kind) &&
    (v.role === null || isRole(v.role)) &&
    isScope(v.scope) &&
    typeof v.csrf === "string" &&
    v.csrf.length > 0 &&
    typeof v.expires_at_ms === "number"
  );
}

function isJoinResponse(v: unknown): v is JoinResponse {
  return (
    isObject(v) &&
    typeof v.token === "string" &&
    v.token.length > 0 &&
    typeof v.board === "string" &&
    isRole(v.role) &&
    isKind(v.kind) &&
    typeof v.expires_at_ms === "number"
  );
}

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

  async #call<T>(
    method: Method,
    path: string,
    body: unknown,
    check: ((v: unknown) => v is T) | null,
  ): Promise<T> {
    const headers: Record<string, string> = { accept: "application/json" };
    if (method !== "GET" && this.#csrf !== null) headers["x-stigmer-csrf"] = this.#csrf;
    const init: RequestInit = { method, headers, credentials: "same-origin", redirect: "error", cache: "no-store" };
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
