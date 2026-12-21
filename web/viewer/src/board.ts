// The open board: its channel list, the selected channel and its threads (paged), and the open
// thread. Plain state with listeners; the panes (ui/panes.ts) draw it. Each list is loaded when
// it is needed, again on Refresh, and again when live events (live.ts) say it changed.
//
// Channels: the left pane lists the paths the channel list returns, in the server's order. There
// is no "all channels" entry: a board-wide thread list would need one read per top-level segment
// and merging pages across them, and the channel list already shows where everything is.
// Selecting a channel lists the threads under that path (the server matches whole path segments,
// so `research` includes `research/tls`). The first channel is selected when the board opens.
//
// Refresh keeps what is shown while it reloads (stale while revalidate): a list that is there
// stays there, marked as refreshing, until the new answer replaces it. Every list has its own
// request counter, and an answer is used only if nothing newer was asked for since, so quick
// clicks and a Refresh in the middle of a load always end showing the last thing asked for.
//
// Live events (ADR 0021) carry no text, so the state reacts to what each names, coalescing a
// burst (COALESCE_MS) into one reload of each thing it touched: the channel list only when an
// event names a channel it does not list (it is never reloaded per event), the selected
// channel's threads when the event is under it, the open thread when it is that thread. These
// reloads are quiet: what is shown stays, not marked as refreshing, until the answer replaces it.
//
// Posting (ui/composer.ts): the message the server returns is shown at once, the open thread
// gains it (once, by id) or the new thread opens, and the lists it changes are reloaded quietly
// once; its own live event then needs no reload. Whether the board is archived is read once
// when it opens, and again from a post refused as archived.
//
// Unread counts, per channel and for this page only: a message event (task events count for
// nothing, see applyEvents) counts once (its seq is above the last one seen in its channel)
// unless the person wrote it or its channel is under the selected one while the threads or the
// conversation are in view. Selecting a channel clears the counts of the channels under it.

import type { Api, ChannelSummary, Message, ThreadPage, ThreadSummary, ViewerEvent } from "./api";
import { begin, failed, isUnder, loading, mergeThreads, nothingPending, ready, withLatest, type Keep, type Loadable } from "./board-load";
import { realTimers, type Timers } from "./env";

export { isUnder, mergeThreads, withLatest, type Keep, type Loadable } from "./board-load";

/** How many of this page's own posts are remembered so their live events reload nothing. */
export const KNOWN_POSTS = 1_000;

/** How many threads one page asks for. */
export const THREAD_PAGE = 50;

/**
 * How many replies one thread read asks for (the newest first, then each "Show earlier
 * messages" before them), and how many messages the conversation draws at a time.
 */
export const MESSAGE_PAGE = 200;

/** The event kinds that are messages; every other kind (tasks, M3) is ignored. */
const MESSAGE_KINDS: ReadonlySet<string> = new Set(["thread.created", "message.replied"]);

/** Events this close together (ms) cause one reload of each thing they touch. */
export const COALESCE_MS = 200;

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
  /** The open thread's id and channel, or null. */
  threadId: string | null;
  threadChannel: string | null;
  thread: Loadable<ThreadPage> | null;
  /** Unread events per channel path, seen live on this page; channels with none are absent. */
  unread: Readonly<Record<string, number>>;
  /** True once the server says the board is archived: it takes no posts, reads still work. */
  archived: boolean;
};

export class BoardState {
  #s: BoardSnapshot = {
    channels: loading,
    channel: null,
    threads: null,
    moreThreads: false,
    more: { state: "idle" },
    threadId: null,
    threadChannel: null,
    thread: null,
    unread: {},
    archived: false,
  };
  readonly #listeners = new Set<(s: BoardSnapshot) => void>();
  #channelsGen = 0;
  #threadsGen = 0;
  #threadGen = 0;
  /** Orders quiet thread-list reloads among themselves. */
  #liveThreadsGen = 0;
  /** The person's own name: their events are never unread. */
  readonly #me: string | null;
  readonly #timers: Timers;
  /** The highest seq counted or seen per channel. */
  readonly #seen = new Map<string, number>();
  /** Messages this page posted and has already shown (the newest KNOWN_POSTS): their events need no reload. */
  readonly #known = new Set<string>();
  /** Whether the selected channel's threads or the conversation are in view. */
  #viewing = true;
  #pending = nothingPending();
  #flush: unknown = null;
  #disposed = false;

  constructor(
    readonly api: Api,
    readonly board: string,
    options: { me?: string | null; timers?: Timers } = {},
  ) {
    this.#me = options.me ?? null;
    this.#timers = options.timers ?? realTimers;
  }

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
   * Loads the channel list (`keep`: showing the old one meanwhile). The selected channel stays
   * when it is still listed; otherwise the first channel is selected. Never throws.
   */
  async loadChannels(keep: Keep = false): Promise<void> {
    const gen = ++this.#channelsGen;
    this.#set({ channels: begin(this.#s.channels, keep) });
    let channels: ChannelSummary[];
    try {
      channels = await this.api.channelList(this.board);
    } catch (error) {
      if (gen === this.#channelsGen) this.#set({ channels: failed(this.#s.channels, error, keep) });
      return;
    }
    if (gen !== this.#channelsGen) return;
    this.#set({ channels: ready(channels) });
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

  /**
   * Selects `path` and loads its first page of threads. The open thread stays open only if it
   * belongs under `path`; otherwise the conversation is cleared.
   */
  async selectChannel(path: string): Promise<void> {
    const open = this.#s.threadChannel;
    const unread = this.#unreadSeenUnder(path);
    if (open !== null && !isUnder(open, path)) {
      this.#threadGen++;
      this.#set({ channel: path, threadId: null, threadChannel: null, thread: null, unread });
    } else {
      this.#set({ channel: path, unread });
    }
    await this.loadThreads();
  }

  /** Loads the first page of the selected channel's threads (`keep`: showing the old ones meanwhile). */
  async loadThreads(keep: Keep = false): Promise<void> {
    const channel = this.#s.channel;
    if (channel === null) return;
    const gen = ++this.#threadsGen;
    this.#set({ threads: begin(this.#s.threads, keep), moreThreads: keep && this.#s.moreThreads, more: { state: "idle" } });
    try {
      const threads = await this.api.threads(this.board, channel, { limit: THREAD_PAGE });
      if (gen === this.#threadsGen) this.#set({ threads: ready(threads), moreThreads: threads.length === THREAD_PAGE });
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ threads: failed(this.#s.threads, error, keep) });
    }
  }

  /** Loads the next page of threads, before the last one listed. Never throws. */
  async loadMoreThreads(): Promise<void> {
    const { channel, threads, moreThreads, more } = this.#s;
    if (channel === null || threads?.state !== "ready" || threads.refreshing || !moreThreads || more.state === "loading") return;
    const last = threads.value.at(-1);
    if (last === undefined) return;
    const gen = this.#threadsGen;
    this.#set({ more: { state: "loading" } });
    try {
      const page = await this.api.threads(this.board, channel, { limit: THREAD_PAGE, before: last.thread_id });
      if (gen !== this.#threadsGen) return;
      // A live reload may have landed meanwhile: add the page to what is shown now.
      const now = this.#s.threads;
      this.#set({
        threads: ready(mergeThreads(now?.state === "ready" ? now.value : threads.value, page)),
        moreThreads: page.length === THREAD_PAGE,
        more: { state: "idle" },
      });
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ more: { state: "failed", error } });
    }
  }

  /** Opens thread `id` of `channel` and loads it. Never throws. */
  async openThread(id: string, channel: string): Promise<void> {
    this.#set({ threadId: id, threadChannel: channel, thread: null });
    await this.loadThread();
  }

  /**
   * Loads the open thread's newest MESSAGE_PAGE replies (`keep`: showing the old one meanwhile,
   * and keeping the earlier replies it holds when the new page reaches back to them).
   */
  async loadThread(keep: Keep = false): Promise<void> {
    const id = this.#s.threadId;
    if (id === null) return;
    const gen = ++this.#threadGen;
    this.#set({ thread: begin(this.#s.thread, keep) });
    try {
      const page = await this.api.thread(this.board, id, { latest: true, limit: MESSAGE_PAGE });
      if (gen !== this.#threadGen) return;
      const now = this.#s.thread;
      const thread = now?.state === "ready" ? withLatest(now.value, page) : page;
      this.#set({ thread: ready(thread), threadChannel: thread.root.channel });
    } catch (error) {
      if (gen === this.#threadGen) this.#set({ thread: failed(this.#s.thread, error, keep) });
    }
  }

  /**
   * Reads the MESSAGE_PAGE replies before the earliest one the open thread holds and puts them
   * first. Never throws; a failure shows on the conversation like a failed refresh.
   */
  async loadEarlier(): Promise<void> {
    const t = this.#s.thread;
    if (t?.state !== "ready" || !t.value.has_more_before || t.value.prev_before === undefined) return;
    const { root, prev_before: before } = t.value;
    // Only onto what it was read for: a thread opened or drawn anew since takes nothing.
    const same = (now: Loadable<ThreadPage> | null): now is Loadable<ThreadPage> & { state: "ready" } =>
      !this.#disposed && now?.state === "ready" && now.value.root.id === root.id && now.value.prev_before === before;
    try {
      const page = await this.api.thread(this.board, root.id, { before, limit: MESSAGE_PAGE });
      const now = this.#s.thread;
      if (!same(now)) return;
      const replies = [...page.replies, ...now.value.replies];
      this.#set({ thread: ready({ ...now.value, replies, has_more_before: page.has_more_before, prev_before: page.prev_before }) });
    } catch (error) {
      const now = this.#s.thread;
      if (same(now)) this.#set({ thread: failed(now, error, true) });
    }
  }

  /** Reads whether the board is archived. Never throws: when unknown, posting stays open and the server decides. */
  async loadInfo(): Promise<void> {
    try {
      const info = await this.api.board(this.board);
      if (!this.#disposed && info.archived !== this.#s.archived) this.#set({ archived: info.archived });
    } catch {
      // Unknown: a post refused as archived says so later.
    }
  }

  /** A post was refused because the board is archived. */
  markArchived(): void {
    if (!this.#s.archived) this.#set({ archived: true });
  }

  /** Remembers a posted message, forgetting the oldest beyond KNOWN_POSTS (a Set keeps insertion order). */
  #remember(id: string): void {
    this.#known.add(id);
    if (this.#known.size <= KNOWN_POSTS) return;
    const oldest = this.#known.values().next().value;
    if (oldest !== undefined) this.#known.delete(oldest);
  }

  /**
   * Shows a reply this page posted: the open thread gains it at once (once: a message already
   * there, from a replay or a live reload, is not added again), and the selected channel's
   * threads reload quietly for the new reply count.
   */
  posted(message: Message): void {
    this.#remember(message.id);
    const t = this.#s.thread;
    if (this.#s.threadId === message.thread_id && t?.state === "ready") {
      const all = [t.value.root, ...t.value.replies];
      if (!all.some((m) => m.id === message.id)) {
        const replies = [...t.value.replies, message].sort((x, y) => x.seq - y.seq);
        this.#set({ thread: ready({ ...t.value, replies }) });
      }
    }
    const channel = this.#s.channel;
    if (channel !== null && isUnder(message.channel, channel)) void this.#reloadThreads();
  }

  /**
   * Shows a new thread this page posted: it becomes the open thread at once, its channel is
   * selected unless it is under the selected one, and a channel the list does not hold yet
   * makes the channel list reload.
   */
  async postedThread(message: Message): Promise<void> {
    this.#remember(message.id);
    this.#threadGen++;
    this.#set({ threadId: message.id, threadChannel: message.channel, thread: ready({ root: message, replies: [], has_more_after: false, has_more_before: false }) });
    const { channels, channel } = this.#s;
    const listed = channels.state === "ready" && channels.value.some((c) => c.path === message.channel);
    const work: Promise<void>[] = [];
    work.push(channel !== null && isUnder(message.channel, channel) ? this.#reloadThreads() : this.selectChannel(message.channel));
    if (!listed) work.push(this.loadChannels("quiet"));
    await Promise.all(work);
  }

  /** Reloads the channel list, the selected channel's threads and the open thread, keeping what is shown meanwhile. */
  async refresh(): Promise<void> {
    await Promise.all([this.loadChannels(true), this.loadThreads(true), this.loadThread(true)]);
  }

  /**
   * Whether the selected channel's threads or the conversation are in view (the narrow layout
   * shows one pane at a time). Coming into view marks the selected channel's events seen.
   */
  setViewing(viewing: boolean): void {
    if (this.#viewing === viewing) return;
    this.#viewing = viewing;
    const channel = this.#s.channel;
    if (viewing && channel !== null) this.#set({ unread: this.#unreadSeenUnder(channel) });
  }

  /** The unread counts with every channel under `path` cleared. */
  #unreadSeenUnder(path: string): Record<string, number> {
    const next: Record<string, number> = {};
    for (const [channel, n] of Object.entries(this.#s.unread)) if (!isUnder(channel, path)) next[channel] = n;
    return next;
  }

  /** Takes in live events: counts unread ones and schedules the reloads they call for. */
  applyEvents(events: ViewerEvent[]): void {
    if (this.#disposed) return;
    const { channels, channel, threadId } = this.#s;
    const listed = channels.state === "ready" ? new Set(channels.value.map((c) => c.path)) : null;
    let unread: Record<string, number> | null = null;
    for (const e of events) {
      // Only message events change what the page shows; task events (ADR 0023) point at a brief
      // whose own thread.created event is already here, and a kind unknown to the page means nothing to it.
      if (!MESSAGE_KINDS.has(e.kind)) continue;
      // This page posted it and shows it already; it is the person's own, so never unread.
      if (this.#known.has(e.message_id)) {
        this.#seen.set(e.channel, Math.max(e.seq, this.#seen.get(e.channel) ?? 0));
        continue;
      }
      if (listed !== null && !listed.has(e.channel)) this.#pending.channels = true;
      // An empty board has no channel selected yet; the reloaded list selects one.
      if (channels.state === "ready" && channel === null) this.#pending.channels = true;
      if (channel !== null && isUnder(e.channel, channel)) this.#pending.threads = true;
      if (threadId !== null && e.thread_id === threadId) this.#pending.thread = true;
      if (e.seq <= (this.#seen.get(e.channel) ?? 0)) continue;
      this.#seen.set(e.channel, e.seq);
      const inView = this.#viewing && channel !== null && isUnder(e.channel, channel);
      if (inView || e.actor === this.#me) continue;
      unread ??= { ...this.#s.unread };
      unread[e.channel] = (unread[e.channel] ?? 0) + 1;
    }
    if (unread !== null) this.#set({ unread });
    const p = this.#pending;
    if ((p.channels || p.threads || p.thread) && this.#flush === null) {
      this.#flush = this.#timers.setTimeout(() => this.#reload(), COALESCE_MS);
    }
  }

  /** Runs the reloads the last burst of events called for, once each. */
  #reload(): void {
    this.#flush = null;
    if (this.#disposed) return;
    const p = this.#pending;
    this.#pending = nothingPending();
    if (p.channels) void this.loadChannels("quiet");
    if (p.threads) void this.#reloadThreads();
    if (p.thread) void this.loadThread("quiet");
  }

  /**
   * Reloads the first page of the selected channel's threads quietly and merges it by thread id
   * with what is listed: the page's threads first (newest activity), then the rest as they were.
   */
  async #reloadThreads(): Promise<void> {
    const channel = this.#s.channel;
    if (channel === null) return;
    const gen = this.#threadsGen;
    const live = ++this.#liveThreadsGen;
    let page: ThreadSummary[];
    try {
      page = await this.api.threads(this.board, channel, { limit: THREAD_PAGE });
    } catch (error) {
      if (gen === this.#threadsGen && live === this.#liveThreadsGen) this.#set({ threads: failed(this.#s.threads, error, "quiet") });
      return;
    }
    if (gen !== this.#threadsGen || live !== this.#liveThreadsGen || this.#disposed) return;
    const now = this.#s.threads;
    const fresh = new Set(page.map((t) => t.thread_id));
    const rest = now?.state === "ready" ? now.value.filter((t) => !fresh.has(t.thread_id)) : [];
    this.#set({ threads: ready([...page, ...rest]), moreThreads: this.#s.moreThreads || page.length === THREAD_PAGE });
  }

  /** Stops reacting: a pending reload is cancelled and later events are ignored. */
  dispose(): void {
    this.#disposed = true;
    if (this.#flush !== null) this.#timers.clearTimeout(this.#flush);
    this.#flush = null;
  }
}
