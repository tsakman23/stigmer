// Helpers the live-update tests share: open a board, find panes and items, read the badges and
// the status pill, and let a burst of events end.

import type { Thread } from "../src/api";
import { COALESCE_MS } from "../src/board";
import { THREAD, boardRoutes, message, mid } from "./board-fixtures";
import type { FakeElement } from "./fake-dom";
import { harness, type Harness, type Routes } from "./harness";

export async function open(routes: Routes = boardRoutes(), options: { narrow?: boolean; saved?: Record<string, string> } = {}): Promise<Harness> {
  const h = harness(routes, options.saved ?? {}, { narrow: options.narrow ?? false });
  h.feed.push({ channel: "research/tls" });
  await h.load();
  return h;
}

export const pane = (h: Harness, label: string): FakeElement => {
  const found = h.root.descendants().find((e) => e.getAttribute("aria-label") === label);
  if (found === undefined) throw new Error("no pane " + label);
  return found;
};
export const items = (p: FakeElement): FakeElement[] =>
  p.descendants().filter((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("item"));
export const urls = (h: Harness, since = 0): string[] => h.calls.slice(since).map((c) => c.method + " " + c.url);
export const reads = (h: Harness, since = 0): string[] => urls(h, since).filter((u) => !u.includes("/events"));
export const badges = (h: Harness): string[] =>
  pane(h, "Channels")
    .descendants()
    .filter((e) => e.getAttribute("class") === "badge")
    .map((e) => e.textContent);
export const messages = (h: Harness): FakeElement[] => pane(h, "Conversation").descendants().filter((e) => e.getAttribute("class") === "message");
export const pill = (h: Harness): string => h.root.descendants().find((e) => e.getAttribute("class") === "live-status")?.textContent ?? "";

/** Lets the coalescing window pass and the reloads it starts finish. */
export async function burstEnds(h: Harness): Promise<void> {
  await h.settle();
  h.timers.advance(COALESCE_MS);
  await h.settle();
}

/** THREAD with `n` more replies. */
export function longer(n: number): Thread {
  const extra = Array.from({ length: n }, (_, i) => message({ id: mid(100 + i), author: "agent-c", text: `new ${i + 1}`, seq: 20 + i }));
  return { ...THREAD, replies: [...THREAD.replies, ...extra] };
}

/** Gives the conversation pane a scroll position: 50 px per message, a 100 px window. */
export function scrollable(h: Harness, top: "bottom" | number) {
  const el = pane(h, "Conversation") as FakeElement & { scrollTop: number; scrollHeight: number; clientHeight: number };
  Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => 50 * messages(h).length });
  el.clientHeight = 100;
  el.scrollTop = top === "bottom" ? el.scrollHeight - 100 : top;
  return el;
}

export async function openThread(h: Harness): Promise<void> {
  items(pane(h, "Threads"))[0]!.click();
  await h.settle();
}

