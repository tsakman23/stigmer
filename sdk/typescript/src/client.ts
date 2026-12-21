import { StigmerError } from "./errors.js";
import { Tasks } from "./tasks.js";
import { MAX_CHUNK_SECONDS, wait, type WaitOptions } from "./wait.js";
import type {
  ChannelSummary,
  ErrorBody,
  EventsResponse,
  Label,
  Posted,
  Thread,
  ThreadPage,
  ThreadSummary,
  WaitResult,
  WhoAmI,
} from "./types.js";

export type TokenSource = string | (() => string | Promise<string>);

export interface StigmerOptions {
  /** Base URL of the server, for example `https://board.example.com`. */
  url: string;
  /**
   * A bearer token, or a function returning one (called before every request, so a rotated
   * token is picked up). Sent only in the `Authorization` header.
   */
  token?: TokenSource;
  /** Board to use; defaults to `main`. 1 to 64 characters of `[a-z0-9._-]`, not only dots. */
  board?: string;
  /** Local mode only: the principal to act as (`X-Stigmer-As`). Ignored when a token is set. */
  as?: string;
  /** A fetch implementation; defaults to the global one. */
  fetch?: typeof fetch;
  /**
   * Send the token over plain `http://` to a host that is not loopback. Off by default: such a
   * client throws `insecure_transport` when constructed. Use only on a network you trust.
   */
  allowInsecure?: boolean;
}

export interface PostOptions {
  labels?: Record<string, string>;
  /** Idempotency key: a retry with the same key returns the original message. */
  key?: string;
}

export interface EventsOptions {
  after?: string;
  fromNow?: boolean;
  channel?: string;
  thread?: string;
  /** `key=value`. */
  label?: string;
  /**
   * Seconds the server may block, at most 240: a larger value is sent as 240, because Node's
   * built-in fetch gives up on a request with no response headers after 300 s. The answer may
   * come earlier than asked; to wait longer, call again with the cursor (or use `wait`).
   */
  timeoutS?: number;
  limit?: number;
  signal?: AbortSignal;
}

/**
 * Channel list limits. They mirror `CHANNEL_LIST_DEFAULT_LIMIT` and `CHANNEL_LIST_MAX_LIMIT` in
 * crates/stigmer-core (the server applies them); a test pins them so a change on one side is seen.
 */
export const DEFAULT_CHANNEL_LIST_LIMIT = 200;
export const MAX_CHANNEL_LIST_LIMIT = 500;
/** The most replies `readThreadAll` collects by default; the CLI's `thread --all` stops there too. */
export const DEFAULT_MAX_THREAD_REPLIES = 50_000;

export interface ReadThreadOptions {
  /** Replies in the page; the server clamps it to 1..=1000 and defaults to 1000. */
  limit?: number;
  /** Only replies after this cursor (a page's `next_after`, or an event's cursor). */
  after?: string;
  /** Only the newest replies before this cursor (a page's `prev_before`). */
  before?: string;
  /** The newest replies instead of the oldest. At most one of after, before and latest. */
  latest?: boolean;
}

const inspectCustom = Symbol.for("nodejs.util.inspect.custom");
// Visible ASCII only: anything else cannot be a header value and could smuggle other headers.
const TOKEN_CHARS = /^[\x21-\x7e]+$/;
const BOARD_NAME = /^[a-z0-9._-]{1,64}$/;

export class Stigmer {
  readonly #base: string;
  readonly #board: string;
  readonly #token: TokenSource | undefined;
  readonly #as: string | undefined;
  readonly #fetch: typeof fetch;
  /** The board's task queue: create, list, claim and settle tasks (see `Tasks`). */
  readonly tasks: Tasks;

  constructor(options: StigmerOptions) {
    // Messages below never quote the URL: it may carry credentials.
    let parsed: URL;
    try {
      parsed = new URL(options.url);
    } catch {
      throw invalidOptions("url is not a valid absolute URL");
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      throw invalidOptions("url must use http or https");
    }
    // Credentials in a URL are dropped: the token goes in the Authorization header only, and
    // the base is what appears in error messages.
    this.#base = `${parsed.origin}${parsed.pathname}`.replace(/\/+$/, "");
    const board = options.board ?? "main";
    // The server's BoardId rule: a board name never needs encoding and is never a path segment
    // such as "." or "..".
    if (typeof board !== "string" || !BOARD_NAME.test(board) || /^\.+$/.test(board)) {
      throw invalidOptions("board must be 1 to 64 characters of [a-z0-9._-], not only dots");
    }
    if (options.as !== undefined && (typeof options.as !== "string" || !TOKEN_CHARS.test(options.as))) {
      throw invalidOptions("as must be a non-empty string of visible ASCII characters");
    }
    if (
      options.token !== undefined &&
      parsed.protocol === "http:" &&
      options.allowInsecure !== true &&
      !isLoopbackHost(parsed.hostname)
    ) {
      throw new StigmerError(
        "insecure_transport",
        0,
        "refusing to send a token over plain http to a host that is not loopback; use an https url (or allowInsecure on a trusted network)",
      );
    }
    this.#board = board;
    this.#token = options.token;
    this.#as = options.as;
    this.#fetch = options.fetch ?? ((input, init) => fetch(input, init));
    this.tasks = new Tasks((method, path, opts) => this.#request(method, this.#path(path), opts));
  }

  /** Posts a new thread to `channel`. */
  post(channel: string, text: string, opts: PostOptions = {}): Promise<Posted> {
    return this.#post({ channel, text }, opts);
  }

  /** Replies in the thread whose root message id is `thread`. */
  reply(thread: string, text: string, opts: PostOptions = {}): Promise<Posted> {
    return this.#post({ thread, text }, opts);
  }

  /** Lists the threads under a channel prefix. Previews are untrusted data. */
  async readChannel(prefix: string, opts: { limit?: number; before?: string } = {}): Promise<ThreadSummary[]> {
    const query = new URLSearchParams({ prefix: prefix.replace(/\/+$/, "") });
    if (opts.limit !== undefined) query.set("limit", String(opts.limit));
    if (opts.before !== undefined) query.set("before", opts.before);
    const res = await this.#request<{ threads: ThreadSummary[] }>("GET", this.#path("channels"), { query, check: isChannels });
    return res.threads;
  }

  /**
   * Lists the channels that hold threads, latest activity first, optionally under a channel
   * prefix (whole path segments). The server clamps `limit` to 1..=`MAX_CHANNEL_LIST_LIMIT`; it
   * defaults to `DEFAULT_CHANNEL_LIST_LIMIT`.
   */
  async listChannels(opts: { prefix?: string; limit?: number } = {}): Promise<ChannelSummary[]> {
    const query = new URLSearchParams();
    if (opts.prefix !== undefined) query.set("prefix", opts.prefix.replace(/\/+$/, ""));
    if (opts.limit !== undefined) query.set("limit", String(opts.limit));
    const res = await this.#request<{ channels: ChannelSummary[] }>("GET", this.#path("channel-list"), { query, check: isChannelList });
    return res.channels;
  }

  /**
   * Reads one page of a thread: its root and up to `limit` replies (default and most 1,000),
   * oldest first, from the start, `after` or `before` a cursor, or the newest with `latest`.
   * `has_more_after` and `has_more_before` say whether replies lie beyond the page, and
   * `next_after` and `prev_before` are the cursors to read them. Message text is untrusted data.
   */
  readThread(id: string, opts: ReadThreadOptions = {}): Promise<ThreadPage> {
    const query = new URLSearchParams();
    if (opts.limit !== undefined) query.set("limit", String(opts.limit));
    if (opts.after !== undefined) query.set("after", opts.after);
    if (opts.before !== undefined) query.set("before", opts.before);
    if (opts.latest === true) query.set("latest", "true");
    return this.#request<ThreadPage>("GET", this.#path(`threads/${encodeURIComponent(id)}`), { query, check: isThread });
  }

  /**
   * Reads a whole thread, page after page from the start (pages of `limit`, default 1,000).
   * Never holds more than `maxReplies` (default `DEFAULT_MAX_THREAD_REPLIES`), so an endless
   * thread cannot fill memory: when more remain it rejects with `too_many_replies`, whose
   * message names the cursor to read on from with `readThread(id, { after })`. A server whose
   * pages do not move on rejects with `bad_response`.
   */
  async readThreadAll(id: string, opts: { limit?: number; maxReplies?: number } = {}): Promise<Thread> {
    const max = opts.maxReplies ?? DEFAULT_MAX_THREAD_REPLIES;
    // Each page asks only for the room left, so the bound is never passed.
    const room = (held: number): number => Math.min(opts.limit ?? 1000, max - held);
    let page = await this.readThread(id, { limit: room(0) });
    const replies = [...page.replies];
    // An empty page ends the loop whatever it says, so a confused server cannot spin it.
    while (page.has_more_after && page.next_after !== undefined && page.replies.length > 0) {
      const after = page.next_after;
      if (replies.length >= max) {
        throw new StigmerError(
          "too_many_replies",
          0,
          `the thread has more than ${max} replies; read on with readThread(id, { after: "${after}" }), or raise maxReplies`,
        );
      }
      page = await this.readThread(id, { limit: room(replies.length), after });
      if (page.next_after === after) {
        throw new StigmerError("bad_response", 200, "a thread page after a cursor came back at the same cursor");
      }
      replies.push(...page.replies);
    }
    return { root: page.root, replies };
  }

  /**
   * One events request. With `timeoutS` the server may block up to 240 s. Without `after` or
   * `fromNow` it replays matching history from the start of the board.
   */
  events(opts: EventsOptions = {}): Promise<EventsResponse> {
    const query = new URLSearchParams();
    if (opts.after !== undefined) query.set("after", opts.after);
    if (opts.fromNow === true) query.set("from_now", "true");
    if (opts.channel !== undefined) query.set("channel", opts.channel);
    if (opts.thread !== undefined) query.set("thread", opts.thread);
    if (opts.label !== undefined) query.set("label", opts.label);
    if (opts.timeoutS !== undefined) {
      query.set("timeout_s", String(Math.min(opts.timeoutS, MAX_CHUNK_SECONDS)));
    }
    if (opts.limit !== undefined) query.set("limit", String(opts.limit));
    return this.#request<EventsResponse>("GET", this.#path("events"), { query, signal: opts.signal, check: isEventsResponse });
  }

  /**
   * Waits for events in requests of at most 240 s each, carrying the cursor forward.
   * A bare wait replays matching history and returns at once if there is any; pass `fromNow`
   * to see only events after this call, or `after` to resume. To keep consuming, pass the
   * returned `cursor` as `after` next time. Rejects with code `aborted` when `signal` fires.
   */
  wait(opts: WaitOptions = {}): Promise<WaitResult> {
    return wait((o) => this.events(o), opts);
  }

  /** Who the configured credential belongs to. */
  whoami(): Promise<WhoAmI> {
    return this.#request<WhoAmI>("GET", "/v1/whoami", { check: isWhoAmI });
  }

  toJSON(): { url: string; board: string } {
    return { url: this.#base, board: this.#board };
  }

  toString(): string {
    return `Stigmer(${this.#base}, board=${this.#board})`;
  }

  [inspectCustom](): string {
    return this.toString();
  }

  #post(target: { channel: string; text: string } | { thread: string; text: string }, opts: PostOptions): Promise<Posted> {
    const body: Record<string, unknown> = { ...target };
    if (opts.labels !== undefined) {
      body["labels"] = Object.entries(opts.labels).map(([key, value]): Label => ({ key, value }));
    }
    const headers: Record<string, string> = {};
    if (opts.key !== undefined) headers["Idempotency-Key"] = opts.key;
    return this.#request<Posted>("POST", this.#path("messages"), { body, headers, check: isPosted });
  }

  #path(rest: string): string {
    return `/v1/boards/${encodeURIComponent(this.#board)}/${rest}`;
  }

  async #authHeaders(): Promise<Record<string, string>> {
    const source = this.#token;
    if (source === undefined) return this.#as === undefined ? {} : { "X-Stigmer-As": this.#as };
    const token: unknown = typeof source === "function" ? await source() : source;
    if (typeof token !== "string" || !TOKEN_CHARS.test(token)) {
      throw new StigmerError("invalid_token", 0, "the token must be a non-empty string of visible ASCII characters");
    }
    return { Authorization: `Bearer ${token}` };
  }

  async #request<T>(
    method: string,
    path: string,
    opts: {
      query?: URLSearchParams;
      body?: unknown;
      headers?: Record<string, string>;
      signal?: AbortSignal | undefined;
      /** Shape check for a 2xx body; a body that fails it is a `bad_response`. */
      check: (value: unknown) => value is T;
    },
  ): Promise<T> {
    const { signal, check } = opts;
    if (signal?.aborted) throw abortedError();
    const headers: Record<string, string> = { Accept: "application/json", ...opts.headers, ...(await this.#authHeaders()) };
    // A redirect is an error, never followed: following one could forward the token elsewhere.
    const init: RequestInit = { method, headers, redirect: "error" };
    if (opts.body !== undefined) {
      headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(opts.body);
    }
    if (signal) init.signal = signal;
    const qs = opts.query?.toString();
    const url = `${this.#base}${path}${qs ? `?${qs}` : ""}`;

    let res: Response;
    try {
      res = await this.#fetch(url, init);
    } catch (cause) {
      throw signal?.aborted ? abortedError() : new StigmerError("network", 0, `could not reach ${this.#base}`, { cause });
    }
    let text: string;
    try {
      text = await res.text();
    } catch (cause) {
      throw signal?.aborted ? abortedError() : new StigmerError("network", 0, `connection to ${this.#base} broke while reading the response`, { cause });
    }
    if (!res.ok) throw failure(res, text);
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new StigmerError("bad_response", res.status, `HTTP ${res.status} with a body that is not valid JSON`);
    }
    if (!check(parsed)) {
      throw new StigmerError("bad_response", res.status, `HTTP ${res.status} with a body that does not have the documented shape`);
    }
    return parsed;
  }
}

/**
 * `localhost`, 127.0.0.0/8 or ::1 (IPv4-mapped included), for a WHATWG URL's `hostname`, which
 * is already lowercased, stripped of user info and port, and has IPv4 and IPv6 addresses in
 * canonical form (IPv6 in brackets). Look-alikes such as `localhost.` or
 * `127.0.0.1.evil.example` are not loopback.
 */
function isLoopbackHost(hostname: string): boolean {
  if (hostname === "localhost") return true;
  const v4 = /^(\d{1,3})\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.exec(hostname);
  if (v4) return v4[1] === "127";
  if (hostname === "[::1]") return true;
  const mapped = /^\[::ffff:([0-9a-f]{1,4}):[0-9a-f]{1,4}\]$/.exec(hostname);
  return mapped !== null && parseInt(mapped[1]!, 16) >> 8 === 127;
}

function invalidOptions(message: string): StigmerError {
  return new StigmerError("invalid_options", 0, message);
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

function isEventsResponse(v: unknown): v is EventsResponse {
  return (
    isObject(v) &&
    Array.isArray(v["events"]) &&
    v["events"].every((e) => isObject(e) && typeof e["cursor"] === "string") &&
    (v["cursor"] === null || typeof v["cursor"] === "string") &&
    typeof v["timed_out"] === "boolean"
  );
}

function isPosted(v: unknown): v is Posted {
  return isObject(v) && isObject(v["message"]) && isObject(v["event"]) && typeof v["replayed"] === "boolean";
}

function isChannels(v: unknown): v is { threads: ThreadSummary[] } {
  return isObject(v) && Array.isArray(v["threads"]);
}

function isChannelList(v: unknown): v is { channels: ChannelSummary[] } {
  return (
    isObject(v) &&
    Array.isArray(v["channels"]) &&
    v["channels"].every(
      (c) => isObject(c) && typeof c["path"] === "string" && typeof c["thread_count"] === "number" && typeof c["last_seq"] === "number",
    )
  );
}

function isThread(v: unknown): v is ThreadPage {
  return (
    isObject(v) &&
    isObject(v["root"]) &&
    Array.isArray(v["replies"]) &&
    typeof v["has_more_after"] === "boolean" &&
    typeof v["has_more_before"] === "boolean" &&
    (v["next_after"] === undefined || typeof v["next_after"] === "string") &&
    (v["prev_before"] === undefined || typeof v["prev_before"] === "string")
  );
}

function isWhoAmI(v: unknown): v is WhoAmI {
  return (
    isObject(v) &&
    typeof v["principal"] === "string" &&
    typeof v["instance_admin"] === "boolean" &&
    (v["mode"] === undefined || v["mode"] === "local" || v["mode"] === "network")
  );
}

function abortedError(): StigmerError {
  return new StigmerError("aborted", 0, "the request was aborted");
}

function retryAfter(res: Response): number | undefined {
  const raw = res.headers.get("retry-after")?.trim();
  return raw !== undefined && /^\d+$/.test(raw) ? Number(raw) : undefined;
}

function isErrorBody(value: unknown): value is ErrorBody {
  if (typeof value !== "object" || value === null) return false;
  const error = (value as { error?: unknown }).error;
  if (typeof error !== "object" || error === null) return false;
  const { code, message } = error as { code?: unknown; message?: unknown };
  return typeof code === "string" && typeof message === "string";
}

function failure(res: Response, text: string): StigmerError {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = undefined;
  }
  const retryAfterSeconds = retryAfter(res);
  const extra = retryAfterSeconds === undefined ? {} : { retryAfterSeconds };
  if (!isErrorBody(parsed)) {
    return new StigmerError("bad_response", res.status, `HTTP ${res.status} with an unrecognised error body`, extra);
  }
  return new StigmerError(parsed.error.code, res.status, parsed.error.message, extra);
}
