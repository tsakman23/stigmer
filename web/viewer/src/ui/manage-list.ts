// One list of the Manage view (members or tokens): loading, empty and error states (an alert
// with Retry when trying again can help), a refresh that keeps the rows shown, and at most one
// confirmation open, under its row. The rows are the caller's; every name in them goes through
// displayText.

import { h, setAttr } from "../dom";
import { failed, loading, ready, begin, type Loadable } from "../board-load";
import { manageFailure, retryable } from "../manage";
import { MESSAGES } from "../messages";
import { confirmPanel, type ConfirmOptions } from "./confirm";
import type { SessionStore } from "../session";
import { button } from "./parts";

/** What the Manage view's parts share. */
export type ManageContext = {
  store: SessionStore;
  board: string;
  /** The signed-in principal, marked "you" in the lists. */
  me: string;
  /** The page's polite status line, where "Invite created" and the like are said. */
  status: HTMLElement;
  /** The time now, in milliseconds, for a token's state. */
  now: () => number;
  /** Copies text to the clipboard. */
  copy: (text: string) => Promise<void>;
};

/** Opens a confirmation in `slot` for the action `start` began; closes any other first. */
export type Ask = (start: HTMLButtonElement, slot: HTMLElement, options: Omit<ConfirmOptions, "onCancel" | "id">) => void;

export type ListOptions<T> = {
  /** A prefix for the section's ids, such as "members". */
  id: string;
  title: string;
  note?: string;
  loadingText: string;
  failedText: string;
  emptyText: string;
  /** A line under a list that is not empty, such as "you are the only member". */
  extra?: (items: T[]) => string | null;
  load: () => Promise<T[]>;
  row: (item: T, ask: Ask) => HTMLElement;
};

export type ListSection = {
  root: HTMLElement;
  /** Moves the focus to the section's heading (after a row it was on went away). */
  focus(): void;
  /** Reads the list again, keeping the rows shown until the answer arrives. */
  reload(): Promise<void>;
  dispose(): void;
};

export function listSection<T>(options: ListOptions<T>): ListSection {
  let list: Loadable<T[]> = loading;
  let gen = 0;
  let gone = false;
  let closeOpen: (refocus: boolean) => void = () => {};
  const titleId = `${options.id}-title`;
  const area = h("div", { class: "manage-list-area" });

  const ask: Ask = (start, slot, confirm) => {
    closeOpen(false);
    const close = (refocus: boolean): void => {
      slot.replaceChildren();
      start.disabled = false;
      closeOpen = () => {};
      if (refocus) start.focus();
    };
    const panel = confirmPanel({
      ...confirm,
      id: "confirm",
      run: async () => {
        await confirm.run();
        close(false);
      },
      onCancel: () => close(true),
    });
    closeOpen = close;
    start.disabled = true;
    slot.replaceChildren(panel.root);
    panel.cancel.focus();
  };

  const draw = (): void => {
    closeOpen = () => {};
    if (list.state === "loading") {
      area.replaceChildren(h("p", { class: "hint" }, options.loadingText));
      return;
    }
    if (list.state === "failed") {
      const parts: Node[] = [h("p", { class: "error", role: "alert" }, manageFailure(list.error, options.failedText))];
      if (retryable(list.error)) parts.push(button(MESSAGES.retry, () => void load(false), "plain"));
      area.replaceChildren(...parts);
      return;
    }
    const items = list.value;
    const parts: Node[] = [];
    if (list.refreshError !== undefined) {
      parts.push(h("p", { class: "error", role: "alert" }, manageFailure(list.refreshError, options.failedText)));
    }
    if (items.length === 0) {
      parts.push(h("p", { class: "hint" }, options.emptyText));
    } else {
      parts.push(h("ul", { class: "manage-rows", "aria-labelledby": titleId }, ...items.map((item) => options.row(item, ask))));
      const extra = options.extra?.(items) ?? null;
      if (extra !== null) parts.push(h("p", { class: "hint" }, extra));
    }
    area.replaceChildren(...parts);
    setAttr(area, "aria-busy", list.refreshing ? "true" : "false");
  };

  const load = async (keep: boolean): Promise<void> => {
    const mine = ++gen;
    list = begin(list, keep);
    draw();
    try {
      const items = await options.load();
      if (mine === gen && !gone) list = ready(items);
    } catch (error) {
      if (mine === gen && !gone) list = failed(list, error);
    }
    if (mine === gen && !gone) draw();
  };

  const title = h("h2", { id: titleId, class: "section-title", tabindex: "-1" }, options.title);
  const parts: Node[] = [title];
  if (options.note !== undefined) parts.push(h("p", { class: "hint" }, options.note));
  const root = h("section", { class: "manage-section", "aria-labelledby": titleId }, ...parts, area);
  void load(false);
  return {
    root,
    focus: () => title.focus(),
    reload: () => load(true),
    dispose: () => {
      gone = true;
    },
  };
}
