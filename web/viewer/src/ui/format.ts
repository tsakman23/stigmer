// Small formatting helpers the panes share.

import { h } from "../dom";

const DATE_TIME = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** "1 thread", "3 threads". */
export const count = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

/** A time in the viewer's locale, with the full ISO time as its title. */
export function timeLabel(atMs: number): HTMLElement {
  const date = new Date(atMs);
  const valid = !Number.isNaN(date.getTime());
  return h("span", { class: "time", title: valid ? date.toISOString() : "" }, valid ? DATE_TIME.format(date) : "unknown time");
}
