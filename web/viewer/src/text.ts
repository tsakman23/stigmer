// Text from other parties made safe to look at (ADR 0006): the web counterpart of the CLI's
// neutraliser in crates/stigmer-cli/src/render.rs. Characters that print as nothing, move the
// cursor or reorder what is shown are replaced by a visible escape such as \u{202e}, in the
// CLI's format (lowercase hex, no padding), so a message cannot hide or disguise part of itself.
// Everything else is left exactly as it is. The result is still untrusted: it is only ever
// inserted as a text node (src/dom.ts), never as markup.
//
// Rules (ADR 0020), the CLI's: CRLF becomes LF. Shown as escapes: every control character other
// than newline and tab (C0, DEL, C1; so a lone CR shows as \u{d}), every format character
// (Unicode category Cf: bidi embeddings, overrides, isolates and marks, zero-width characters,
// the BOM and others), the whole tag block U+E0000 to U+E007F, and unpaired surrogates. One
// deliberate difference: the line and paragraph separators U+2028 and U+2029 are escaped too,
// because a browser may break lines on them where a terminal does not. The shared test vectors
// (crates/stigmer-cli/tests/data/neutralise-vectors.json) pin the rules both sides share.

const FORMAT = /^\p{Cf}$/u;

/** True when `ch` (one code point, or an unpaired surrogate) is shown as an escape. */
export function isEscaped(ch: string): boolean {
  return needsEscape(ch, ch.codePointAt(0) ?? 0);
}

function needsEscape(ch: string, cp: number): boolean {
  if (cp === 0x0a || cp === 0x09) return false;
  if (cp < 0x20 || (cp >= 0x7f && cp <= 0x9f)) return true;
  if (cp === 0x2028 || cp === 0x2029) return true;
  if (cp >= 0xd800 && cp <= 0xdfff) return true;
  if (cp >= 0xe0000 && cp <= 0xe007f) return true;
  return FORMAT.test(ch);
}

/** `raw` with CRLF made LF and invisible or reordering characters shown as escapes. */
export function displayText(raw: string): string {
  const text = raw.replace(/\r\n/g, "\n");
  const out: string[] = [];
  // Iterating a string yields whole code points, and an unpaired surrogate on its own.
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    out.push(needsEscape(ch, cp) ? "\\u{" + cp.toString(16) + "}" : ch);
  }
  return out.join("");
}
