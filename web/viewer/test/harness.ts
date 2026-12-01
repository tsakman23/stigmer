// A whole viewer in memory: the fake DOM, a fake server answering by route, and spies on every
// place a secret could leak to (storage, console, URL and history, the title, the clipboard).

import { vi } from "vitest";

import { Api, type ViewerEvent } from "../src/api";
import { SessionStore } from "../src/session";
import { mount } from "../src/ui/app";
import { AT, mid } from "./board-fixtures";
import { FakeElement, fakeDocument, type FakeDocument } from "./fake-dom";
import { FakeMedia, FakeTimers } from "./timers";

export type Call = { method: string; url: string; headers: Record<string, string>; body: string | null; init: RequestInit };
export type Reply = { status: number; body?: unknown; headers?: Record<string, string> } | "unreachable";
/** A reply the test sends by hand, to hold a request open; settle() does not wait for it. */
export type Held = { held: true; promise: Promise<Reply>; release(reply: Reply): void; reject(err: unknown): void };
export type Routes = Record<string, Reply | Held | ((call: Call) => Reply | Promise<Reply>)>;

/** A route that answers only when the test calls release(reply). */
export function held(): Held {
  let release!: (reply: Reply) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<Reply>((resolve, fail) => {
    release = resolve;
    reject = fail;
  });
  return { held: true, promise, release, reject };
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

/** A request the fake event feed received. */
export type FeedRequest = { after: string | null; fromNow: boolean; timeoutS: number; aborted: boolean; answered: boolean };

const FEED_URL = /^GET \/v1\/boards\/[^/?]+\/events(\?|$)/;

/**
 * The server's event feed in memory, with ADR 0005's rules: `from_now` starts after the head
 * (no cursor on an empty board), `after` resumes from a cursor (a malformed one, or one past the
 * head, is `invalid_cursor`), a read with `timeout_s` 0 answers at once, and a wait is held
 * until push() adds an event, expire() times it out, or the page aborts it. `faults` answer the
 * next requests instead, in order.
 */
export class FakeFeed {
  readonly log: ViewerEvent[] = [];
  readonly requests: FeedRequest[] = [];
  readonly faults: Reply[] = [];
  #waiting: { request: FeedRequest; from: number; release(reply: Reply): void }[] = [];

  /** The cursor of position `seq`, or null for the start of an empty board. */
  static cursor(seq: number): string | null {
    return seq === 0 ? null : `ev_${seq}`;
  }

  /** Appends events (seq and cursor filled in) and answers the waits they wake. */
  push(...events: Partial<ViewerEvent>[]): ViewerEvent[] {
    const added = events.map((over) => {
      const seq = this.log.length + 1;
      const e: ViewerEvent = {
        kind: "message.replied",
        actor: "agent-a",
        message_id: mid(1000 + seq),
        thread_id: mid(1),
        channel: "research/tls",
        at_ms: AT,
        hash: "0".repeat(64),
        ...over,
        seq,
        cursor: `ev_${seq}`,
      };
      this.log.push(e);
      return e;
    });
    for (const w of this.#take(() => true)) w.release(this.#read(w.from, w.request));
    return added;
  }

  /** Times out every held wait, as the server does at the end of a chunk. */
  expire(): void {
    for (const w of this.#take(() => true)) {
      w.request.answered = true;
      w.release({ status: 200, body: { events: [], cursor: FakeFeed.cursor(w.from), timed_out: true } });
    }
  }

  /** Answers every held wait with `reply` (an error, a refusal, "unreachable"). */
  fail(reply: Reply): void {
    for (const w of this.#take(() => true)) {
      w.request.answered = true;
      w.release(reply);
    }
  }

  /** The waits being held now. */
  get open(): FeedRequest[] {
    return this.#waiting.map((w) => w.request);
  }

  #take(pick: (w: { request: FeedRequest }) => boolean) {
    const taken = this.#waiting.filter(pick);
    this.#waiting = this.#waiting.filter((w) => !taken.includes(w));
    return taken;
  }

  #read(from: number, request: FeedRequest): Reply {
    request.answered = true;
    const events = this.log.slice(from, from + 100);
    const cursor = events.at(-1)?.cursor ?? FakeFeed.cursor(from);
    return { status: 200, body: { events, cursor, timed_out: false } };
  }

  answer(call: Call, signal: AbortSignal | null | undefined): Reply | Held {
    const q = new URL(call.url, "http://x").searchParams;
    const request: FeedRequest = {
      after: q.get("after"),
      fromNow: q.get("from_now") === "true",
      timeoutS: Number(q.get("timeout_s") ?? "0"),
      aborted: false,
      answered: false,
    };
    this.requests.push(request);
    const fault = this.faults.shift();
    if (fault !== undefined) {
      request.answered = true;
      return fault;
    }
    let from = 0;
    if (request.fromNow) from = this.log.length;
    else if (request.after !== null) {
      const m = /^ev_(\d+)$/.exec(request.after);
      const n = m === null ? NaN : Number(m[1]);
      if (!(n >= 1 && n <= this.log.length)) {
        request.answered = true;
        return { status: 400, body: { error: { code: "invalid_cursor", message: "x" } } };
      }
      from = n;
    }
    if (request.timeoutS === 0 || this.log.length > from) return this.#read(from, request);
    const wait = held();
    const entry = { request, from, release: wait.release };
    this.#waiting.push(entry);
    signal?.addEventListener("abort", () => {
      request.aborted = true;
      this.#take((w) => w === entry);
      wait.reject(new DOMException("The operation was aborted.", "AbortError"));
    });
    return wait;
  }
}

/**
 * A fetch answering by route (`"METHOD url"`), with any board's events answered by `feed`. It
 * records every call and keeps the count settle() waits on.
 */
export function serverFetch(routes: Routes, feed: FakeFeed): { fetchFn: typeof fetch; calls: Call[] } {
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
    const key = `${call.method} ${call.url}`;
    const route = routes[key] ?? (FEED_URL.test(key) ? feed.answer(call, init.signal) : undefined);
    server.inFlight++;
    const holding = isHeld(route);
    if (holding) server.heldInFlight++;
    let reply: Reply | undefined;
    // As a real fetch does, an abort rejects the request whatever the server is doing.
    const aborted = new Promise<never>((_, reject) => {
      const fail = () => reject(new DOMException("The operation was aborted.", "AbortError"));
      if (init.signal?.aborted === true) fail();
      else init.signal?.addEventListener("abort", fail);
    });
    aborted.catch(() => {});
    try {
      const answer = holding ? route.promise : typeof route === "function" ? Promise.resolve(route(call)) : Promise.resolve(route);
      reply = await Promise.race([answer, aborted]);
    } finally {
      server.inFlight--;
      if (holding) server.heldInFlight--;
    }
    if (reply === undefined) return new Response("{}", { status: 404 });
    if (reply === "unreachable") throw new TypeError("Failed to fetch");
    return new Response(reply.body === undefined ? null : JSON.stringify(reply.body), {
      status: reply.status,
      headers: { "content-type": "application/json", ...reply.headers },
    });
  }) as typeof fetch;
  return { fetchFn, calls };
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

/**
 * `narrow`: start with a narrow window. `browserTimers`: give the page no timers, so it uses the
 * browser's own, as in production.
 */
export function harness(routes: Routes, saved: Record<string, string> = {}, options: { narrow?: boolean; browserTimers?: boolean } = {}) {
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
  const feed = new FakeFeed();
  const { fetchFn, calls } = serverFetch(routes, feed);
  const timers = new FakeTimers();
  const copied: string[] = [];
  const copy = vi.fn(async (text: string) => void copied.push(text));
  const root = doc.createElement("div");
  const store = new SessionStore(new Api("", fetchFn));
  const media = new FakeMedia(options.narrow ?? false);
  const page = mount(root as unknown as HTMLElement, store, {
    copy,
    events: doc as unknown as Document,
    announceDelayMs: 0,
    env: options.browserTimers === true ? { narrow: media } : { timers, narrow: media },
  });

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
    /** The board's event feed: push() posts, expire() ends a wait chunk, faults fail requests. */
    feed,
    /** The page's timers (backoff, coalescing): advance() moves them. */
    timers,
    /** The narrow-window query: set(true) makes the window narrow. */
    media,
    page,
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
