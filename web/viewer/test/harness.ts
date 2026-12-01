// A whole viewer in memory: the fake DOM, a fake server answering by route, and spies on every
// place a secret could leak to (storage, console, URL and history, the title, the clipboard).

import { vi } from "vitest";

import { Api } from "../src/api";
import { SessionStore } from "../src/session";
import { mount } from "../src/ui/app";
import { FakeElement, fakeDocument, type FakeDocument } from "./fake-dom";

export type Call = { method: string; url: string; headers: Record<string, string>; body: string | null; init: RequestInit };
export type Reply = { status: number; body?: unknown } | "unreachable";
/** A reply the test sends by hand, to hold a request open; settle() does not wait for it. */
export type Held = { held: true; promise: Promise<Reply>; release(reply: Reply): void };
export type Routes = Record<string, Reply | Held | ((call: Call) => Reply | Promise<Reply>)>;

/** A route that answers only when the test calls release(reply). */
export function held(): Held {
  let release!: (reply: Reply) => void;
  const promise = new Promise<Reply>((resolve) => (release = resolve));
  return { held: true, promise, release };
}

const isHeld = (route: unknown): route is Held => typeof route === "object" && route !== null && "held" in route;

export { CSRF, INVITE, JOINED, NEW_TOKEN, SESSION_ALICE, TOKEN, WHOAMI_ALICE, WHOAMI_LOCAL } from "./fixtures";

/** A recording key-value store standing in for localStorage or sessionStorage. */
export function fakeStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  const writes: [string, string][] = [];
  return {
    writes,
    data,
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => {
      writes.push([k, String(v)]);
      data.set(k, String(v));
    },
    removeItem: (k: string) => void data.delete(k),
    clear: () => data.clear(),
    key: () => null,
    get length() {
      return data.size;
    },
  };
}

export type Harness = ReturnType<typeof harness>;

/** What the fake server of the newest harness is doing, for settle(). */
const server = { calls: [] as Call[], inFlight: 0, heldInFlight: 0 };

const turn = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));
const quiet = (): boolean => server.inFlight === server.heldInFlight;

/**
 * Waits until the page has nothing left to do: no request in flight except held ones, and a
 * whole turn of the task queue (answers being parsed, the next request of a chain, a zero-delay
 * announcement) that starts nothing new. Fails instead of waiting forever.
 */
export const settle = async (): Promise<void> => {
  for (let i = 0; i < 200; i++) {
    const before = server.calls.length;
    await turn();
    if (quiet() && server.calls.length === before) {
      await turn();
      if (quiet() && server.calls.length === before) return;
    }
  }
  throw new Error("settle: the page was still busy after 200 turns");
};

export function harness(routes: Routes, saved: Record<string, string> = {}, options: { narrow?: boolean } = {}) {
  const doc: FakeDocument = fakeDocument();
  vi.stubGlobal("document", doc);
  const local = fakeStorage(saved);
  const session = fakeStorage();
  vi.stubGlobal("localStorage", local);
  vi.stubGlobal("sessionStorage", session);
  const location = { href: "http://127.0.0.1:7979/", hash: "", search: "", pathname: "/" };
  const history = { pushState: vi.fn(), replaceState: vi.fn(), length: 1 };
  vi.stubGlobal("location", location);
  vi.stubGlobal("history", history);
  const consoleCalls: unknown[][] = [];
  for (const method of ["log", "info", "warn", "error", "debug", "trace"] as const) {
    vi.spyOn(console, method).mockImplementation((...args: unknown[]) => void consoleCalls.push(args));
  }
  const calls: Call[] = [];
  server.calls = calls;
  server.inFlight = 0;
  server.heldInFlight = 0;
  const fetchFn = (async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const headers = { ...(init.headers as Record<string, string>) };
    const call: Call = {
      method: init.method ?? "GET",
      url: String(input),
      headers,
      body: typeof init.body === "string" ? init.body : null,
      init,
    };
    calls.push(call);
    const route = routes[`${call.method} ${call.url}`];
    server.inFlight++;
    const holding = isHeld(route);
    if (holding) server.heldInFlight++;
    let reply: Reply | undefined;
    try {
      reply = holding ? await route.promise : typeof route === "function" ? await route(call) : route;
    } finally {
      server.inFlight--;
      if (holding) server.heldInFlight--;
    }
    if (reply === undefined) return new Response("{}", { status: 404 });
    if (reply === "unreachable") throw new TypeError("Failed to fetch");
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), {
      status: reply.status,
      headers: { "content-type": "application/json" },
    });
  }) as typeof fetch;
  const copied: string[] = [];
  const copy = vi.fn(async (text: string) => void copied.push(text));
  const root = doc.createElement("div");
  const store = new SessionStore(new Api("", fetchFn));
  const narrow = options.narrow ?? false;
  mount(root as unknown as HTMLElement, store, { copy, events: doc as unknown as Document, announceDelayMs: 0, narrow: () => narrow });

  return {
    doc,
    root,
    store,
    calls,
    routes,
    local,
    session,
    location,
    history,
    consoleCalls,
    copy,
    copied,
    /** Loads the page and lets it settle. */
    async load() {
      await store.load();
      await settle();
    },
    /** Types `text` into the input with `id`. */
    type(id: string, text: string) {
      root.byId(id).value = text;
    },
    async click(label: string) {
      root.button(label).click();
      await settle();
    },
    async enter(id: string) {
      root.byId(id).dispatch("keydown", { key: "Enter" });
      await settle();
    },
    text(): string {
      return root.textContent;
    },
    settle,
  };
}

/**
 * Every place `secret` turned up outside a request body and `allowed` (an element allowed to
 * hold it in its value): any element ever made (text, attributes, value), any text node, the
 * title, storage, the console, a request URL or header, the location and the history.
 */
export function leaks(h: Harness, secret: string, allowed: FakeElement | null = null): string[] {
  const found: string[] = [];
  for (const el of h.doc.created) {
    for (const [name, value] of el.attributes) {
      if (value.includes(secret)) found.push(`attribute ${name} of <${el.tagName}>`);
    }
    if (el !== allowed && el.value.includes(secret)) found.push(`value of <${el.tagName} id=${el.id}>`);
    for (const text of el.texts()) if (text.data.includes(secret)) found.push(`text in <${el.tagName}>`);
  }
  for (const text of h.doc.texts) if (text.data.includes(secret)) found.push("a text node");
  if (h.doc.titles.some((t) => t.includes(secret))) found.push("the title");
  for (const [k, v] of [...h.local.writes, ...h.session.writes]) {
    if (k.includes(secret) || v.includes(secret)) found.push("storage");
  }
  if (JSON.stringify(h.consoleCalls.map((args) => args.map(String))).includes(secret)) found.push("the console");
  for (const call of h.calls) {
    if (call.url.includes(secret)) found.push("a request URL");
    if (JSON.stringify(call.headers).includes(secret)) found.push("a request header");
  }
  if (JSON.stringify(h.location).includes(secret)) found.push("the location");
  if (h.history.pushState.mock.calls.length > 0 || h.history.replaceState.mock.calls.length > 0) found.push("the history");
  return found;
}
