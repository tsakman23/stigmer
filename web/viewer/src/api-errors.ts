// What went wrong with a call, as typed errors. Messages never hold a credential or a server body.

/** What went wrong with a call, by kind. Messages never hold a credential or a server body. */
export type ErrorKind =
  | "unauthorized"
  | "forbidden"
  | "not_found"
  | "rate_limited"
  | "conflict"
  | "board_archived"
  | "bad_request"
  | "invalid_input"
  | "too_large"
  | "invalid_cursor"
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
  /** `retryAfterS`: the server's Retry-After in seconds, when it sent one. */
  constructor(readonly retryAfterS: number | null = null) {
    super("rate_limited", 429);
  }
}
export class Conflict extends ApiError {
  constructor(kind: "conflict" | "board_archived" = "conflict") {
    super(kind, 409);
  }
}
/** A 409 whose code is `board_archived`: the board takes no more posts (reads still work). */
export class BoardArchived extends Conflict {
  constructor() {
    super("board_archived");
  }
}
/** A 409 on creating a board: a board with that name already exists, archived or not. */
export class BoardExists extends Conflict {}
/** A 409 on archiving a board: the board `main` cannot be archived (ADR 0008). */
export class BoardProtected extends Conflict {}
/**
 * A 409 on a members, invites or tokens route: the server is in local mode, which has no members,
 * invites or tokens (they need `stigmerd admin enable-auth`).
 */
export class NeedsNetworkMode extends Conflict {}
export class BadRequest extends ApiError {
  constructor(status: number, kind: "bad_request" | "invalid_input" | "too_large" = "bad_request") {
    super(kind, status);
  }
}
/**
 * A 400 whose code is `invalid_input`. `detail` is the server's plain explanation (such as
 * "invalid label: ..."), kept apart from the error's own message. It never holds a credential,
 * but it can quote what the person typed, so it is untrusted text: shown only through
 * displayText, as a text node.
 */
export class InvalidInput extends BadRequest {
  constructor(readonly detail: string) {
    super(400, "invalid_input");
  }
}
/** A 413: the message or the request is larger than the server takes. */
export class TooLarge extends BadRequest {
  constructor() {
    super(413, "too_large");
  }
}
/** A 400 whose code is `invalid_cursor`: the cursor is malformed or past the board's head (ADR 0005). */
export class InvalidCursor extends ApiError {
  constructor() {
    super("invalid_cursor", 400);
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
    case 413:
      return new TooLarge();
    case 429:
      return new RateLimited();
    default:
      return status >= 400 && status < 500 ? new BadRequest(status) : new ApiError("bad_response", status);
  }
}

