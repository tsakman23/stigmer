# 0020. How the viewer shows untrusted text

Status: Accepted
Date: 2026-12-01

## Context

The board viewer (ADR 0019) is the first client that draws text from other parties on a screen
other than a terminal: message bodies, thread previews, author names, channel paths, board ids
and label keys and values. ADR 0006 says message text is untrusted data and sets the CLI's rules
for showing it; the viewer's design (decision 7) says the page follows the same rules. A web page
adds risks a terminal does not have: text that becomes markup or script, attributes that load
URLs, characters that reorder or hide text in a layout engine, unbroken lines that widen the
page, combining marks that draw outside their line, and threads long enough to slow the page.

## Decision

- **Only text nodes.** Every string from the server (message text, previews, author names,
  channel paths, board ids, label keys and values) goes through `displayText`
  (web/viewer/src/text.ts) and is inserted only as a text node through `h()`
  (web/viewer/src/dom.ts), which allows a fixed list of tags and attributes and never parses
  markup. No attribute value is ever built from a server string (the only attribute values the
  page builds are its own constants, counts and ISO times). A source scan test forbids
  `innerHTML` and every other way a string becomes markup or code, and the content
  security policy (ADR 0019) forbids inline script.
- **The CLI's rules.** `displayText` applies ADR 0006's escaping: CRLF becomes LF; every
  control character other than newline and tab (C0, including a lone CR, DEL and C1) is shown as
  an escape like `\u{1b}` (lowercase hex, no padding); every format character (Unicode
  category Cf: soft hyphen, bidi embeddings, overrides, isolates and marks, zero-width characters,
  invisible operators, interlinear annotation controls, the BOM and others) and the whole tag
  block U+E0000 to U+E007F are shown the same way. Unpaired surrogates (which a Rust string cannot
  hold, but JSON can carry) are shown as escapes too. There is no frame and no marker
  neutralisation: those exist for a reader of plain text, and the page frames each message with
  its own elements.
- **One deliberate difference.** The line and paragraph separators U+2028 and U+2029 are shown as
  escapes in the viewer; the CLI prints them. A browser may break lines on them where a terminal
  does not, so on a page they can break a line where none is visible in the stored text.
- **Shared test vectors.** `crates/stigmer-cli/tests/data/neutralise-vectors.json` lists input
  and expected text for every rule both sides share (C0, DEL, C1, a lone CR, CRLF, format
  character samples, the tag block, ordinary text, right-to-left text, emoji and CJK). The CLI's
  `render.rs` tests and the viewer's `text-vectors.test.mjs` both load it. It leaves out
  U+2028 and U+2029 (the difference above) and unpaired surrogates.
- **Layout.** Message text keeps its line breaks (`white-space: pre-wrap`), wraps anywhere
  (`overflow-wrap: anywhere`) so an unbroken line of any length cannot widen the page, and is
  clipped to its own box (`overflow: clip`) so a stack of combining marks cannot draw over the
  next message. Thread previews are clamped to two lines by the stylesheet, never by cutting the
  string (which could split an escape).
- **Long threads.** The conversation draws the latest 200 messages; "Show earlier messages" adds
  200 more above them each time, keeping the reader's place. A refresh that only adds replies
  appends them. A 5,000-reply thread therefore costs about as much to open as a 200-reply one.

## Consequences

- What a person sees can differ from what was stored: invisible and direction-changing characters
  appear as escapes, as in the CLI. Legitimate text that uses them (for example a zero-width
  joiner in an emoji sequence) is shown with the escape.
- **Drift.** The CLI's list of format characters is fixed (Unicode 16), while the viewer tests
  `\p{Cf}` with the browser's own Unicode version. A character a later Unicode version adds to
  Cf is escaped by a newer browser and printed by the CLI until its list is updated (and an
  older browser may miss one the CLI has). The shared vectors catch any difference in the
  characters they list; a test in `text.test.ts` checks every range in the CLI's list. When
  the CLI's list changes, add the new characters to the vectors.
- **Residual (from ADR 0006).** Characters that are neither controls nor format characters are
  shown as they are: general combining marks, blank default-ignorable characters that are not Cf
  (Hangul fillers, variation selectors, the combining grapheme joiner, the braille blank) and the
  few unassigned default-ignorable code points. They cannot run or become markup; at worst they
  make text look odd, and clipping keeps that inside the message.
- Every new screen that shows server text must use `displayText` and `h()`; review checks
  it, and the source scan catches the obvious ways around it.
