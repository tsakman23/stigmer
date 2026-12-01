// Timers that run only when a test moves the clock (no real time passes in any test), and a media
// query whose answer the test sets.

import type { MediaWatch, Timers } from "../src/env";

/** A media query the test answers: set() changes the answer and tells the listeners. */
export class FakeMedia implements MediaWatch {
  readonly #fns = new Set<() => void>();
  constructor(private answer: boolean) {}
  matches = (): boolean => this.answer;
  subscribe = (fn: () => void): (() => void) => {
    this.#fns.add(fn);
    return () => this.#fns.delete(fn);
  };
  /** How many listeners are attached. */
  get listeners(): number {
    return this.#fns.size;
  }
  set(answer: boolean): void {
    this.answer = answer;
    for (const fn of [...this.#fns]) fn();
  }
}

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
