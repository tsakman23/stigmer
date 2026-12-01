// What went wrong with a call, as typed errors. Messages never hold a credential or a server body.

/** What went wrong with a call, by kind. Messages never hold a credential or a server body. */
export type ErrorKind =
  | "unauthorized"
  | "forbidden"
  | "not_found"
  | "rate_limited"
  | "conflict"
  | "bad_request"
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
  constructor() {
    super("conflict", 409);
  }
}
export class BadRequest extends ApiError {
  constructor(status: number) {
    super("bad_request", status);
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
    case 429:
      return new RateLimited();
    default:
      return status >= 400 && status < 500 ? new BadRequest(status) : new ApiError("bad_response", status);
  }
}

