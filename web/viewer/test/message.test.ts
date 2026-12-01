// Message rendering: everything from the server is shown as inert text, invisible characters
// are made visible, and the author's kind is shown by shape and by a text tag.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Message } from "../src/api";
import { conversationView } from "../src/ui/conversation";
import { messageItem } from "../src/ui/message";
import { threadList } from "../src/ui/threads";
import { h } from "../src/dom";
import { channelList } from "../src/ui/channels";
import { AT, message, summary } from "./board-fixtures";
import { FakeElement, FakeText, fakeDocument, type FakeDocument } from "./fake-dom";

let doc: FakeDocument;
beforeEach(() => {
  doc = fakeDocument();
  vi.stubGlobal("document", doc);
});
afterEach(() => vi.unstubAllGlobals());

const render = (m: Message): FakeElement => messageItem(m) as unknown as FakeElement;
const byClass = (el: FakeElement, cls: string): FakeElement[] =>
  [el, ...el.descendants()].filter((e) => (e.getAttribute("class") ?? "").split(" ").includes(cls));
const one = (el: FakeElement, cls: string): FakeElement => {
  const found = byClass(el, cls);
  expect(found, cls).toHaveLength(1);
  return found[0]!;
};

const HOSTILE = '<script>window.__pwned=1</script><img src=x onerror="window.__pwned=1"><a href="javascript:alert(1)">x</a>';

describe("a message", () => {
  it("renders markup and script text as that literal text, making no other element", () => {
    const plainCount = (() => {
      const before = doc.created.length;
      render(message({ text: "hello" }));
      return doc.created.length - before;
    })();
    const before = doc.created.length;
    const el = render(message({ text: HOSTILE }));
    const made = doc.created.slice(before);
    expect(made).toHaveLength(plainCount);
    const tags = new Set(made.map((e) => e.tagName));
    for (const tag of tags) expect(["li", "div", "span", "p"], tag).toContain(tag);
    expect(one(el, "message-text").textContent).toBe(HOSTILE);
    // No attribute anywhere holds any of it.
    for (const e of made) for (const v of e.attributes.values()) expect(v).not.toMatch(/script|onerror|javascript/);
  });

  it("shows bidi overrides and zero-width characters as escapes", () => {
    const el = render(message({ text: "pay \u{202E}0001\u{202C} now\u{200B}!\u{FEFF}" }));
    expect(one(el, "message-text").textContent).toBe("pay \\u{202e}0001\\u{202c} now\\u{200b}!\\u{feff}");
  });

  it("shows control characters as escapes and keeps newlines", () => {
    const el = render(message({ text: "a\u{1b}[31mred\r\nb\u{7}" }));
    expect(one(el, "message-text").textContent).toBe("a\\u{1b}[31mred\nb\\u{7}");
  });

  it("puts a 10,000-character unbroken line in one text node with the wrapping class", () => {
    const long = "A".repeat(10_000);
    const text = one(render(message({ text: long })), "message-text");
    expect(text.childNodes).toHaveLength(1);
    expect(text.childNodes[0]).toBeInstanceOf(FakeText);
    expect((text.childNodes[0] as FakeText).data).toBe(long);
  });

  it("tells people and agents apart by shape and by a text tag", () => {
    const cases = [
      ["human", "round"],
      ["agent", "square"],
      ["bridge", "square"],
    ] as const;
    for (const [kind, shape] of cases) {
      const el = render(message({ author_kind: kind }));
      const avatar = one(el, "avatar");
      expect(avatar.getAttribute("class"), kind).toContain(shape);
      expect(avatar.getAttribute("class"), kind).not.toContain(shape === "round" ? "square" : "round");
      expect(avatar.getAttribute("aria-hidden")).toBe("true");
      expect(one(el, "kind-tag").textContent).toBe(kind);
    }
  });

  it("shows a neutral round avatar and no tag when the server sends no kind (local mode)", () => {
    const { author_kind: _kind, ...local } = message({ author: "bob" });
    const el = render(local);
    const avatar = one(el, "avatar");
    expect(avatar.getAttribute("class")).toContain("round");
    expect(avatar.getAttribute("class")).toContain("neutral");
    expect(avatar.textContent).toBe("B");
    expect(byClass(el, "kind-tag")).toEqual([]);
    expect(el.textContent).not.toMatch(/human|agent|bridge/);
  });

  it("uses the first visible character of the name as the initial, or ? when it would be an escape", () => {
    expect(one(render(message({ author: "dana" })), "avatar").textContent).toBe("D");
    expect(one(render(message({ author: "\u{202E}eve" })), "avatar").textContent).toBe("?");
    expect(one(render(message({ author: "\u{1b}x" })), "avatar").textContent).toBe("?");
    expect(one(render(message({ author: "日本" })), "avatar").textContent).toBe("日");
  });

  it("shows the log position in the gutter", () => {
    const el = render(message({ seq: 4217 }));
    expect(one(one(el, "gutter"), "seq").textContent).toBe("#4217");
  });

  it("shows labels as key=value chips, markup inert", () => {
    const el = render(message({ labels: [{ key: "topic", value: "tls" }, { key: "x", value: "<b onclick=1>y</b>\u{202E}" }] }));
    expect(byClass(el, "chip").map((c) => c.textContent)).toEqual(["topic=tls", "x=<b onclick=1>y</b>\\u{202e}"]);
    expect(el.descendants().some((e) => e.tagName === "b")).toBe(false);
  });

  it("shows a server-supplied author name with markup as text", () => {
    const el = render(message({ author: "<b>x</b>" }));
    expect(one(el, "author").textContent).toBe("<b>x</b>");
    expect(el.descendants().some((e) => e.tagName === "b")).toBe(false);
  });

  it("passes the author name through the same safe text as the message", () => {
    // Names are validated by the server; the page does not rely on it.
    const el = render(message({ author: "eve\u{202E}lyn" }));
    expect(one(el, "author").textContent).toBe("eve\\u{202e}lyn");
  });

  it("shows the time in the viewer's locale with the full ISO time as its title", () => {
    const time = one(render(message({ at_ms: AT })), "time");
    expect(time.getAttribute("title")).toBe("2026-11-19T06:32:11.930Z");
    expect(time.textContent.length).toBeGreaterThan(0);
  });
});

describe("a conversation", () => {
  it("lists the root first, then the replies in order", () => {
    const scroller = h("div") as HTMLElement;
    const ol = conversationView(
      { root: message({ text: "root", seq: 2 }), replies: [message({ text: "one", seq: 5 }), message({ text: "two", seq: 8 })] },
      scroller,
      scroller,
    ).root as unknown as FakeElement;
    expect(byClass(ol, "message-text").map((e) => e.textContent)).toEqual(["root", "one", "two"]);
    expect(byClass(ol, "seq").map((e) => e.textContent)).toEqual(["#2", "#5", "#8"]);
  });
});

describe("lists", () => {
  it("show a thread preview and a channel path through the same safe text", () => {
    const { list } = threadList(
      [summary(1, { root_text_preview: "<i>hi</i>\u{202E}\u{200B}", channel: "research/tls/x" })],
      "research/tls",
      null,
      () => {},
    );
    const el = list as unknown as FakeElement;
    expect(one(el, "preview").textContent).toBe("<i>hi</i>\\u{202e}\\u{200b}");
    // A thread from a channel below the selected one names it.
    expect(one(el, "path").textContent).toBe("research/tls/x");
    expect(el.descendants().some((e) => e.tagName === "i")).toBe(false);
    const channels = channelList([{ path: "a\u{202E}b", thread_count: 1, last_seq: 1 }], null, {}, () => {}).list as unknown as FakeElement;
    expect(one(channels, "path").textContent).toBe("a\\u{202e}b");
    expect(one(channels, "count").textContent).toBe("1 thread");
    // An unread badge names the channel through the same safe text, as text, never an attribute.
    const markup = "<img src=x onerror=alert(1)>\u{202E}";
    const badged = channelList([{ path: markup, thread_count: 1, last_seq: 1 }], null, { [markup]: 120 }, () => {}).list as unknown as FakeElement;
    expect(one(badged, "badge").textContent).toBe("99+120 unread in <img src=x onerror=alert(1)>\\u{202e}");
    expect(badged.descendants().some((e) => e.tagName === "img")).toBe(false);
    expect(badged.descendants().every((e) => [...e.attributes.values()].every((v) => !v.includes("img")))).toBe(true);
  });
});
