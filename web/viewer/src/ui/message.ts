// One message in the conversation. Every string from the server (text, author, labels) goes
// through displayText and becomes a text node through h(): nothing in a message can become
// markup, and nothing in it can hide or reorder itself (ADR 0006).

import type { Message, PrincipalKind } from "../api";
import { h } from "../dom";
import { displayText } from "../text";

const FORMAT = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** A time in the viewer's locale, with the full ISO time as its title. */
export function timeLabel(atMs: number): HTMLElement {
  const date = new Date(atMs);
  const valid = !Number.isNaN(date.getTime());
  return h("span", { class: "time", title: valid ? date.toISOString() : "" }, valid ? FORMAT.format(date) : "unknown time");
}

/**
 * The avatar's shape says who wrote the message: round for a person, square for an agent or a
 * bridge, round and neutral when the server sends no kind (local mode). A text tag says the same
 * thing, so shape is never the only signal.
 */
function avatarClass(kind: PrincipalKind | undefined): string {
  switch (kind) {
    case "human":
      return "avatar round human";
    case "agent":
    case "bridge":
      return `avatar square ${kind}`;
    case undefined:
      return "avatar round neutral";
  }
}

/** The first letter of a name, upper-cased, for the avatar. */
function initial(name: string): string {
  const first = Array.from(displayText(name))[0] ?? "?";
  return first.toUpperCase();
}

/** A message as a list item: log number, avatar, author, kind, time, text and labels. */
export function messageItem(m: Message): HTMLElement {
  const head = h("p", { class: "message-head" }, h("span", { class: "author" }, displayText(m.author)));
  if (m.author_kind !== undefined) head.append(h("span", { class: "tag kind-tag" }, m.author_kind));
  head.append(timeLabel(m.at_ms));
  const main = h("div", { class: "message-main" }, head, h("p", { class: "message-text" }, displayText(m.text)));
  if (m.labels.length > 0) {
    main.append(
      h(
        "ul",
        { class: "labels", "aria-label": "Labels" },
        ...m.labels.map((l) => h("li", { class: "chip" }, `${displayText(l.key)}=${displayText(l.value)}`)),
      ),
    );
  }
  return h(
    "li",
    { class: "message" },
    h("div", { class: "gutter" }, h("span", { class: "seq", title: "Position in the board's log" }, `#${m.seq}`)),
    h("div", { class: avatarClass(m.author_kind), "aria-hidden": "true" }, initial(m.author)),
    main,
  );
}
