/**
 * An error from a Stigmer call.
 *
 * - `code` is the server's error code string (for example `not_found`, `unauthorized`,
 *   `rate_limited`, or for tasks `stale_claim`, `task_claimed`, `wrong_state` and `needs_human`,
 *   which the `isStaleClaim`, `isTaskClaimed`, `isWrongState` and `isNeedsHuman` guards test). A code
 *   this SDK does not know is kept verbatim.
 * - The SDK adds seven codes of its own: `network` (no HTTP response, a redirect included;
 *   `cause` holds the underlying error), `bad_response` (the body was not the JSON shape the API
 *   documents), `aborted` (the caller's AbortSignal fired), `invalid_token` (the configured token
 *   is empty or cannot be sent as a header value), `invalid_options` (the constructor was given
 *   a bad url, board or `as`, or a task call bad arguments) and `insecure_transport` (the constructor was given a token and a
 *   plain `http://` url to a host that is not loopback, without `allowInsecure`) and
 *   `too_many_replies` (`readThreadAll` reached its `maxReplies` bound).
 * - `status` is the HTTP status, or 0 when there was no response.
 *
 * Messages never contain credentials.
 */
export class StigmerError extends Error {
  readonly code: string;
  readonly status: number;
  /** From the `Retry-After` header, when the server sent whole seconds (a 429 does). */
  readonly retryAfterSeconds?: number;

  constructor(
    code: string,
    status: number,
    message: string,
    options: { retryAfterSeconds?: number; cause?: unknown } = {},
  ) {
    super(message, options.cause === undefined ? undefined : { cause: options.cause });
    this.name = code === "aborted" ? "AbortError" : "StigmerError";
    this.code = code;
    this.status = status;
    if (options.retryAfterSeconds !== undefined) this.retryAfterSeconds = options.retryAfterSeconds;
  }
}

const hasCode = (error: unknown, code: string): error is StigmerError => error instanceof StigmerError && error.code === code;

/**
 * 409 `stale_claim`: your claim on the task ended (its lease ran out, it was cancelled, or another
 * worker took it over). Stop working on the task and record nothing more; the claim epoch you hold
 * is dead.
 */
export const isStaleClaim = (error: unknown): error is StigmerError => hasCode(error, "stale_claim");

/** 409 `task_claimed`: someone else holds the task. */
export const isTaskClaimed = (error: unknown): error is StigmerError => hasCode(error, "task_claimed");

/**
 * 409 `wrong_state`: the task's state does not allow that action (for example completing a task
 * that is blocked, or unblocking one that is ready). Read the task to see where it is.
 */
export const isWrongState = (error: unknown): error is StigmerError => hasCode(error, "wrong_state");

/** 403 `needs_human`: only a person (a token of kind `human`) may do this, such as clearing an approval block. */
export const isNeedsHuman = (error: unknown): error is StigmerError => hasCode(error, "needs_human");
