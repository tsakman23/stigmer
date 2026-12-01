// The server's limits on a post, as the viewer checks them before sending (crates/stigmer-core:
// MAX_MESSAGE_CHARS and MAX_IDEMPOTENCY_KEY_CHARS in message.rs, MAX_LABELS and the label rules in
// labels.rs, ChannelPath and MAX_CHANNEL_SEGMENTS in ids.rs). The server checks them again; these
// only let the page say what is wrong before a request is made.

export const LIMITS = {
  /** Message text, in Unicode scalar values (code points), not UTF-16 units or bytes. */
  textChars: 10_000,
  labels: 32,
  labelKeyChars: 64,
  labelValueChars: 256,
  channelChars: 128,
  channelSegments: 8,
  idempotencyKeyChars: 128,
} as const;

/** The counter shows from this many characters (90% of the limit). */
export const COUNTER_FROM = (LIMITS.textChars * 9) / 10;

/**
 * One or more of [a-z0-9._-]: the server's is_slug_char rule (crates/stigmer-core/src/ids.rs),
 * for names, label keys and channel segments.
 */
export const SLUG = /^[a-z0-9._-]+$/;

/** The characters of an idempotency key: [A-Za-z0-9._:-]. */
export const KEY_CHARS = /^[A-Za-z0-9._:-]+$/;

/** How many Unicode scalar values `s` holds, as the server counts (an emoji is one). */
export function charCount(s: string): number {
  let count = 0;
  for (let i = 0; i < s.length; i++) {
    const unit = s.charCodeAt(i);
    // A surrogate pair is one code point; a lone surrogate counts as one, as iterating does.
    if (unit >= 0xd800 && unit <= 0xdbff && i + 1 < s.length) {
      const next = s.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) i++;
    }
    count++;
  }
  return count;
}
