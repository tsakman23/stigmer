// The open board: its channel list, the selected channel and its threads (paged), and the open
// thread. Plain state with listeners; the panes (ui/panes.ts) draw it. Each list is loaded when
// it is needed and again on Refresh; live updates come later (Task V3b).
//
// Channels: the left pane lists the paths the channel list returns, in the server's order. There
// is no "all channels" entry: a board-wide thread list would need one read per top-level segment
// and merging pages across them, and the channel list already shows where everything is.
// Selecting a channel lists the threads under that path (the server matches whole path segments,
// so `research` includes `research/tls`). The first channel is selected when the board opens.

import type { Api, ChannelSummary, Thread, ThreadSummary } from "./api";

/** How many threads one page asks for. */
export const THREAD_PAGE = 50;

/** Something being loaded: under way, there, or failed with the error the client threw. */
export type Loadable<T> = { state: "loading" } | { state: "ready"; value: T } | { state: "failed"; error: unknown };

export type BoardSnapshot = {
  channels: Loadable<ChannelSummary[]>;
  /** The selected channel path, or null before the list has loaded or when it is empty. */
  channel: string | null;
  /** The selected channel's threads, most recent first; null when no channel is selected. */
  threads: Loadable<ThreadSummary[]> | null;
  /** True when the last page was full, so there may be more. */
  moreThreads: boolean;
  /** A "Load more" in flight, or its failure. */
  more: { state: "idle" } | { state: "loading" } | { state: "failed"; error: unknown };
  /** The open thread's id, or null. */
  threadId: string | null;
  thread: Loadable<Thread> | null;
};

const loading = { state: "loading" } as const;

/**
 * `listed` with the next page added. The server pages by the current position of the thread the
 * page starts after, so a thread that became active between pages can come again: it is updated
 * in place with the newer data (reply count, last activity), never listed twice. Threads that
 * became active after the first page was read move to the top on Refresh.
 */
export function mergeThreads(listed: ThreadSummary[], page: ThreadSummary[]): ThreadSummary[] {
  const fresh = new Map(page.map((t) => [t.thread_id, t]));
  const merged = listed.map((t) => fresh.get(t.thread_id) ?? t);
  const seen = new Set(listed.map((t) => t.thread_id));
  for (const t of page) {
    if (!seen.has(t.thread_id)) {
      seen.add(t.thread_id);
      merged.push(t);
    }
  }
  return merged;
}

export class BoardState {
  #s: BoardSnapshot = {
    channels: loading,
    channel: null,
    threads: null,
    moreThreads: false,
    more: { state: "idle" },
    threadId: null,
    thread: null,
  };
  readonly #listeners = new Set<(s: BoardSnapshot) => void>();
  // One counter per list: an answer is used only if nothing newer was asked for since.
  #channelsGen = 0;
  #threadsGen = 0;
  #threadGen = 0;

  constructor(
    readonly api: Api,
    readonly board: string,
  ) {}

  get snapshot(): BoardSnapshot {
    return this.#s;
  }

  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn: (s: BoardSnapshot) => void): () => void {
    this.#listeners.add(fn);
    return () => this.#listeners.delete(fn);
  }

  #set(patch: Partial<BoardSnapshot>): void {
    this.#s = { ...this.#s, ...patch };
    for (const fn of this.#listeners) fn(this.#s);
  }

  /**
   * Loads the channel list. The selected channel stays when it is still listed; otherwise the
   * first channel is selected and its threads are loaded. Never throws.
   */
  async loadChannels(): Promise<void> {
    const gen = ++this.#channelsGen;
    this.#set({ channels: loading });
    let channels: ChannelSummary[];
    try {
      channels = await this.api.channelList(this.board);
    } catch (error) {
      if (gen === this.#channelsGen) this.#set({ channels: { state: "failed", error } });
      return;
    }
    if (gen !== this.#channelsGen) return;
    this.#set({ channels: { state: "ready", value: channels } });
    const current = this.#s.channel;
    if (current !== null && channels.some((c) => c.path === current)) return;
    const first = channels[0];
    if (first === undefined) {
      this.#threadsGen++;
      this.#set({ channel: null, threads: null, moreThreads: false, more: { state: "idle" } });
      return;
    }
    await this.selectChannel(first.path);
  }

  /** Selects `path` and loads its first page of threads. The open thread stays open. */
  async selectChannel(path: string): Promise<void> {
    this.#set({ channel: path });
    await this.#loadThreads();
  }

  /** Loads the first page of the selected channel's threads again. */
  async reloadThreads(): Promise<void> {
    await this.#loadThreads();
  }

  async #loadThreads(): Promise<void> {
    const channel = this.#s.channel;
    if (channel === null) return;
    const gen = ++this.#threadsGen;
    this.#set({ threads: loading, moreThreads: false, more: { state: "idle" } });
    try {
      const threads = await this.api.threads(this.board, channel, { limit: THREAD_PAGE });
      if (gen === this.#threadsGen) {
        this.#set({ threads: { state: "ready", value: threads }, moreThreads: threads.length === THREAD_PAGE });
      }
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ threads: { state: "failed", error } });
    }
  }

  /** Loads the next page of threads, before the last one listed. Never throws. */
  async loadMoreThreads(): Promise<void> {
    const { channel, threads, moreThreads, more } = this.#s;
    if (channel === null || threads?.state !== "ready" || !moreThreads || more.state === "loading") return;
    const last = threads.value.at(-1);
    if (last === undefined) return;
    const gen = this.#threadsGen;
    this.#set({ more: { state: "loading" } });
    try {
      const page = await this.api.threads(this.board, channel, { limit: THREAD_PAGE, before: last.thread_id });
      if (gen !== this.#threadsGen) return;
      this.#set({
        threads: { state: "ready", value: mergeThreads(threads.value, page) },
        moreThreads: page.length === THREAD_PAGE,
        more: { state: "idle" },
      });
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ more: { state: "failed", error } });
    }
  }

  /** Opens thread `id` and loads it. Never throws. */
  async openThread(id: string): Promise<void> {
    this.#set({ threadId: id });
    await this.reloadThread();
  }

  /** Loads the open thread again. */
  async reloadThread(): Promise<void> {
    const id = this.#s.threadId;
    if (id === null) return;
    const gen = ++this.#threadGen;
    this.#set({ thread: loading });
    try {
      const thread = await this.api.thread(this.board, id);
      if (gen === this.#threadGen) this.#set({ thread: { state: "ready", value: thread } });
    } catch (error) {
      if (gen === this.#threadGen) this.#set({ thread: { state: "failed", error } });
    }
  }

  /** Reloads the channel list, the selected channel's threads and the open thread. */
  async refresh(): Promise<void> {
    const before = this.#s.channel;
    await this.loadChannels();
    // loadChannels already loaded the threads when it changed the selection.
    const reloads: Promise<void>[] = [this.reloadThread()];
    if (this.#s.channel !== null && this.#s.channel === before) reloads.push(this.#loadThreads());
    await Promise.all(reloads);
  }
}
