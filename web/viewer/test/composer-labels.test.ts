// The labels popover: closed by default and out of the tab order, opened by the Labels button with
// the focus in its field, Enter adding while it stays open, Escape and a click outside closing it,
// the chips beside the button, refusals shown inside it, and when it closes by itself.

import { afterEach, describe, expect, it, vi } from "vitest";

import { MESSAGES } from "../src/messages";
import { mid, ok, threadUrl, message } from "./board-fixtures";
import { held } from "./harness";
import {
  FakePosts,
  POST_URL,
  chipTexts,
  composeRoutes,
  composer,
  composerAlert,
  fill,
  labelsButton,
  openFirstThread,
  openLabels,
  press,
  sendButton,
} from "./compose-helpers";
import { items, pane } from "./live-helpers";
import type { Harness } from "./harness";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const second = { root: message({ id: mid(2), thread_id: mid(2), text: "second thread", seq: 6 }), replies: [] };

async function replying(posts = new FakePosts()) {
  const h = await openFirstThread(composeRoutes(posts, { [threadUrl(mid(2))]: ok(second) }));
  return { h, posts };
}

const isOpen = (h: Harness): boolean => labelsButton(h).getAttribute("aria-expanded") === "true";
const popover = (h: Harness) => h.root.byId("compose-labels");
const popoverAlerts = (h: Harness): string[] =>
  popover(h)
    .descendants()
    .filter((e) => e.getAttribute("role") === "alert")
    .map((e) => e.textContent);
const removers = (h: Harness) => composer(h).descendants().filter((e) => e.getAttribute("class") === "chip-remove");
/** What Tab reaches in the composer, in document order. */
const tabStops = (h: Harness): string[] =>
  composer(h)
    .descendants()
    .filter((e) => ["button", "input", "textarea"].includes(e.tagName))
    .map((e) => (e.id !== "" ? e.id : e.getAttribute("class") === "chip-remove" ? "remove" : e.textContent));

/** Adds `label` through the popover with Enter. */
async function addWithEnter(h: Harness, label: string): Promise<void> {
  openLabels(h);
  fill(h, "compose-label", label);
  await press(h, "compose-label");
}

describe("the labels popover", () => {
  it("is closed by default, with its field off the page and out of the tab order", async () => {
    const { h } = await replying();
    const toggle = labelsButton(h);
    expect(toggle.textContent).toBe(MESSAGES.labelsLabel);
    expect(toggle.getAttribute("type")).toBe("button");
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(toggle.getAttribute("aria-controls")).toBe("compose-labels");
    expect(() => h.root.byId("compose-label")).toThrow();
    expect(() => h.root.byId("compose-labels")).toThrow();
    expect(tabStops(h)).toEqual(["compose-text", MESSAGES.labelsLabel, MESSAGES.send]);
  });

  it("opens from the Labels button (a click, as Enter or Space on it give) with the focus in its field, and closes from it", async () => {
    const { h } = await replying();
    // A native button: the keyboard's Enter and Space reach it as this click.
    labelsButton(h).focus();
    labelsButton(h).click();
    expect(isOpen(h)).toBe(true);
    expect(popover(h).getAttribute("role")).toBe("group");
    expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
    expect(h.text()).toContain(MESSAGES.addLabelLabel);
    expect(h.text()).toContain(MESSAGES.labelsHint);
    expect(tabStops(h)).toEqual(["compose-text", MESSAGES.labelsLabel, "compose-label", MESSAGES.add, MESSAGES.send]);
    labelsButton(h).click();
    expect(isOpen(h)).toBe(false);
    expect(() => h.root.byId("compose-label")).toThrow();
  });

  it("adds with Enter and stays open, so several labels go in a row; the button counts them", async () => {
    const { h } = await replying();
    await addWithEnter(h, "kind=bug");
    expect(isOpen(h)).toBe(true);
    expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
    await addWithEnter(h, "prio=high");
    expect(isOpen(h)).toBe(true);
    expect(chipTexts(h)).toEqual(["kind=bug", "prio=high"]);
    expect(labelsButton(h).textContent).toBe("Labels (2)");
    expect(tabStops(h)).toEqual(["compose-text", "Labels (2)", "compose-label", MESSAGES.add, "remove", "remove", MESSAGES.send]);
  });

  it("closes on Escape, in the field or on the button, giving the focus back to the button and keeping what was typed", async () => {
    const { h } = await replying();
    await addWithEnter(h, "kind=bug");
    fill(h, "compose-label", "half=typ");
    const e = h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    expect(e.defaultPrevented).toBe(true);
    expect(e.propagationStopped).toBe(true);
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(labelsButton(h));
    expect(chipTexts(h)).toEqual(["kind=bug"]);
    expect(tabStops(h)).toEqual(["compose-text", "Labels (1)", "remove", MESSAGES.send]);
    openLabels(h);
    expect(h.root.byId("compose-label").value).toBe("half=typ");
    labelsButton(h).dispatch("keydown", { key: "Escape" });
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(labelsButton(h));
    // Escape with the popover closed is left to the page (the narrow layout's Back).
    expect(labelsButton(h).dispatch("keydown", { key: "Escape" }).defaultPrevented).toBe(false);
  });

  it("closes on a press outside without moving the focus, and stays open for presses on itself, the chips and Send", async () => {
    const { h } = await replying();
    await addWithEnter(h, "a=1");
    for (const el of [h.root.byId("compose-label"), labelsButton(h), popover(h), removers(h)[0]!]) {
      el.dispatch("pointerdown");
      expect(isOpen(h)).toBe(true);
    }
    sendButton(h).dispatch("pointerdown");
    expect(isOpen(h)).toBe(true);
    const text = h.root.byId("compose-text");
    text.focus();
    text.dispatch("pointerdown");
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(text);
    // The page stops listening once it is closed.
    expect(h.doc.listeners.get("pointerdown") ?? []).toEqual([]);
  });

  it("is not closed by the click that opens it, even as that click bubbles to the page", async () => {
    const { h } = await replying();
    labelsButton(h).press();
    expect(isOpen(h)).toBe(true);
    expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
  });

  it("removes chips from the keyboard with the popover closed; the last one gives the focus to the button", async () => {
    const { h } = await replying();
    await addWithEnter(h, "a=1");
    await addWithEnter(h, "b=2");
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    removers(h)[0]!.dispatch("keydown", { key: "Delete" });
    expect(chipTexts(h)).toEqual(["b=2"]);
    expect(h.doc.activeElement).toBe(removers(h)[0]);
    expect(labelsButton(h).textContent).toBe("Labels (1)");
    removers(h)[0]!.dispatch("keydown", { key: "Backspace" });
    expect(chipTexts(h)).toEqual([]);
    expect(h.doc.activeElement).toBe(labelsButton(h));
    expect(labelsButton(h).textContent).toBe(MESSAGES.labelsLabel);
    expect(isOpen(h)).toBe(false);
  });

  it("shows a refusal inside the popover, keeping the field", async () => {
    const { h } = await replying();
    await addWithEnter(h, "Bad=x");
    expect(popoverAlerts(h)).toEqual([MESSAGES.labelKey]);
    expect(composerAlert(h)).toBe(MESSAGES.labelKey);
    expect(h.root.byId("compose-label").value).toBe("Bad=x");
    expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
    // Closing drops the refusal; the typed text stays in the draft.
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    expect(composerAlert(h)).toBe("");
    openLabels(h);
    expect(h.root.byId("compose-label").value).toBe("Bad=x");
  });

  it("keeps a refusal on show when Send, pressed with the popover open, refuses the label it holds", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    openLabels(h);
    fill(h, "compose-label", "Bad=x");
    sendButton(h).press();
    await h.settle();
    expect(posts.requests).toHaveLength(0);
    expect(isOpen(h)).toBe(true);
    expect(popoverAlerts(h)).toEqual([MESSAGES.labelKey]);
    expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
  });

  it("adds what the open popover holds when Send is pressed, and posts it as a chip", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    openLabels(h);
    fill(h, "compose-label", "k=v");
    sendButton(h).press();
    await h.settle();
    expect(posts.bodies[0]?.labels).toEqual([{ key: "k", value: "v" }]);
  });

  it("never posts a label typed but not added: with the popover closed Send stops, opens it and says so", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    for (const [typed, shown] of [["Bad=x", "Bad=x"], [" k=v ", "k=v"], ["a=\u{202e}b", "a=\\u{202e}b"]]) {
      openLabels(h);
      fill(h, "compose-label", typed!);
      h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
      sendButton(h).press();
      await h.settle();
      expect(posts.requests).toHaveLength(0);
      expect(isOpen(h)).toBe(true);
      expect(popoverAlerts(h)).toEqual([MESSAGES.pendingLabel(shown!)]);
      expect(h.root.byId("compose-label").value).toBe(typed);
      expect(h.doc.activeElement).toBe(h.root.byId("compose-label"));
      expect(chipTexts(h)).toEqual([]);
      // The same happens after a press outside closed it.
      h.root.byId("compose-text").dispatch("pointerdown");
      expect(isOpen(h)).toBe(false);
      await press(h, "compose-text", { ctrlKey: true });
      expect(posts.requests).toHaveLength(0);
      expect(popoverAlerts(h)).toEqual([MESSAGES.pendingLabel(shown!)]);
    }
    // The text shows as text: no markup is made from it.
    expect(popover(h).descendants().filter((e) => e.getAttribute("role") === "alert")[0]!.childNodes.every((n) => !("tagName" in n))).toBe(true);
  });

  it("never blocks a send for an empty or blank field", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    fill(h, "compose-text", "x");
    openLabels(h);
    fill(h, "compose-label", "   ");
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    sendButton(h).press();
    await h.settle();
    expect(posts.bodies).toEqual([{ thread: mid(1), text: "x", labels: [] }]);
  });

  it("closes on Escape from a chip's Remove too, and a narrow window stays on the conversation", async () => {
    const h = await openFirstThread(composeRoutes(new FakePosts()), {}, { narrow: true });
    const panes = h.root.descendants().find((e) => e.getAttribute("class") === "panes")!;
    expect(panes.getAttribute("data-view")).toBe("conversation");
    await addWithEnter(h, "a=1");
    removers(h)[0]!.focus();
    const e = removers(h)[0]!.dispatch("keydown", { key: "Escape" });
    expect(e.propagationStopped).toBe(true);
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(labelsButton(h));
    expect(panes.getAttribute("data-view")).toBe("conversation");
    expect(chipTexts(h)).toEqual(["a=1"]);
    // From the field as well; and with the popover closed, Escape is the page's Back again.
    openLabels(h);
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    expect(panes.getAttribute("data-view")).toBe("conversation");
    labelsButton(h).dispatch("keydown", { key: "Escape" });
    expect(panes.getAttribute("data-view")).toBe("threads");
  });

  it("gives the focus to the text when Escape closes it during a send (the Labels button is disabled then)", async () => {
    const { h } = await replying();
    h.routes[POST_URL] = held();
    fill(h, "compose-text", "slow");
    await addWithEnter(h, "k=v");
    await press(h, "compose-label", { ctrlKey: true });
    expect(labelsButton(h).disabled).toBe(true);
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(h.root.byId("compose-text"));
  });

  it("gives the focus to the Labels button when the board turns archived under a focused field", async () => {
    const posts = new FakePosts();
    posts.next.push({ status: 409, body: { error: { code: "board_archived", message: "conflict: board is archived" } } });
    const { h } = await replying(posts);
    fill(h, "compose-text", "too late");
    await addWithEnter(h, "k=v");
    await press(h, "compose-label", { ctrlKey: true });
    expect(composerAlert(h)).toBe(MESSAGES.archived);
    expect(isOpen(h)).toBe(false);
    expect(h.doc.activeElement).toBe(labelsButton(h));
    expect(chipTexts(h)).toEqual(["k=v"]);
  });

  it("is read-only while sending, with the Labels button and Add disabled", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    const hold = held();
    h.routes[POST_URL] = hold;
    fill(h, "compose-text", "slow");
    await addWithEnter(h, "k=v");
    await press(h, "compose-label", { ctrlKey: true });
    expect(sendButton(h).textContent).toBe(MESSAGES.sending);
    expect(labelsButton(h).disabled).toBe(true);
    expect(h.root.byId("compose-label").readOnly).toBe(true);
    expect(h.root.button(MESSAGES.add).disabled).toBe(true);
    expect(removers(h).every((r) => r.disabled)).toBe(true);
    hold.release("unreachable");
    await h.settle();
    expect(labelsButton(h).disabled).toBe(false);
    expect(chipTexts(h)).toEqual(["k=v"]);
  });

  it("closes after a successful send and when another thread opens, keeping each draft's labels", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    await addWithEnter(h, "k=v");
    fill(h, "compose-text", "posted");
    await h.click(MESSAGES.send);
    expect(posts.bodies[0]?.labels).toEqual([{ key: "k", value: "v" }]);
    expect(isOpen(h)).toBe(false);
    expect(labelsButton(h).textContent).toBe(MESSAGES.labelsLabel);
    await addWithEnter(h, "for=one");
    items(pane(h, "Threads"))[1]!.click();
    await h.settle();
    expect(isOpen(h)).toBe(false);
    expect(chipTexts(h)).toEqual([]);
    items(pane(h, "Threads"))[0]!.click();
    await h.settle();
    expect(isOpen(h)).toBe(false);
    expect(chipTexts(h)).toEqual(["for=one"]);
  });

  it("keeps the keyboard hint above the action row, so hiding it on blur never moves Labels or Send", async () => {
    const { h } = await replying();
    const foot = composer(h).descendants().find((e) => e.getAttribute("class") === "composer-foot")!;
    const order = foot.childNodes.map((n) => ("getAttribute" in n ? n.getAttribute("class") : null));
    expect(order).toEqual(["hint send-hint", "error", "composer-send"]);
  });

  it("works the same in the New thread composer", async () => {
    const posts = new FakePosts();
    const { h } = await replying(posts);
    await h.click(MESSAGES.newThread);
    expect(isOpen(h)).toBe(false);
    await addWithEnter(h, "kind=idea");
    expect(isOpen(h)).toBe(true);
    fill(h, "compose-text", "first words");
    h.root.byId("compose-label").dispatch("keydown", { key: "Escape" });
    await h.click(MESSAGES.send);
    expect(posts.bodies).toEqual([{ channel: "research/tls", text: "first words", labels: [{ key: "kind", value: "idea" }] }]);
  });
});
