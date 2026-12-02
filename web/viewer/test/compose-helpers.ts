// Helpers the composer tests share: a board with a post endpoint that keeps idempotency keys as
// the server does, typing that fires input events, and finding the composer's parts.

import type { Label, Message, Posted } from "../src/api";
import { LOCAL_NAME_KEY } from "../src/local-name";
import { AT, boardRoutes, message, mid, ok } from "./board-fixtures";
import { WHOAMI_LOCAL } from "./fixtures";
import { harness, type Call, type Harness, type Reply, type Routes } from "./harness";
import { items, pane } from "./live-helpers";

export const POST_URL = "POST /v1/boards/main/messages";
export const BOARD_URL = "GET /v1/boards/main";
export const KEY_FORMAT = /^[A-Za-z0-9._:-]{1,128}$/;

type Body = { channel?: string; thread?: string; text: string; labels: Label[] };

/**
 * The server's post endpoint in memory: a new key makes a message (201), the same key with the
 * same request replays it (200), the same key with another request is a 409. `next` answers the
 * next requests instead, in order (a fault, "unreachable", a held reply).
 */
export class FakePosts {
  readonly requests: Call[] = [];
  readonly made: Message[] = [];
  readonly next: (Reply | Promise<Reply>)[] = [];
  readonly #byKey = new Map<string, { body: string; posted: Posted }>();
  /** The author the server records (the session's principal or X-Stigmer-As). */
  author = "alice";
  /** How many of the next answers are lost after the server has done the work (the post stands). */
  lose = 0;

  constructor(private seq = 40) {}

  route = async (call: Call): Promise<Reply> => {
    this.requests.push(call);
    const fault = this.next.shift();
    if (fault !== undefined) return fault;
    const reply = this.#answer(call);
    if (this.lose > 0) {
      this.lose--;
      return "unreachable";
    }
    return reply;
  };

  #answer(call: Call): Reply {
    const key = call.headers["idempotency-key"] ?? "";
    const seen = this.#byKey.get(key);
    if (seen !== undefined) {
      if (seen.body !== call.body) return { status: 409, body: { error: { code: "conflict", message: "conflict: idempotency key reused with a different request" } } };
      return { status: 200, body: { ...seen.posted, replayed: true } };
    }
    const body = JSON.parse(call.body ?? "{}") as Body;
    const seq = ++this.seq;
    const id = mid(500 + seq);
    const author = call.headers["x-stigmer-as"] ?? this.author;
    const m = message({
      id,
      thread_id: body.thread ?? id,
      channel: body.channel ?? "research/tls",
      author,
      author_kind: call.headers["x-stigmer-as"] === undefined ? "human" : undefined,
      text: body.text,
      labels: body.labels,
      seq,
      at_ms: AT + seq,
    });
    if (m.author_kind === undefined) delete m.author_kind;
    this.made.push(m);
    const event = {
      seq,
      cursor: `ev_${seq}`,
      kind: body.thread === undefined ? "message.posted" : "message.replied",
      actor: author,
      message_id: id,
      thread_id: m.thread_id,
      channel: m.channel,
      at_ms: m.at_ms,
      hash: "0".repeat(64),
    };
    const posted: Posted = { message: m, event, replayed: false };
    this.#byKey.set(key, { body: call.body ?? "", posted });
    return { status: 201, body: posted };
  }

  /** The keys the requests carried, in order. */
  get keys(): string[] {
    return this.requests.map((c) => c.headers["idempotency-key"] ?? "");
  }

  /** The bodies the requests carried, parsed. */
  get bodies(): Body[] {
    return this.requests.map((c) => JSON.parse(c.body ?? "{}") as Body);
  }
}

/** A board (network mode, alice) with a post endpoint, not archived. */
export function composeRoutes(posts: FakePosts, extra: Routes = {}): Routes {
  return boardRoutes({ [BOARD_URL]: ok({ id: "main", archived: false, created_at_ms: AT }), [POST_URL]: posts.route, ...extra });
}

/** The same board in local mode, with the saved name `name`. */
export function localRoutes(posts: FakePosts, extra: Routes = {}): Routes {
  const routes = composeRoutes(posts, { "GET /v1/whoami": ok(WHOAMI_LOCAL), ...extra });
  delete routes["GET /v1/session"];
  return routes;
}

export const savedName = (name: string): Record<string, string> => ({ [LOCAL_NAME_KEY]: name });

/** Opens the board and the first thread of the first channel. */
export async function openFirstThread(routes: Routes, saved: Record<string, string> = {}, options: { narrow?: boolean } = {}): Promise<Harness> {
  const h = harness(routes, saved, options);
  await h.load();
  items(pane(h, "Threads"))[0]!.click();
  await h.settle();
  return h;
}

/** Types `text` into the control with `id` as a person would: the value, then an input event. */
export function fill(h: Harness, id: string, text: string): void {
  const el = h.root.byId(id);
  el.value = text;
  el.dispatch("input");
}

/** Presses Enter in `id`, with modifiers. */
export async function press(h: Harness, id: string, mods: { ctrlKey?: boolean; metaKey?: boolean } = {}): Promise<boolean> {
  const e = h.root.byId(id).dispatch("keydown", { key: "Enter", ...mods });
  await h.settle();
  return e.defaultPrevented;
}

export const composer = (h: Harness) => {
  const found = h.root.descendants().find((e) => (e.getAttribute("class") ?? "") === "composer");
  if (found === undefined) throw new Error("no composer");
  return found;
};

/** The composer's alert line. */
export const composerAlert = (h: Harness): string =>
  composer(h)
    .descendants()
    .filter((e) => e.getAttribute("role") === "alert")
    .map((e) => e.textContent)
    .join("");

/** The composer's polite status line. */
export const composerStatus = (h: Harness): string =>
  composer(h)
    .descendants()
    .filter((e) => e.getAttribute("role") === "status")
    .map((e) => e.textContent)
    .join("");

/** The label chips' texts. */
export const chipTexts = (h: Harness): string[] =>
  composer(h)
    .descendants()
    .filter((e) => e.getAttribute("class") === "chip-text")
    .map((e) => e.textContent);

/** The Labels button, whatever count it shows. */
export const labelsButton = (h: Harness) => {
  const found = composer(h)
    .descendants()
    .find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("labels-toggle"));
  if (found === undefined) throw new Error("no Labels button");
  return found;
};

/** Opens the labels popover (as a click on the Labels button) unless it is open already. */
export function openLabels(h: Harness): void {
  const toggle = labelsButton(h);
  if (toggle.getAttribute("aria-expanded") !== "true") toggle.click();
}

/** The Send button, whatever it reads now. */
export const sendButton = (h: Harness) => {
  const found = composer(h)
    .descendants()
    .find((e) => e.tagName === "button" && (e.getAttribute("class") ?? "").includes("primary"));
  if (found === undefined) throw new Error("no send button");
  return found;
};
