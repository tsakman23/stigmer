// Live updates: one long wait per open board on the event feed, following ADR 0005 (ADR 0021).
//
// Every (re)connection starts with a read that does not wait: the first one asks `from_now`
// (the only request that may), later ones resume after the last cursor, so events that landed
// while the page was not waiting are caught up and nothing is skipped. A successful answer means
// the server is reachable: the status is "live". Then the page waits, one chunk at a time (25 s
// by default, short enough for browsers and proxies), always resuming from the last cursor.
// When `from_now` returns no cursor the board was empty, and the next request starts from the
// beginning, as the SDK does.
//
// Failures: no answer or a 5xx shows "reconnecting" and tries again after 1 s, doubling to 30 s
// (reset by a success), resuming from the cursor it has. A 429 on a wait means the server's cap
// on open waits is reached: the status is "limited" and nothing retries until retry() is called.
// An invalid cursor asks the app to reload what it shows (onResync) and starts again from now.
// A 401 is handled once for the whole page by Api (the session ended): the feed just stops.
//
// Only a visible page holds a wait: when it is hidden the request is aborted (the server's slot
// is freed) with no change of status, and when it is shown again the feed catches up and waits
// again. After stop() no request is pending and no handler is called again.

import { InvalidCursor, RateLimited, Unauthorized, type Api, type ViewerEvent } from "./api";
import { LIVE_TUNING, realTimers, type Env, type LiveTuning, type Timers, type Visibility } from "./env";

export type { Timers, Visibility } from "./env";

export type LiveStatus = "live" | "reconnecting" | "limited";

export type LiveHandlers = {
  /** New events, in log order. They carry no message text. */
  onEvents(events: ViewerEvent[]): void;
  onStatus(status: LiveStatus): void;
  /** The cursor was refused: reload the lists and the open thread. */
  onResync(): void;
};

/** The parts of the page's environment a feed uses; each defaults to the browser's (or none). */
export type LiveEnv = Partial<Pick<Env, "timers" | "visibility" | "live">>;

/** Where the next request starts. */
type Start = { kind: "now" } | { kind: "beginning" } | { kind: "after"; cursor: string };

export class Live {
  readonly #chunkSeconds: number;
  readonly #backoff: LiveTuning["backoff"];
  readonly #timers: Timers;
  readonly #visibility: Visibility | null;
  #start: Start = { kind: "now" };
  #running = false;
  #stopped = false;
  /** Hidden: nothing is in flight until the page is shown again. */
  #paused = false;
  #status: LiveStatus | null = null;
  #delayMs: number;
  #request: AbortController | null = null;
  #timer: unknown = null;
  #unsubscribe: (() => void) | null = null;
  /** Bumped whenever what is in flight is abandoned; an answer for an older run is dropped. */
  #run = 0;

  constructor(
    readonly api: Api,
    readonly board: string,
    readonly handlers: LiveHandlers,
    env: LiveEnv = {},
  ) {
    const tuning = env.live ?? LIVE_TUNING;
    this.#chunkSeconds = tuning.chunkSeconds;
    this.#backoff = tuning.backoff;
    this.#timers = env.timers ?? realTimers;
    this.#visibility = env.visibility ?? null;
    this.#delayMs = this.#backoff.minMs;
  }

  /** The last status reported, or null before the first answer. */
  get status(): LiveStatus | null {
    return this.#status;
  }

  /** Starts following the board. Calling it again, or after stop(), does nothing. */
  start(): void {
    if (this.#running || this.#stopped) return;
    this.#running = true;
    if (this.#visibility !== null) this.#unsubscribe = this.#visibility.subscribe(() => this.#visibilityChanged());
    this.#connect();
  }

  /** Stops for good: aborts the pending request and cancels any retry. No handler is called after. */
  stop(): void {
    this.#stopped = true;
    this.#running = false;
    this.#halt();
    this.#unsubscribe?.();
    this.#unsubscribe = null;
  }

  /** Connects again now, from the last cursor: after "limited", or to skip a backoff delay. */
  retry(): void {
    if (!this.#running) return;
    this.#delayMs = this.#backoff.minMs;
    this.#connect();
  }

  /** Abandons what is in flight: the request is aborted and a pending retry cancelled. */
  #halt(): void {
    this.#run++;
    this.#request?.abort();
    this.#request = null;
    if (this.#timer !== null) this.#timers.clearTimeout(this.#timer);
    this.#timer = null;
  }

  #connect(): void {
    this.#halt();
    this.#paused = this.#visibility?.hidden() ?? false;
    if (this.#paused) return;
    void this.#loop(this.#run);
  }

  #visibilityChanged(): void {
    if (!this.#running) return;
    if (this.#visibility?.hidden() === true) {
      // Free the server's wait slot; the status stays as it is.
      this.#halt();
      this.#paused = true;
    } else if (this.#paused && this.#status !== "limited") {
      this.#connect();
    }
  }

  #setStatus(status: LiveStatus): void {
    if (this.#status === status) return;
    this.#status = status;
    this.handlers.onStatus(status);
  }

  /** One read that does not wait, then waits, until `run` is abandoned or a request fails. */
  async #loop(run: number): Promise<void> {
    let timeoutS = 0;
    for (;;) {
      const start = this.#start;
      const request = new AbortController();
      this.#request = request;
      let answer;
      try {
        answer = await this.api.events(this.board, {
          ...(start.kind === "after" ? { after: start.cursor } : {}),
          ...(start.kind === "now" ? { fromNow: true } : {}),
          timeoutS,
          signal: request.signal,
        });
      } catch (err) {
        if (run === this.#run) this.#failed(err);
        return;
      }
      if (run !== this.#run) return;
      if (answer.cursor !== null) this.#start = { kind: "after", cursor: answer.cursor };
      else if (start.kind === "now") this.#start = { kind: "beginning" };
      this.#delayMs = this.#backoff.minMs;
      this.#setStatus("live");
      if (run !== this.#run) return;
      if (answer.events.length > 0) this.handlers.onEvents(answer.events);
      if (run !== this.#run) return;
      timeoutS = this.#chunkSeconds;
    }
  }

  #failed(err: unknown): void {
    this.#request = null;
    // The session ended: Api has told the whole page once; there is nothing to retry.
    if (err instanceof Unauthorized) return;
    if (err instanceof RateLimited) {
      this.#setStatus("limited");
      return;
    }
    if (err instanceof InvalidCursor) {
      this.#start = { kind: "now" };
      this.handlers.onResync();
      if (this.#running) this.#connect();
      return;
    }
    this.#setStatus("reconnecting");
    const delay = this.#delayMs;
    this.#delayMs = Math.min(delay * 2, this.#backoff.maxMs);
    this.#timer = this.#timers.setTimeout(() => {
      this.#timer = null;
      this.#connect();
    }, delay);
  }
}
