// The conversation: a thread's messages, oldest first (the root, then the replies in log order).

import type { Thread } from "../api";
import { h } from "../dom";
import { messageItem } from "./message";

export function conversation(thread: Thread): HTMLElement {
  return h("ol", { class: "messages" }, ...[thread.root, ...thread.replies].map(messageItem));
}
