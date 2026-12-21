// The loading states the board's lists go through, and the small rules shared by its reloads.

import type { ThreadPage, ThreadSummary } from "./api";

/**
 * Something being loaded: under way with nothing to show yet, there (and possibly being
 * refreshed, or with the error of a refresh that failed), or failed with nothing to show.
 */
export type Loadable<T> =
  | { state: "loading" }
  | { state: "ready"; value: T; refreshing: boolean; refreshError?: unknown }
  | { state: "failed"; error: unknown };

/**
 * How a list reloads: from scratch (false), keeping what is shown marked as refreshing (true),
 * or keeping what is shown unmarked (`"quiet"`, for live updates).
 */
export type Keep = boolean | "quiet";

export const loading = { state: "loading" } as const;

/** What a list shows while it loads: the old value, marked refreshing unless quiet, when `keep` and there is one. */
export function begin<T>(previous: Loadable<T> | null, keep: Keep): Loadable<T> {
  if (keep === false || previous?.state !== "ready") return loading;
  return keep === "quiet" ? previous : { state: "ready", value: previous.value, refreshing: true };
}

/**
 * What a list shows when its load failed: the old value with the error, if it was kept. A quiet
 * reload (one an event asked for) that fails keeps the old value as it was, with no error: the
 * live status and the next event say more than an alert would.
 */
export function failed<T>(now: Loadable<T> | null, error: unknown, keep: Keep = false): Loadable<T> {
  if (now?.state === "ready" && keep === "quiet") return now;
  return now?.state === "ready" ? { state: "ready", value: now.value, refreshing: false, refreshError: error } : { state: "failed", error };
}

/** What live events have asked to reload: nothing yet. */
export const nothingPending = () => ({ channels: false, threads: false, thread: false });

export const ready = <T>(value: T): Loadable<T> => ({ state: "ready", value, refreshing: false });

/** True when `channel` is `path` or a channel below it. */
export const isUnder = (channel: string, path: string): boolean => channel === path || channel.startsWith(`${path}/`);

/**
 * The open thread after a read of its newest page: the replies it holds (earlier pages read
 * included), then the page's replies after them, when the page reaches back to the last one
 * held; otherwise the page alone (more arrived than one page holds, so it is drawn anew).
 */
export function withLatest(held: ThreadPage, page: ThreadPage): ThreadPage {
  const last = held.replies.at(-1);
  const i = last === undefined || held.root.id !== page.root.id ? -1 : page.replies.findIndex((m) => m.id === last.id);
  if (i < 0) return page;
  return { ...held, replies: [...held.replies, ...page.replies.slice(i + 1)], has_more_after: page.has_more_after, next_after: page.next_after };
}

/**
 * `listed` with the next page added. The server pages by the current position of the thread the
 * page starts after, so a thread that became active between pages can come again: it is updated
 * in place with the newer data (reply count, last activity), never listed twice. Threads that
 * became active after the first page was read move to the top on Refresh.
 */
export function mergeThreads(listed: ThreadSummary[], page: ThreadSummary[]): ThreadSummary[] {
  const fresh = new Map(page.map((t) => [t.thread_id, t]));
  const merged = listed.map((t) => fresh.get(t.thread_id) ?? t);
  const seen = new Set(listed.map((t) => t.thread_id));
  for (const t of page) {
    if (!seen.has(t.thread_id)) {
      seen.add(t.thread_id);
      merged.push(t);
    }
  }
  return merged;
}
