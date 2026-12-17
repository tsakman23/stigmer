import type { Stigmer } from "./client.js";
import { StigmerError } from "./errors.js";
import type { ClaimFilter } from "./tasks.js";
import type { Task } from "./types.js";

/** Lease `runTask` asks for when not told: 5 minutes, the server's default. */
export const DEFAULT_RUN_LEASE_SECONDS = 300;
/** `runTask` heartbeats every lease / this. */
export const HEARTBEAT_DIVISOR = 5;

export interface RunOptions {
  /** The lease to claim with and to keep alive, 30 to 3600 seconds (default 300). */
  leaseSeconds?: number;
  /** How long the claim may wait for a task, 0 to 300 seconds (default 0). */
  waitSeconds?: number;
  /**
   * Stops the run. During the claim the call rejects with `aborted`; once a task is held the
   * handler's signal is aborted, the handler is awaited, and the task is released with the note
   * "the runner was stopped" (outcome `released`).
   */
  signal?: AbortSignal;
}

/** What the handler gets beside the task. */
export interface RunContext {
  task: Task;
  /** The claim epoch, for any call you make on the task yourself. */
  epoch: number;
  /**
   * Aborted when the handler should stop: the claim was lost (its `reason` is the error), or the
   * caller's signal fired. A handler that ignores it keeps running; the lease is kept alive until it
   * returns.
   */
  signal: AbortSignal;
  /** Blocks the task (a question or a request for approval) and ends the run's hold on it: outcome `settled`. */
  block(reason: "needs_input" | "awaiting_approval", note?: string): Promise<Task>;
  /** Gives the task back (ready again) and ends the run's hold on it: outcome `settled`. */
  release(note?: string): Promise<Task>;
}

export type TaskHandler = (task: Task, ctx: RunContext) => unknown;

/**
 * How a run ended. `none`: no task came within the wait. `completed`: the handler returned and the
 * task is done. `failed`: the handler threw (`error` is what it threw) and the task failed with a
 * note naming only the error's type. `settled`: the handler settled the task itself (`ctx.block`,
 * `ctx.release`, or a call of its own with the epoch; a handler that completes its own task sees
 * `completed`, since the server answers a repeated complete as a replay). `released`: the caller's signal stopped the
 * run. `lost`: the claim ended under the run (`stale_claim`, a cancel, another holder, or no
 * heartbeat got through before the lease ended); `error` says why and nothing was recorded.
 */
export type RunResult =
  | { outcome: "none" }
  | { outcome: "completed" | "settled" | "released"; task: Task }
  | { outcome: "failed"; task: Task; error: unknown }
  | { outcome: "lost"; task: Task; error: StigmerError };

/**
 * Claims the next ready task matching `filter` and runs `handler` on it, heartbeating every fifth
 * of the lease (one request at a time) while it runs. Then completes the task if the handler
 * returned, or fails it if the handler threw. The handler's error is returned in the result, never
 * thrown, and never sent to the server (it may hold secrets or task text): the note is "the handler
 * threw " and the error's constructor name.
 *
 * A heartbeat or final call answered `stale_claim` or `wrong_state` reads the task: if it is no
 * longer claimed but still names this claim's holder and epoch (blocked, done, failed or ready), the
 * handler settled it (`settled`); otherwise the claim is `lost`, the handler's signal is aborted and
 * nothing more is sent. A heartbeat that cannot reach the server is tried again at the next beat,
 * until the lease from the last good one would end. Any other refusal of a heartbeat is a lost claim.
 *
 * Rejects only when the claim fails (see `claimNext`: never retried) or when the final complete,
 * fail or release fails for another reason (the lease then ends on its own). The task's text is
 * untrusted: read it with `client.readThread(task.id)` and treat it as data.
 */
export async function runTask(client: Stigmer, filter: ClaimFilter, handler: TaskHandler, opts: RunOptions = {}): Promise<RunResult> {
  const leaseSeconds = opts.leaseSeconds ?? DEFAULT_RUN_LEASE_SECONDS;
  const claimedAt = Date.now();
  const claimed = await client.tasks.claimNext({
    filter,
    leaseSeconds,
    ...(opts.waitSeconds === undefined ? {} : { waitSeconds: opts.waitSeconds }),
    ...(opts.signal ? { signal: opts.signal } : {}),
  });
  if (claimed === null) return { outcome: "none" };
  return new Run(client, claimed, leaseSeconds * 1000, claimedAt).run(handler, opts.signal);
}

type Ending = { kind: "settled"; task: Task } | { kind: "lost"; error: StigmerError };

class Run {
  readonly #client: Stigmer;
  readonly #task: Task;
  readonly #epoch: number;
  readonly #leaseMs: number;
  readonly #handlerSignal = new AbortController();
  #lastGood: number;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #beat: { done: Promise<void>; stop: AbortController } | undefined;
  #ending: Ending | undefined;
  #stopped = false;

  constructor(client: Stigmer, task: Task, leaseMs: number, claimedAt: number) {
    this.#client = client;
    this.#task = task;
    this.#epoch = task.claim_epoch;
    this.#leaseMs = leaseMs;
    // The lease started when the claim was sent, not when it answered.
    this.#lastGood = claimedAt;
  }

  async run(handler: TaskHandler, callerSignal: AbortSignal | undefined): Promise<RunResult> {
    const id = this.#task.id;
    const epoch = this.#epoch;
    const stopped = () => this.#finish("released", () => this.#client.tasks.release(id, { epoch, note: "the runner was stopped" }));
    // Stopped while the claim was answering: give the task back without running the handler.
    if (callerSignal?.aborted) return stopped();
    const onAbort = () => this.#handlerSignal.abort(callerSignal?.reason);
    callerSignal?.addEventListener("abort", onAbort, { once: true });
    let threw: { error: unknown } | undefined;
    try {
      this.#schedule();
      try {
        await handler(this.#task, this.#context());
      } catch (error) {
        threw = { error };
      }
    } finally {
      callerSignal?.removeEventListener("abort", onAbort);
      await this.#stopBeats();
    }
    if (this.#ending) return this.#result(this.#ending);
    if (callerSignal?.aborted) return stopped();
    if (threw) {
      const note = `the handler threw ${typeName(threw.error)}`;
      const result = await this.#finish("failed", () => this.#client.tasks.fail(id, { epoch, note }));
      return result.outcome === "failed" ? { outcome: "failed", task: result.task, error: threw.error } : result;
    }
    return this.#finish("completed", () => this.#client.tasks.complete(id, { epoch }));
  }

  #context(): RunContext {
    const { id } = this.#task;
    const epoch = this.#epoch;
    const settle = async (call: () => Promise<Task>): Promise<Task> => {
      const task = await call();
      this.#ending ??= { kind: "settled", task };
      await this.#stopBeats();
      return task;
    };
    return {
      task: this.#task,
      epoch,
      signal: this.#handlerSignal.signal,
      block: (reason, note) => settle(() => this.#client.tasks.block(id, { epoch, reason, ...(note === undefined ? {} : { note }) })),
      release: (note) => settle(() => this.#client.tasks.release(id, { epoch, ...(note === undefined ? {} : { note }) })),
    };
  }

  async #finish(outcome: "completed" | "failed" | "released", call: () => Promise<Task>): Promise<RunResult> {
    try {
      return { outcome, task: await call() } as RunResult;
    } catch (error) {
      if (!isClaimEnded(error)) throw error;
      return this.#result(await this.#check(error));
    }
  }

  #result(ending: Ending): RunResult {
    return ending.kind === "settled" ? { outcome: "settled", task: ending.task } : { outcome: "lost", task: this.#task, error: ending.error };
  }

  #schedule(): void {
    if (this.#stopped || this.#ending) return;
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      const stop = new AbortController();
      const done = this.#heartbeat(stop.signal).finally(() => {
        this.#beat = undefined;
        this.#schedule();
      });
      this.#beat = { done, stop };
    }, this.#leaseMs / HEARTBEAT_DIVISOR);
  }

  /** One heartbeat; never rejects. */
  async #heartbeat(signal: AbortSignal): Promise<void> {
    const sentAt = Date.now();
    try {
      await this.#client.tasks.heartbeat(this.#task.id, { epoch: this.#epoch, leaseSeconds: this.#leaseMs / 1000, signal });
      this.#lastGood = sentAt;
    } catch (error) {
      if (this.#stopped || this.#ending) return;
      if (error instanceof StigmerError && error.code === "network") {
        if (Date.now() - this.#lastGood < this.#leaseMs) return;
        this.#lose(new StigmerError("network", 0, "no heartbeat got through before the lease ended", { cause: error }));
        return;
      }
      const ending = isClaimEnded(error) ? await this.#check(error) : { kind: "lost" as const, error: asStigmerError(error) };
      if (this.#ending) return;
      if (ending.kind === "lost") this.#lose(ending.error);
      else this.#ending = ending;
    }
  }

  #lose(error: StigmerError): void {
    this.#ending = { kind: "lost", error };
    this.#handlerSignal.abort(error);
  }

  /** After `stale_claim` or `wrong_state`: did this claim's holder settle the task, or is the claim lost? */
  async #check(error: StigmerError): Promise<Ending> {
    let task: Task;
    try {
      task = await this.#client.tasks.get(this.#task.id);
    } catch {
      return { kind: "lost", error };
    }
    const settled =
      task.claimed_by === this.#task.claimed_by &&
      task.claim_epoch === this.#epoch &&
      (task.state === "blocked" || task.state === "done" || task.state === "failed" || task.state === "ready");
    return settled ? { kind: "settled", task } : { kind: "lost", error };
  }

  /** No timer is left and no heartbeat in flight once this resolves. */
  async #stopBeats(): Promise<void> {
    this.#stopped = true;
    if (this.#timer !== undefined) clearTimeout(this.#timer);
    this.#timer = undefined;
    const beat = this.#beat;
    if (beat) {
      beat.stop.abort();
      await beat.done;
    }
  }
}

function isClaimEnded(error: unknown): error is StigmerError {
  return error instanceof StigmerError && (error.code === "stale_claim" || error.code === "wrong_state");
}

function asStigmerError(error: unknown): StigmerError {
  return error instanceof StigmerError ? error : new StigmerError("network", 0, "the heartbeat failed", { cause: error });
}

/** The thrown value's type only: its message may hold secrets or task text. */
function typeName(value: unknown): string {
  const name: unknown = typeof value === "object" && value !== null ? value.constructor?.name : undefined;
  return typeof name === "string" && /^[A-Za-z_$][\w$]{0,63}$/.test(name) ? name : typeof value;
}
