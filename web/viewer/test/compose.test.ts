// The composer's rules without the page: limits as the server counts them, labels, channels,
// the idempotency key of each attempt and the words for each failure.

import { describe, expect, it } from "vitest";

import { ApiError, BadRequest, BoardArchived, Conflict, Forbidden, InvalidInput, Network, NotFound, RateLimited, TooLarge } from "../src/api";
import { Drafts, channelProblem, keyForSend, keyRefused, parseLabel, postFailure, randomKey, textProblem, type Target } from "../src/compose";
import { LIMITS, charCount } from "../src/limits";
import { MESSAGES } from "../src/messages";
import { KEY_FORMAT } from "./compose-helpers";

const REPLY: Target = { kind: "reply", thread: "msg_1" };

describe("limits", () => {
  it("counts Unicode scalar values as the server does: an emoji is one", () => {
    expect(charCount("🙂".repeat(9_999))).toBe(9_999);
    expect(textProblem("🙂".repeat(9_999))).toBeNull();
    expect(textProblem("🙂".repeat(10_000))).toBeNull();
    expect(textProblem("🙂".repeat(10_001))).toBe(MESSAGES.counterOver(10_001));
    expect(textProblem("a".repeat(10_001))).toBe("1 character over the limit of 10,000. Shorten the message to send it.");
    // A lone surrogate counts as one, as iterating a string does.
    expect(charCount("a\u{d800}b")).toBe(3);
  });

  it("refuses empty text and a NUL character", () => {
    expect(textProblem("")).toBe(MESSAGES.textEmpty);
    expect(textProblem("  \n ")).toBe(MESSAGES.textEmpty);
    expect(textProblem("a\0b")).toBe(MESSAGES.textNul);
    expect(textProblem("fine")).toBeNull();
  });
});

describe("labels", () => {
  it("reads key=value, split on the first =", () => {
    expect(parseLabel("kind=bug", [])).toEqual({ label: { key: "kind", value: "bug" } });
    expect(parseLabel("a=b=c", [])).toEqual({ label: { key: "a", value: "b=c" } });
    expect(parseLabel("k=" + "🙂".repeat(256), [])).toMatchObject({ label: { key: "k" } });
    expect(parseLabel("k".repeat(64) + "=v", [])).toMatchObject({ label: { value: "v" } });
  });

  it("trims the key and the value each on its own, and refuses an empty part", () => {
    expect(parseLabel("k= v ", [])).toEqual({ label: { key: "k", value: "v" } });
    expect(parseLabel(" kind = a b ", [])).toEqual({ label: { key: "kind", value: "a b" } });
    expect(parseLabel("k=  ", [])).toEqual({ error: MESSAGES.labelValue });
    expect(parseLabel("  =v", [])).toEqual({ error: MESSAGES.labelKey });
  });

  it("refuses what the server refuses, in plain words", () => {
    expect(parseLabel("novalue", [])).toEqual({ error: MESSAGES.labelShape });
    expect(parseLabel("=", [])).toEqual({ error: MESSAGES.labelShape });
    for (const bad of ["=v", "Kind=v", "k k=v", "k".repeat(65) + "=v", "é=v"]) expect(parseLabel(bad, []), bad).toEqual({ error: MESSAGES.labelKey });
    for (const bad of ["k=", "k=" + "x".repeat(257)]) expect(parseLabel(bad, []), bad).toEqual({ error: MESSAGES.labelValue });
    expect(parseLabel("k=a\0b", [])).toEqual({ error: MESSAGES.labelNul });
  });

  it("ignores a duplicate and caps a message at 32 labels", () => {
    const full = Array.from({ length: LIMITS.labels }, (_, i) => ({ key: `k${i}`, value: "v" }));
    expect(parseLabel("k3=v", full)).toEqual({ duplicate: true });
    expect(parseLabel("k99=v", full)).toEqual({ error: MESSAGES.tooManyLabels });
    expect(parseLabel("k3=w", full.slice(0, 31))).toEqual({ label: { key: "k3", value: "w" } });
  });
});

describe("channels", () => {
  it("follows ChannelPath: up to 8 segments of [a-z0-9._-], at most 128 characters", () => {
    for (const good of ["a", "eng/ops", "a/b/c.d_e-f/0", "a/b/c/d/e/f/g/h", "a".repeat(128)]) expect(channelProblem(good), good).toBeNull();
    expect(channelProblem("")).toBe(MESSAGES.channelEmpty);
    expect(channelProblem("a".repeat(129))).toBe(MESSAGES.channelTooLong);
    expect(channelProblem("a/b/c/d/e/f/g/h/i")).toBe(MESSAGES.channelTooDeep);
    for (const bad of ["/a", "a/", "a//b"]) expect(channelProblem(bad), bad).toBe(MESSAGES.channelEmptyPart);
    for (const bad of ["Eng", "a b", "a/B", "<b>x</b>"]) expect(channelProblem(bad), bad).toBe(MESSAGES.channelChars);
  });
});

describe("idempotency keys", () => {
  it("makes keys of the server's format", () => {
    for (let i = 0; i < 20; i++) expect(randomKey()).toMatch(KEY_FORMAT);
  });

  it("reuses the key for the identical request and makes a new one for any change", () => {
    let n = 0;
    const make = () => `key-${++n}`;
    const drafts = new Drafts();
    const d = drafts.get(REPLY);
    d.text = "hello";
    expect(keyForSend(REPLY, d, make)).toBe("key-1");
    expect(keyForSend(REPLY, d, make)).toBe("key-1");
    d.text = "hello!";
    expect(keyForSend(REPLY, d, make)).toBe("key-2");
    d.labels = [{ key: "k", value: "v" }];
    expect(keyForSend(REPLY, d, make)).toBe("key-3");
    expect(keyForSend({ kind: "reply", thread: "msg_2" }, d, make)).toBe("key-4");
    const fresh = drafts.get({ kind: "new" });
    fresh.text = "hello!";
    fresh.channel = "a";
    expect(keyForSend({ kind: "new" }, fresh, make)).toBe("key-5");
    fresh.channel = "b";
    expect(keyForSend({ kind: "new" }, fresh, make)).toBe("key-6");
  });

  it("refuses a key maker that breaks the server's format", () => {
    const d = new Drafts().get(REPLY);
    expect(() => keyForSend(REPLY, d, () => "has space")).toThrow();
    expect(() => keyForSend(REPLY, d, () => "k".repeat(129))).toThrow();
  });

  it("keeps drafts per target and forgets them on clear", () => {
    const drafts = new Drafts();
    drafts.get(REPLY).text = "one";
    drafts.get({ kind: "new" }).text = "two";
    expect(drafts.get(REPLY).text).toBe("one");
    expect(drafts.get({ kind: "reply", thread: "msg_2" }).text).toBe("");
    drafts.drop(REPLY);
    expect(drafts.get(REPLY).text).toBe("");
    drafts.clear();
    expect(drafts.size).toBe(0);
  });
});

describe("failures", () => {
  it("says each failure plainly", () => {
    const say = (err: unknown, t: Target = REPLY) => postFailure(err, t).text;
    expect(say(new Network())).toBe("Could not reach the server. Your message was not lost: try again.");
    expect(say(new Forbidden())).toBe("You do not have permission to post here.");
    expect(say(new NotFound())).toBe("This thread was not found.");
    expect(say(new NotFound(), { kind: "new" })).toBe(MESSAGES.boardNotFound);
    expect(say(new TooLarge())).toBe("The message is too large. A message holds at most 10,000 characters and 32 labels.");
    expect(say(new RateLimited(3))).toBe("Too many requests. Wait a moment and try again.");
    expect(say(new InvalidInput('invalid label: invalid key "X\u{202e}"'))).toBe('The server refused the message: invalid label: invalid key "X\\u{202e}"');
    expect(say(new Conflict())).toBe(MESSAGES.postKeyReused);
    expect(say(new ApiError("bad_response", 503))).toBe(MESSAGES.postServerFailed);
    expect(say(new BadRequest(400))).toBe(MESSAGES.postNotUnderstood);
    expect(postFailure(new BoardArchived(), REPLY)).toEqual({ text: "This board is archived. You can still read it.", archived: true });
  });

  it("drops the key only when the server refused it for another request", () => {
    expect(keyRefused(new Conflict())).toBe(true);
    for (const err of [new BoardArchived(), new Network(), new ApiError("bad_response", 500), new Forbidden()]) expect(keyRefused(err)).toBe(false);
  });
});
