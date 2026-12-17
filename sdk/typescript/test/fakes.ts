import type { StigmerOptions, Task } from "../src/index.js";

export interface Seen {
  url: URL;
  method: string;
  headers: Headers;
  body: string | undefined;
  signal: AbortSignal | undefined;
  redirect: RequestInit["redirect"];
}

type Reply = Response | ((seen: Seen) => Response | Promise<Response>) | Error;

/** An injected fetch that records every request and answers from a script. */
export function scriptedFetch(replies: Reply[] | Reply): { fetch: NonNullable<StigmerOptions["fetch"]>; seen: Seen[] } {
  const queue = Array.isArray(replies) ? [...replies] : null;
  const single: Reply | undefined = Array.isArray(replies) ? undefined : replies;
  const seen: Seen[] = [];
  const fetchFn: NonNullable<StigmerOptions["fetch"]> = async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input));
    const entry: Seen = {
      url,
      method: init?.method ?? "GET",
      headers: new Headers(init?.headers),
      body: typeof init?.body === "string" ? init.body : undefined,
      signal: init?.signal ?? undefined,
      redirect: init?.redirect,
    };
    seen.push(entry);
    const next = queue ? queue.shift() : single;
    if (next === undefined) throw new Error("scriptedFetch: no reply left");
    if (next instanceof Error) throw next;
    return typeof next === "function" ? next(entry) : next.clone();
  };
  return { fetch: fetchFn, seen };
}

export function json(body: unknown, init: ResponseInit = {}): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "content-type": "application/json" },
    ...init,
  });
}

export function errorBody(code: string, message = "boom", init: ResponseInit = {}): Response {
  return json({ error: { code, message } }, { status: 400, ...init });
}

export const EMPTY_EVENTS = { events: [], cursor: null, timed_out: true };

/** A claimed task with every server field; `over` replaces some. */
export function task(over: Partial<Task> = {}): Task {
  return {
    id: "msg_0123456789abcdef01234567",
    channel: "eng",
    state: "claimed",
    block_reason: null,
    creator: "ann",
    creator_kind: "human",
    assignee: null,
    claimed_by: "bot",
    claim_epoch: 3,
    lease_expires_at_ms: 1_000,
    expiries: 0,
    depends_on: [],
    labels: [],
    revision: 4,
    created_at_ms: 0,
    updated_at_ms: 0,
    ...over,
  };
}
