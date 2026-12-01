// A Live on its own for the tests: a fake feed, fake timers, a page whose visibility the test
// sets, and what the handlers were told.

import { Api, type ViewerEvent } from "../src/api";
import { Live, type LiveStatus, type StopReason, type Visibility } from "../src/live";
import { FakeFeed, serverFetch, type FeedRequest } from "./harness";
import { FakeTimers } from "./timers";

/** A page whose visibility the test sets. */
export function page(): Visibility & { set(hidden: boolean): void } {
  let hidden = false;
  const fns = new Set<() => void>();
  return {
    hidden: () => hidden,
    subscribe(fn) {
      fns.add(fn);
      return () => fns.delete(fn);
    },
    set(next) {
      hidden = next;
      for (const fn of fns) fn();
    },
  };
}

export function setup(options: { visibility?: Visibility } = {}) {
  const feed = new FakeFeed();
  const { fetchFn, calls } = serverFetch({}, feed);
  const timers = new FakeTimers();
  const seen: ViewerEvent[][] = [];
  const statuses: LiveStatus[] = [];
  const reasons: (StopReason | undefined)[] = [];
  let resyncs = 0;
  const live = new Live(
    new Api("", fetchFn),
    "main",
    {
      onEvents: (e) => void seen.push(e),
      onStatus: (s, reason) => {
        statuses.push(s);
        reasons.push(reason);
      },
      onResync: () => void resyncs++,
    },
    { timers, ...options },
  );
  return { feed, calls, timers, seen, statuses, reasons, live, resyncs: () => resyncs };
}

/** A request as a short string: where it starts and how long it may wait. */
export const shape = (r: FeedRequest): string => `${r.fromNow ? "now" : (r.after ?? "start")}/${r.timeoutS}`;
export const shapes = (feed: FakeFeed): string[] => feed.requests.map(shape);
/** Requests in flight: sent, not answered, not aborted. */
export const inFlight = (feed: FakeFeed): number => feed.requests.filter((r) => !r.answered && !r.aborted).length;
