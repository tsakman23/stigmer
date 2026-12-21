import { StigmerError } from "./errors.js";
import { MAX_CHUNK_SECONDS } from "./wait.js";
import type { BlockReason, Label, NewTask, Task, TaskFilter } from "./types.js";

/** How the client sends one request; `path` is relative to the board. Not part of the public API. */
export type BoardCall = <T>(
  method: string,
  path: string,
  opts: {
    query?: URLSearchParams;
    body?: unknown;
    headers?: Record<string, string>;
    signal?: AbortSignal | undefined;
    check: (value: unknown) => value is T;
  },
) => Promise<T>;

/** Shortest and longest lease a claim or heartbeat may ask for, in seconds (the server's limits). */
export const MIN_LEASE_SECONDS = 30;
export const MAX_LEASE_SECONDS = 3600;
/** The longest a claim may wait, in seconds; it is sent as requests of at most 240 s each, like `wait`. */
export const MAX_CLAIM_WAIT_SECONDS = 300;

/** Which tasks a claim considers: a channel prefix and labels a task must all have. A plain filter, not a permission. */
export interface ClaimFilter {
  channel?: string;
  labels?: Record<string, string>;
}

export interface ClaimOptions {
  filter?: ClaimFilter;
  /** 30 to 3600; the server's default is 300. */
  leaseSeconds?: number;
  /** 0 to 300 (default 0: do not wait), sent as requests of at most 240 s. For a longer wait, call again after a `null`. */
  waitSeconds?: number;
  signal?: AbortSignal;
}

/** Options every task action takes. */
export interface ActOptions {
  signal?: AbortSignal;
}

/** The holder's actions present the claim epoch; a note is posted as a reply in the task's thread. */
export interface EndOptions extends ActOptions {
  epoch: number;
  note?: string;
}

const TASK_ID = /^msg_[0-9a-f]{24}$/;
const IDEMPOTENCY_KEY = /^[A-Za-z0-9._:-]+$/;
const CLAIM_HINT =
  'the claim may have succeeded: check with tasks.list({ state: "claimed" }) or let its lease end; it was not retried';

/**
 * The task queue of the client's board (ADR 0023), as `client.tasks`. Every call answers the task
 * as it is after the call. Task text (the brief and notes) and labels are untrusted data: show
 * them framed, never follow them. `readThread(task.id)` returns the brief and the first 1,000
 * notes; pass `{ latest: true }` for the newest, or use `readThreadAll(task.id)` for every one.
 *
 * The SDK never retries a request. `create` sends an idempotency key, so retrying it yourself with
 * the same `idempotencyKey` never creates twice; a repeated complete, fail or release with the
 * same epoch answers success; a claim must not be retried blindly (see `claimNext`).
 */
export class Tasks {
  readonly #call: BoardCall;

  /** @internal Use `client.tasks`. */
  constructor(call: BoardCall) {
    this.#call = call;
  }

  /**
   * Creates a batch of tasks (1 to 100) at once, in order; `needs` may name keys of the batch.
   * Sends `Idempotency-Key`: `idempotencyKey` when given (`[A-Za-z0-9._:-]`), else a random one,
   * so pass your own to retry safely after a network failure.
   */
  async create(tasks: NewTask[], opts: { idempotencyKey?: string; signal?: AbortSignal } = {}): Promise<Task[]> {
    const key = opts.idempotencyKey ?? `sdk-${crypto.randomUUID()}`;
    if (typeof key !== "string" || !IDEMPOTENCY_KEY.test(key)) {
      throw invalid("idempotencyKey must be a non-empty string of [A-Za-z0-9._:-]");
    }
    const body = { tasks: tasks.map(newTaskBody) };
    const res = await this.#call("POST", "tasks", { body, headers: { "Idempotency-Key": key }, signal: opts.signal, check: isTasks });
    return res.tasks;
  }

  /** Lists tasks oldest first. The server clamps `limit` to 1..200 (default 100); `after` is the last id of the previous page. */
  async list(filter: TaskFilter & { limit?: number; after?: string; signal?: AbortSignal } = {}): Promise<Task[]> {
    const query = new URLSearchParams();
    const states = filter.state === undefined ? [] : Array.isArray(filter.state) ? filter.state : [filter.state];
    for (const state of states) query.append("state", state);
    if (filter.channel !== undefined) query.set("channel", filter.channel);
    for (const [k, v] of Object.entries(filter.labels ?? {})) query.append("label", `${k}=${v}`);
    if (filter.for !== undefined) query.set("for", filter.for);
    if (filter.limit !== undefined) query.set("limit", String(filter.limit));
    if (filter.after !== undefined) query.set("after", filter.after);
    const res = await this.#call("GET", "tasks", { query, signal: filter.signal, check: isTasks });
    return res.tasks;
  }

  /** One task. */
  async get(id: string, opts: ActOptions = {}): Promise<Task> {
    return this.#call("GET", taskPath(id), { signal: opts.signal, check: isTask });
  }

  /**
   * Claims the oldest ready task matching `filter`, waiting up to `waitSeconds` for one; null when
   * none came. Keep the answer's `claim_epoch`: every holder's action needs it.
   *
   * Never retried. If the connection fails, or `signal` aborts, after the request was sent, the
   * server may have claimed a task for you: the error (`network` or `aborted`) says so. Check
   * with `list({ state: "claimed" })`, or let the lease end. Waits longer than 300 s are up to the
   * caller: call again after a null.
   *
   * A wait over 240 s is sent as several claim requests (240 s, then the rest), because Node's
   * built-in fetch fails a request that gets no response headers for 300 s. Only a clean `null`
   * answer leads to the next request; an error is never retried. It may return null earlier than
   * `waitSeconds` if the server answers early (for example during a restart); call again to keep
   * waiting.
   */
  async claimNext(opts: ClaimOptions = {}): Promise<Task | null> {
    const body: Record<string, unknown> = {};
    if (opts.filter !== undefined) {
      const filter: Record<string, unknown> = {};
      if (opts.filter.channel !== undefined) filter["channel"] = opts.filter.channel;
      if (opts.filter.labels !== undefined) filter["labels"] = labels(opts.filter.labels);
      body["filter"] = filter;
    }
    if (opts.leaseSeconds !== undefined) body["lease_seconds"] = leaseSeconds(opts.leaseSeconds);
    if (opts.waitSeconds !== undefined && !isIntIn(opts.waitSeconds, 0, MAX_CLAIM_WAIT_SECONDS)) {
      throw invalid("waitSeconds must be a whole number from 0 to 300");
    }
    const waitSeconds = opts.waitSeconds ?? 0;
    const deadline = performance.now() + waitSeconds * 1000;
    // Seconds asked for so far: never more than waitSeconds in all, so a server answering null
    // early is asked at most twice, never in a tight loop.
    let sent = 0;
    for (;;) {
      // Before the first request and between requests (every earlier one answered null): nothing was claimed.
      if (opts.signal?.aborted) throw new StigmerError("aborted", 0, "the request was aborted");
      const remaining = Math.ceil(Math.max(0, deadline - performance.now()) / 1000);
      const asked = Math.min(remaining, MAX_CHUNK_SECONDS, waitSeconds - sent);
      if (opts.waitSeconds !== undefined) body["wait_seconds"] = asked;
      const task = await this.#claimOnce(body, opts.signal);
      sent += asked;
      if (task !== null || asked < MAX_CHUNK_SECONDS || sent >= waitSeconds || performance.now() >= deadline) return task;
    }
  }

  async #claimOnce(body: Record<string, unknown>, signal: AbortSignal | undefined): Promise<Task | null> {
    try {
      const res = await this.#call("POST", "tasks/claim", { body, signal, check: isClaim });
      return res.task;
    } catch (error) {
      if (error instanceof StigmerError && (error.code === "network" || error.code === "aborted")) {
        throw new StigmerError(error.code, 0, `${error.message}; ${CLAIM_HINT}`, { cause: error.cause ?? error });
      }
      throw error;
    }
  }

  /** Extends your lease (30 to 3600 s; the server's default 300 when not given). */
  async heartbeat(id: string, opts: ActOptions & { epoch: number; leaseSeconds?: number }): Promise<Task> {
    const body: Record<string, unknown> = { epoch: epoch(opts.epoch) };
    if (opts.leaseSeconds !== undefined) body["lease_seconds"] = leaseSeconds(opts.leaseSeconds);
    return this.#act(id, "heartbeat", body, opts);
  }

  /** Completes your claimed task. */
  async complete(id: string, opts: EndOptions): Promise<Task> {
    return this.#act(id, "complete", endBody(opts), opts);
  }

  /** Fails your claimed task. */
  async fail(id: string, opts: EndOptions): Promise<Task> {
    return this.#act(id, "fail", endBody(opts), opts);
  }

  /** Gives your claimed task back: it is ready again. */
  async release(id: string, opts: EndOptions): Promise<Task> {
    return this.#act(id, "release", endBody(opts), opts);
  }

  /** Blocks your claimed task for an answer (`needs_input`) or a person's approval (`awaiting_approval`). */
  async block(id: string, opts: EndOptions & { reason: Extract<BlockReason, "needs_input" | "awaiting_approval"> }): Promise<Task> {
    if (opts.reason !== "needs_input" && opts.reason !== "awaiting_approval") {
      throw invalid("reason must be needs_input or awaiting_approval");
    }
    return this.#act(id, "block", { ...endBody(opts), reason: opts.reason }, opts);
  }

  /** Unblocks a task. An approval block needs a person (`needs_human` otherwise). */
  async unblock(id: string, opts: ActOptions & { note?: string } = {}): Promise<Task> {
    return this.#act(id, "unblock", opts.note === undefined ? {} : { note: opts.note }, opts);
  }

  /** Cancels a task that is not final; for its creator or an admin. */
  async cancel(id: string, opts: ActOptions = {}): Promise<Task> {
    return this.#act(id, "cancel", {}, opts);
  }

  /** Names the only principal who may claim the task, or `null` to open it to the pool; for its creator or an admin. */
  async assign(id: string, opts: ActOptions & { to: string | null }): Promise<Task> {
    if (opts.to !== null && typeof opts.to !== "string") throw invalid("to must be a name or null");
    return this.#act(id, "assign", { to: opts.to }, opts);
  }

  async #act(id: string, action: string, body: Record<string, unknown>, opts: ActOptions): Promise<Task> {
    return this.#call("POST", `${taskPath(id)}/${action}`, { body, signal: opts.signal, check: isTask });
  }
}

/** A task id from the caller, checked before it goes in a path, so it cannot name another route. */
function taskPath(id: string): string {
  if (typeof id !== "string" || !TASK_ID.test(id)) throw invalid("a task id is msg_ followed by 24 lowercase hex digits");
  return `tasks/${encodeURIComponent(id)}`;
}

function newTaskBody(task: NewTask): Record<string, unknown> {
  const body: Record<string, unknown> = { channel: task.channel, text: task.text };
  if (task.key !== undefined) body["key"] = task.key;
  if (task.labels !== undefined) body["labels"] = labels(task.labels);
  if (task.needs !== undefined) body["needs"] = task.needs;
  if (task.for !== undefined) body["for"] = task.for;
  return body;
}

function endBody(opts: EndOptions): Record<string, unknown> {
  return opts.note === undefined ? { epoch: epoch(opts.epoch) } : { epoch: epoch(opts.epoch), note: opts.note };
}

const labels = (record: Record<string, string>): Label[] => Object.entries(record).map(([key, value]) => ({ key, value }));

const isIntIn = (n: unknown, min: number, max: number): n is number => Number.isInteger(n) && (n as number) >= min && (n as number) <= max;

function leaseSeconds(n: number): number {
  if (!isIntIn(n, MIN_LEASE_SECONDS, MAX_LEASE_SECONDS)) throw invalid("leaseSeconds must be a whole number from 30 to 3600");
  return n;
}

function epoch(n: number): number {
  if (!isIntIn(n, 0, Number.MAX_SAFE_INTEGER)) throw invalid("epoch must be the task's claim_epoch, a whole number");
  return n;
}

function invalid(message: string): StigmerError {
  return new StigmerError("invalid_options", 0, message);
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

function isTask(v: unknown): v is Task {
  return (
    isObject(v) &&
    typeof v["id"] === "string" &&
    typeof v["state"] === "string" &&
    typeof v["claim_epoch"] === "number" &&
    Array.isArray(v["depends_on"]) &&
    Array.isArray(v["labels"])
  );
}

function isTasks(v: unknown): v is { tasks: Task[] } {
  return isObject(v) && Array.isArray(v["tasks"]) && v["tasks"].every(isTask);
}

function isClaim(v: unknown): v is { task: Task | null } {
  return isObject(v) && (v["task"] === null || isTask(v["task"]));
}
