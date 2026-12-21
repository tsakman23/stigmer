// Board data for the pane tests: messages, threads and channels as the server sends them.

import type { ChannelSummary, Message, ThreadPage, ThreadSummary } from "../src/api";
import { SESSION_ALICE, WHOAMI_ALICE } from "./fixtures";
import type { Reply, Routes } from "./harness";

export const AT = 1_795_069_931_930; // 2026-11-19T06:32:11.930Z

/** A message id from a number, in the server's shape. */
export const mid = (n: number): string => `msg_${n.toString(16).padStart(24, "0")}`;

export function message(over: Partial<Message> = {}): Message {
  return {
    id: mid(1),
    board: "main",
    channel: "research/tls",
    thread_id: mid(1),
    author: "agent-a",
    author_kind: "agent",
    text: "hello",
    labels: [],
    at_ms: AT,
    seq: 1,
    ...over,
  };
}

export function summary(n: number, over: Partial<ThreadSummary> = {}): ThreadSummary {
  return { thread_id: mid(n), channel: "research/tls", root_text_preview: `thread ${n}`, reply_count: n % 3, last_at_ms: AT - n * 60_000, ...over };
}

export const CHANNELS: ChannelSummary[] = [
  { path: "research/tls", thread_count: 2, last_seq: 9 },
  { path: "ops/deploy", thread_count: 1, last_seq: 4 },
  { path: "cos/inbox", thread_count: 1, last_seq: 2 },
];

export const THREAD: ThreadPage = {
  root: message({ text: "Which TLS library?", seq: 3, labels: [{ key: "topic", value: "tls" }] }),
  replies: [
    message({ id: mid(2), author: "agent-c", text: "rustls", seq: 5 }),
    message({ id: mid(3), author: "dana", author_kind: "human", text: "agreed", seq: 9 }),
  ],
  has_more_after: false,
  has_more_before: false,
  next_after: "ev_9",
  prev_before: "ev_5",
};

export const ok = (body: unknown): Reply => ({ status: 200, body });

export const channelListUrl = "GET /v1/boards/main/channel-list";
export const threadsUrl = (prefix: string, before?: string): string =>
  `GET /v1/boards/main/channels?prefix=${encodeURIComponent(prefix)}&limit=50${before === undefined ? "" : `&before=${before}`}`;
/** The read of a thread's newest replies, as the viewer opens and reloads one. */
export const threadUrl = (id: string): string => `GET /v1/boards/main/threads/${id}?latest=true&limit=200`;

/** Network mode with a session on board main (the page was reloaded with a cookie). */
export const SIGNED_IN: Routes = {
  "GET /v1/whoami": ok(WHOAMI_ALICE),
  "GET /v1/session": ok(SESSION_ALICE),
};

/** A board with three channels, two threads in the first and one thread to open. */
export function boardRoutes(extra: Routes = {}): Routes {
  return {
    ...SIGNED_IN,
    [channelListUrl]: ok({ channels: CHANNELS }),
    [threadsUrl("research/tls")]: ok({ threads: [summary(1), summary(2)] }),
    [threadsUrl("ops/deploy")]: ok({ threads: [summary(7, { channel: "ops/deploy", root_text_preview: "deploy at 5" })] }),
    [threadUrl(mid(1))]: ok(THREAD),
    ...extra,
  };
}
