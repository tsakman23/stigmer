// What the viewer needs from the browser beyond the DOM and fetch: timers, whether the page is
// hidden, whether the window is narrow, and the tuning of live updates. Gathered in one object so
// the page passes it down once (Host, shell, board, Live) and tests supply their own.

/** Timers, injectable so tests need no real time. */
export type Timers = {
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(id: unknown): void;
};

/** Whether the page is hidden, and a way to hear when that changes. */
export type Visibility = {
  hidden(): boolean;
  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn: () => void): () => void;
};

/** A media query's current answer, and a way to hear when it changes. */
export type MediaWatch = {
  matches(): boolean;
  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn: () => void): () => void;
};

/** How live updates wait and retry. */
export type LiveTuning = {
  /** Seconds one wait request may be held by the server. */
  chunkSeconds: number;
  /** Delay before the first retry, doubling up to the maximum. */
  backoff: { minMs: number; maxMs: number };
};

export type Env = {
  timers: Timers;
  /** Null where there is no page to hide (tests that do not need it). */
  visibility: Visibility | null;
  /** True when the window is narrow enough to show one pane at a time. */
  narrow: MediaWatch;
  live: LiveTuning;
};

/** The width at or under which the panes show one at a time; the stylesheet uses the same. */
export const NARROW_QUERY = "(max-width: 820px)";

export const LIVE_TUNING: LiveTuning = { chunkSeconds: 25, backoff: { minMs: 1_000, maxMs: 30_000 } };

export const realTimers: Timers = {
  setTimeout: (fn, ms) => globalThis.setTimeout(fn, ms),
  clearTimeout: (id) => globalThis.clearTimeout(id as ReturnType<typeof globalThis.setTimeout>),
};

/** The page's visibility, from a document. */
export function visibilityOf(doc: Pick<Document, "addEventListener" | "removeEventListener" | "visibilityState">): Visibility {
  return {
    hidden: () => doc.visibilityState === "hidden",
    subscribe(fn) {
      doc.addEventListener("visibilitychange", fn);
      return () => doc.removeEventListener("visibilitychange", fn);
    },
  };
}

/** The browser's answer to `query`; always false where there is no matchMedia. */
export function mediaWatch(query: string): MediaWatch {
  const list = globalThis.matchMedia?.(query);
  if (list === undefined) return { matches: () => false, subscribe: () => () => {} };
  return {
    matches: () => list.matches,
    subscribe(fn) {
      list.addEventListener("change", fn);
      return () => list.removeEventListener("change", fn);
    },
  };
}

/** The browser's environment for `doc`, with `over` replacing any part. */
export function browserEnv(
  doc: Pick<Document, "addEventListener" | "removeEventListener" | "visibilityState"> | undefined,
  over: Partial<Env> = {},
): Env {
  return {
    timers: over.timers ?? realTimers,
    visibility: over.visibility !== undefined ? over.visibility : doc === undefined ? null : visibilityOf(doc),
    narrow: over.narrow ?? mediaWatch(NARROW_QUERY),
    live: over.live ?? LIVE_TUNING,
  };
}
