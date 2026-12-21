// Long threads: the latest MESSAGE_PAGE messages first, earlier ones on request, place kept.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Thread } from "../src/api";
import { h } from "../src/dom";
import { MESSAGE_PAGE, conversationView } from "../src/ui/conversation";
import { message, mid } from "./board-fixtures";
import { fakeDocument, type FakeDocument, type FakeElement } from "./fake-dom";

let doc: FakeDocument;
beforeEach(() => {
  doc = fakeDocument();
  vi.stubGlobal("document", doc);
});
afterEach(() => vi.unstubAllGlobals());

function longThread(replies: number): Thread {
  return {
    root: message({ id: mid(0), seq: 1, text: "root" }),
    replies: Array.from({ length: replies }, (_, i) => message({ id: mid(i + 1), seq: i + 2, text: `reply ${i + 1}` })),
  };
}

const messagesIn = (el: FakeElement): FakeElement[] => el.descendants().filter((e) => e.getAttribute("class") === "message");
const seqs = (el: FakeElement): string[] =>
  el.descendants().filter((e) => e.getAttribute("class") === "seq").map((e) => e.textContent);

/** A stand-in for the scrolling pane: each drawn message is 50 px tall. */
function scroller(root: () => FakeElement | null) {
  const el = h("div") as unknown as FakeElement & { scrollTop: number; scrollHeight: number };
  el.scrollTop = 1000;
  Object.defineProperty(el, "scrollHeight", { get: () => 50 * messagesIn(root() ?? el).length });
  return el;
}

describe("a long conversation", () => {
  it("draws only the latest messages of a 5,000-reply thread", () => {
    const t0 = performance.now();
    const before = doc.created.length;
    const view = conversationView(longThread(5000), h("div"), h("h2"));
    const ms = performance.now() - t0;
    const root = view.root as unknown as FakeElement;
    expect(messagesIn(root)).toHaveLength(MESSAGE_PAGE);
    expect(MESSAGE_PAGE).toBe(200);
    // A bounded number of elements: about a dozen per drawn message.
    expect(doc.created.length - before).toBeLessThan(MESSAGE_PAGE * 12 + 20);
    // The newest is last, and the log numbers run in order.
    expect(seqs(root).at(-1)).toBe("#5001");
    expect(seqs(root)[0]).toBe("#4802");
    console.info(`5,000-reply thread drawn in ${ms.toFixed(1)} ms (${doc.created.length - before} elements)`);
  });

  it("reveals 200 earlier messages per click, above, keeping the place, until all are shown", () => {
    let root: FakeElement | null = null;
    const pane = scroller(() => root);
    const heading = h("h2") as unknown as FakeElement;
    const view = conversationView(longThread(449), pane as unknown as HTMLElement, heading as unknown as HTMLElement);
    root = view.root as unknown as FakeElement;
    const earlier = root.button("Show earlier messages");
    expect(earlier.getAttribute("aria-label")).toBe("Show earlier messages (250 not shown)");
    const list = root.descendants().find((e) => e.tagName === "ol")!;
    expect(list.getAttribute("class")).toBe("messages has-earlier");
    const firstShown = messagesIn(root)[0];
    earlier.focus();
    earlier.click();
    expect(messagesIn(root)).toHaveLength(400);
    // The earlier ones went above; the ones already drawn were not drawn again.
    expect(messagesIn(root)[200]).toBe(firstShown);
    expect(seqs(root)[0]).toBe("#51");
    // The reader's place is kept: the view moved down by exactly what was added.
    expect(pane.scrollTop).toBe(1000 + 200 * 50);
    // The button is still there, and still focused, for the rest.
    expect(doc.activeElement).toBe(earlier);
    expect(earlier.getAttribute("aria-label")).toBe("Show earlier messages (50 not shown)");
    earlier.click();
    expect(messagesIn(root)).toHaveLength(450);
    expect(seqs(root)[0]).toBe("#1");
    expect(() => root!.button("Show earlier messages")).toThrow();
    expect(list.getAttribute("class")).toBe("messages");
    // With the button gone, focus goes to the first message it brought, not the page, without
    // scrolling the pane back to the top.
    const top = messagesIn(root)[0]!;
    expect(doc.activeElement).toBe(top);
    expect(top.getAttribute("tabindex")).toBe("-1");
    expect(top.focusOptions).toEqual({ preventScroll: true });
  });

  it("shows no button for a short thread", () => {
    const root = conversationView(longThread(10), h("div"), h("h2")).root as unknown as FakeElement;
    expect(() => root.button("Show earlier messages")).toThrow();
    expect(messagesIn(root)).toHaveLength(11);
  });

  it("appends new replies without drawing the others again, and refuses an unrelated thread", () => {
    const view = conversationView(longThread(3), h("div"), h("h2"));
    const root = view.root as unknown as FakeElement;
    const drawn = messagesIn(root);
    expect(view.update(longThread(5))).toBe(true);
    expect(messagesIn(root)).toHaveLength(6);
    expect(messagesIn(root).slice(0, 4).every((e, i) => e === drawn[i])).toBe(true);
    const other = longThread(5);
    other.replies[0] = message({ id: mid(999), seq: 99 });
    expect(view.update(other)).toBe(false);
  });

  it("keeps the focus on Show earlier messages while a page loads, and ignores a second click", async () => {
    const held3 = { ...longThread(6), replies: longThread(6).replies.slice(3), has_more_before: true };
    let calls = 0;
    let finish = (): void => {};
    let view: ReturnType<typeof conversationView> | null = null;
    view = conversationView(held3, h("div"), h("h2"), () => {
      calls++;
      return new Promise<void>((resolve) => {
        finish = () => {
          view!.update({ ...longThread(6), has_more_before: true });
          resolve();
        };
      });
    });
    const root = view.root as unknown as FakeElement;
    expect(seqs(root)).toEqual(["#5", "#6", "#7"]);
    const button = root.button("Show earlier messages");
    button.focus();
    button.click();
    expect(button.disabled).toBe(false);
    expect(button.getAttribute("aria-busy")).toBe("true");
    button.click();
    expect(calls).toBe(1);
    finish();
    await Promise.resolve();
    await Promise.resolve();
    expect(seqs(root)).toEqual(["#2", "#3", "#4", "#5", "#6", "#7"]);
    expect(button.getAttribute("aria-busy")).toBe("false");
    // Earlier replies are still on the server: the button stays, focused.
    expect(doc.activeElement).toBe(button);
  });

  it("moves the focus to the first message loaded when the last page removes the button", async () => {
    const held3 = { ...longThread(6), replies: longThread(6).replies.slice(3), has_more_before: true };
    let view: ReturnType<typeof conversationView> | null = null;
    view = conversationView(held3, h("div"), h("h2"), async () => {
      view!.update({ ...longThread(6), has_more_before: false });
    });
    const root = view.root as unknown as FakeElement;
    const button = root.button("Show earlier messages");
    button.focus();
    button.click();
    await Promise.resolve();
    await Promise.resolve();
    expect(seqs(root)).toEqual(["#1", "#2", "#3", "#4", "#5", "#6", "#7"]);
    expect(() => root.button("Show earlier messages")).toThrow();
    expect(doc.activeElement).toBe(messagesIn(root)[0]);
  });
});
