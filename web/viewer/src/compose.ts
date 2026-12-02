// What the composer checks and keeps, without the page: the rules a post must meet before it is
// sent, the drafts (in memory only), the idempotency key of each attempt and the plain words for
// a failed post.
//
// Drafts: one per target (a thread's replies, or the new thread), kept in this object for as
// long as the board is open, so switching threads keeps what was typed. They are never written
// to storage (message text may be sensitive; the source scan forbids storage outside
// local-name.ts) and are dropped with the board: on sign-out, or when the person changes.
//
// Idempotency (one key per attempt): a send reuses the draft's key when the request is exactly
// the one that key was made for, so retrying after no answer, a 5xx or a timeout can never post
// twice (the server replays the first post). Any change to the text, the labels, the channel or
// the target makes a new key, as does a success: the server refuses a key reused for a different
// request.

import { ApiError, BoardArchived, Forbidden, InvalidInput, Network, NotFound, RateLimited, TooLarge, Unauthorized } from "./api";
import type { Label, PostContent } from "./api";
import { KEY_CHARS, LIMITS, SLUG, charCount } from "./limits";
import { MESSAGES } from "./messages";
import { displayText } from "./text";

/** How long a post may go unanswered before the page gives up on it (ms). */
export const POST_TIMEOUT_MS = 30_000;

/** What one post sends: a reply in a thread, or the first message of a new thread in a channel. */
export type PostRequest = PostContent & ({ thread: string } | { channel: string });

/** Where a post goes: a reply in a thread, or a new thread (its channel is in the draft). */
export type Target = { kind: "reply"; thread: string } | { kind: "new" };

export const targetKey = (t: Target): string => (t.kind === "reply" ? `thread:${t.thread}` : "new");

export type Draft = {
  text: string;
  labels: Label[];
  /** What is typed in the label field and not yet added. */
  labelInput: string;
  /** The new thread's channel; unused for a reply. */
  channel: string;
  /** The key of the last attempt, and the request it was made for. */
  key: string | null;
  keyFor: string | null;
  /** Why the last send failed, shown whenever this target is open again; null after a new send. */
  error: string | null;
};

const emptyDraft = (): Draft => ({ text: "", labels: [], labelInput: "", channel: "", key: null, keyFor: null, error: null });

/** The drafts of one open board, by target, in memory only. */
export class Drafts {
  readonly #drafts = new Map<string, Draft>();

  /** The draft for `target`, made empty the first time. */
  get(target: Target): Draft {
    const key = targetKey(target);
    let draft = this.#drafts.get(key);
    if (draft === undefined) {
      draft = emptyDraft();
      this.#drafts.set(key, draft);
    }
    return draft;
  }

  /** Forgets the draft for `target` (after a success). */
  drop(target: Target): void {
    this.#drafts.delete(targetKey(target));
  }

  /** Forgets every draft. */
  clear(): void {
    this.#drafts.clear();
  }

  get size(): number {
    return this.#drafts.size;
  }
}

/** Makes a key: [A-Za-z0-9._:-], at most 128 characters (a UUID is 36). */
export type KeyMaker = () => string;

let lastResort = 0;

/**
 * A fresh idempotency key. crypto.randomUUID exists only in a secure context (HTTPS or
 * loopback) and in newer browsers; crypto.getRandomValues exists on any origin, and gives 32
 * lowercase hex characters. With no crypto at all, a counter, the time and Math.random still
 * make a key unique enough for one person's retries (the server scopes keys per author).
 */
export function randomKey(source: { crypto?: Partial<Crypto> | undefined } = globalThis): string {
  const crypto = source.crypto;
  if (typeof crypto?.randomUUID === "function") return crypto.randomUUID();
  if (typeof crypto?.getRandomValues === "function") {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  }
  lastResort++;
  return `k-${Date.now().toString(36)}-${lastResort.toString(36)}-${Math.random().toString(36).slice(2)}`;
}

/** The request a key stands for: the target and exactly what is sent. */
function requestOf(target: Target, draft: Draft): string {
  return JSON.stringify([targetKey(target), target.kind === "new" ? draft.channel : null, draft.text, draft.labels]);
}

/**
 * The key for sending `draft` to `target` now: the draft's key when it was made for this very
 * request, otherwise a new one, remembered in the draft.
 */
export function keyForSend(target: Target, draft: Draft, make: KeyMaker = randomKey): string {
  const request = requestOf(target, draft);
  if (draft.key !== null && draft.keyFor === request) return draft.key;
  const key = make();
  if (key.length < 1 || key.length > LIMITS.idempotencyKeyChars || !KEY_CHARS.test(key)) throw new Error("bad idempotency key");
  draft.key = key;
  draft.keyFor = request;
  return key;
}

/** Why the text cannot be sent, or null. Over the limit is shown by the counter. */
export function textProblem(text: string): string | null {
  if (text.trim() === "") return MESSAGES.textEmpty;
  if (text.includes("\0")) return MESSAGES.textNul;
  if (charCount(text) > LIMITS.textChars) return MESSAGES.counterOver(charCount(text));
  return null;
}

/** Why `raw` is not a channel path the server takes (ChannelPath in ids.rs), or null. */
export function channelProblem(raw: string): string | null {
  if (raw === "") return MESSAGES.channelEmpty;
  if (raw.length > LIMITS.channelChars) return MESSAGES.channelTooLong;
  const parts = raw.split("/");
  if (parts.some((p) => p === "")) return MESSAGES.channelEmptyPart;
  if (parts.some((p) => !SLUG.test(p))) return MESSAGES.channelChars;
  if (parts.length > LIMITS.channelSegments) return MESSAGES.channelTooDeep;
  return null;
}

/**
 * Reads `raw` ("key=value", split on the first =, each side trimmed) as a label to add to `labels`: the label, a
 * duplicate of one already there (ignored), or why it is refused, with the server's rules.
 */
export function parseLabel(raw: string, labels: readonly Label[]): { label: Label } | { duplicate: true } | { error: string } {
  const at = raw.indexOf("=");
  if (at < 0) return { error: MESSAGES.labelShape };
  // The key and the value are trimmed each on its own: " kind = bug " is kind=bug.
  const key = raw.slice(0, at).trim();
  const value = raw.slice(at + 1).trim();
  if (key.includes("\0") || value.includes("\0")) return { error: MESSAGES.labelNul };
  if (key === "" && value === "") return { error: MESSAGES.labelShape };
  if (key.length > LIMITS.labelKeyChars || !SLUG.test(key)) return { error: MESSAGES.labelKey };
  const n = charCount(value);
  if (n < 1 || n > LIMITS.labelValueChars) return { error: MESSAGES.labelValue };
  if (labels.some((l) => l.key === key && l.value === value)) return { duplicate: true };
  if (labels.length >= LIMITS.labels) return { error: MESSAGES.tooManyLabels };
  return { label: { key, value } };
}

/** What a failed post means for the person: the words, and whether the board turned out archived. */
export type PostFailure = { text: string; archived: boolean };

export function postFailure(err: unknown, target: Target): PostFailure {
  const say = (text: string): PostFailure => ({ text, archived: false });
  if (err instanceof BoardArchived) return { text: MESSAGES.archived, archived: true };
  if (err instanceof Network) return say(MESSAGES.postUnreachable);
  if (err instanceof Forbidden) return say(MESSAGES.postForbidden);
  if (err instanceof NotFound) return say(target.kind === "reply" ? MESSAGES.postThreadNotFound : MESSAGES.boardNotFound);
  if (err instanceof TooLarge) return say(MESSAGES.postTooLarge);
  if (err instanceof RateLimited) return say(MESSAGES.slowDown);
  if (err instanceof InvalidInput) return say(MESSAGES.postRefused(displayText(err.detail)));
  // The app is going back to sign-in; this is only seen if it has not.
  if (err instanceof Unauthorized) return say(MESSAGES.sessionEnded);
  if (err instanceof ApiError && err.status === 409) return say(MESSAGES.postKeyReused);
  if (err instanceof ApiError && err.status >= 500) return say(MESSAGES.postServerFailed);
  return say(MESSAGES.postNotUnderstood);
}

/** True when the key must not be used again: the server has refused it for a different request. */
export const keyRefused = (err: unknown): boolean => err instanceof ApiError && err.status === 409 && !(err instanceof BoardArchived);
