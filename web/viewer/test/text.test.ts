import { describe, expect, it } from "vitest";

import { displayText } from "../src/text";

/** The escape the CLI prints for code point cp. */
const esc = (cp: number): string => "\\u{" + cp.toString(16) + "}";

describe("displayText", () => {
  it("leaves ordinary text, emoji, CJK, tabs and newlines as they are", () => {
    for (const s of ["hello, world", "a\tb\nc", "🦀 crab", "日本語のテキスト", "café naïve", "<b>x</b> & \"q\"", "🇬🇧 👍🏽", ""]) {
      expect(displayText(s), s).toBe(s);
    }
  });

  it("turns CRLF into LF and shows a lone CR as an escape, like the CLI", () => {
    expect(displayText("a\r\nb\rc\n\r\n")).toBe("a\nb\\u{d}c\n\n");
    expect(displayText("\r\r\n")).toBe("\\u{d}\n");
  });

  it("shows C0 controls, DEL and C1 controls as escapes like the CLI: lowercase hex, no padding", () => {
    expect(displayText("\u{0}")).toBe("\\u{0}");
    expect(displayText("x\u{1b}[2Jy")).toBe("x\\u{1b}[2Jy");
    expect(displayText("\u{7}\u{8}\u{b}\u{c}\u{1f}")).toBe("\\u{7}\\u{8}\\u{b}\\u{c}\\u{1f}");
    expect(displayText("\u{7f}")).toBe("\\u{7f}");
    expect(displayText("\u{80}\u{85}\u{9b}\u{9f}")).toBe("\\u{80}\\u{85}\\u{9b}\\u{9f}");
  });

  it("shows bidi controls, zero-width and other format characters as escapes", () => {
    expect(displayText("abc\u{202E}def")).toBe("abc\\u{202e}def");
    expect(displayText("a\u{200B}b\u{200C}c\u{200D}d\u{2060}e\u{FEFF}")).toBe(
      "a\\u{200b}b\\u{200c}c\\u{200d}d\\u{2060}e\\u{feff}",
    );
    // An emoji sequence joined by U+200D shows the joiner, like the CLI.
    expect(displayText("👩\u{200D}💻")).toBe("👩\\u{200d}💻");
    // Every range the CLI's list names (crates/stigmer-cli/src/render.rs), at both ends.
    const cliFormat = [
      0xad, 0x600, 0x605, 0x61c, 0x6dd, 0x70f, 0x890, 0x891, 0x8e2, 0x180e, 0x200b, 0x200f, 0x202a,
      0x202e, 0x2060, 0x2064, 0x2066, 0x206f, 0xfeff, 0xfff9, 0xfffb, 0x110bd, 0x110cd, 0x13430,
      0x1343f, 0x1bca0, 0x1bca3, 0x1d173, 0x1d17a,
    ];
    for (const cp of cliFormat) {
      expect(displayText(String.fromCodePoint(cp)), cp.toString(16)).toBe(esc(cp));
    }
  });

  it("shows the whole tag block as escapes, assigned or not", () => {
    for (const cp of [0xe0000, 0xe0001, 0xe0002, 0xe001f, 0xe0020, 0xe0041, 0xe007f]) {
      expect(displayText(String.fromCodePoint(cp)), cp.toString(16)).toBe(esc(cp));
    }
    // Just past the block is left alone (a variation selector).
    expect(displayText("\u{E0100}")).toBe("\u{E0100}");
  });

  it("shows the line and paragraph separators as escapes", () => {
    expect(displayText("a\u{2028}b\u{2029}c")).toBe("a\\u{2028}b\\u{2029}c");
  });

  it("shows unpaired surrogates as escapes and keeps paired ones", () => {
    expect(displayText("a\u{D800}b")).toBe("a\\u{d800}b");
    expect(displayText("a\u{DFFF}b")).toBe("a\\u{dfff}b");
    expect(displayText("\u{D83E}\u{DD80}")).toBe("🦀");
  });

  it("leaves text that already reads like an escape alone: nothing is unescaped", () => {
    expect(displayText("\\u{202e}")).toBe("\\u{202e}");
  });

  it("keeps a 10,000-character unbroken line whole", () => {
    const long = "x".repeat(10_000);
    expect(displayText(long)).toBe(long);
  });
});
