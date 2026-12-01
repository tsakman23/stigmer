// Timers that run only when a test moves the clock: no real time passes in any test.

import type { Timers } from "../src/live";

type Entry = { at: number; ms: number; fn: () => void };

export class FakeTimers implements Timers {
  now = 0;
  #next = 1;
  readonly #due = new Map<number, Entry>();
  /** Every delay ever asked for, in order. */
  readonly asked: number[] = [];

  setTimeout = (fn: () => void, ms: number): unknown => {
    const id = this.#next++;
    this.#due.set(id, { at: this.now + ms, ms, fn });
    this.asked.push(ms);
    return id;
  };

  clearTimeout = (id: unknown): void => {
    this.#due.delete(id as number);
  };

  /** The delays of the timers still pending, in the order they were set. */
  get pending(): number[] {
    return [...this.#due.values()].map((e) => e.ms);
  }

  /** Moves the clock `ms` forward, running every timer that comes due, in order. */
  advance(ms: number): void {
    const until = this.now + ms;
    for (;;) {
      let first: [number, Entry] | null = null;
      for (const entry of this.#due) if (entry[1].at <= until && (first === null || entry[1].at < first[1].at)) first = entry;
      if (first === null) break;
      this.#due.delete(first[0]);
      this.now = first[1].at;
      first[1].fn();
    }
    this.now = until;
  }
}
