// src/api-errors.ts
var ApiError = class extends Error {
  constructor(kind, status) {
    super(status === 0 ? kind : `${kind} (HTTP ${status})`);
    this.kind = kind;
    this.status = status;
    this.name = "ApiError";
  }
  kind;
  status;
};
var Unauthorized = class extends ApiError {
  constructor() {
    super("unauthorized", 401);
  }
};
var Forbidden = class extends ApiError {
  constructor() {
    super("forbidden", 403);
  }
};
var NotFound = class extends ApiError {
  constructor() {
    super("not_found", 404);
  }
};
var RateLimited = class extends ApiError {
  /** `retryAfterS`: the server's Retry-After in seconds, when it sent one. */
  constructor(retryAfterS = null) {
    super("rate_limited", 429);
    this.retryAfterS = retryAfterS;
  }
  retryAfterS;
};
var Conflict = class extends ApiError {
  constructor(kind = "conflict") {
    super(kind, 409);
  }
};
var BoardArchived = class extends Conflict {
  constructor() {
    super("board_archived");
  }
};
var BadRequest = class extends ApiError {
  constructor(status, kind = "bad_request") {
    super(kind, status);
  }
};
var InvalidInput = class extends BadRequest {
  constructor(detail) {
    super(400, "invalid_input");
    this.detail = detail;
  }
  detail;
};
var TooLarge = class extends BadRequest {
  constructor() {
    super(413, "too_large");
  }
};
var InvalidCursor = class extends ApiError {
  constructor() {
    super("invalid_cursor", 400);
  }
};
var Network = class extends ApiError {
  constructor() {
    super("network", 0);
  }
};
function errorFor(status) {
  switch (status) {
    case 401:
      return new Unauthorized();
    case 403:
      return new Forbidden();
    case 404:
      return new NotFound();
    case 409:
      return new Conflict();
    case 413:
      return new TooLarge();
    case 429:
      return new RateLimited();
    default:
      return status >= 400 && status < 500 ? new BadRequest(status) : new ApiError("bad_response", status);
  }
}

// src/api-wire.ts
var KINDS = ["human", "agent", "bridge"];
var ROLES = ["admin", "member", "bridge"];
var isKind = (v) => typeof v === "string" && KINDS.includes(v);
var isRole = (v) => typeof v === "string" && ROLES.includes(v);
var isObject = (v) => typeof v === "object" && v !== null && !Array.isArray(v);
function isWhoAmI(v) {
  return isObject(v) && typeof v.principal === "string" && typeof v.kind === "string" && (v.board === null || typeof v.board === "string") && (v.role === null || typeof v.role === "string") && typeof v.instance_admin === "boolean" && (v.mode === void 0 || v.mode === "local" || v.mode === "network");
}
function isScope(v) {
  return isObject(v) && (typeof v.board === "string" || v.instance === true);
}
function isSessionInfo(v) {
  return isObject(v) && typeof v.principal === "string" && isKind(v.kind) && (v.role === null || isRole(v.role)) && isScope(v.scope) && typeof v.csrf === "string" && v.csrf.length > 0 && typeof v.expires_at_ms === "number";
}
var isLabel = (v) => isObject(v) && typeof v.key === "string" && typeof v.value === "string";
function isMessage(v) {
  return isObject(v) && typeof v.id === "string" && typeof v.board === "string" && typeof v.channel === "string" && typeof v.thread_id === "string" && typeof v.author === "string" && (v.author_kind === void 0 || isKind(v.author_kind)) && typeof v.text === "string" && Array.isArray(v.labels) && v.labels.every(isLabel) && typeof v.at_ms === "number" && typeof v.seq === "number";
}
function isThread(v) {
  return isObject(v) && isMessage(v.root) && Array.isArray(v.replies) && v.replies.every(isMessage);
}
function isThreadSummary(v) {
  return isObject(v) && typeof v.thread_id === "string" && typeof v.channel === "string" && typeof v.root_text_preview === "string" && typeof v.reply_count === "number" && typeof v.last_at_ms === "number";
}
function isChannelSummary(v) {
  return isObject(v) && typeof v.path === "string" && typeof v.thread_count === "number" && typeof v.last_seq === "number";
}
function isEvent(v) {
  return isObject(v) && typeof v.seq === "number" && typeof v.cursor === "string" && typeof v.kind === "string" && typeof v.actor === "string" && typeof v.message_id === "string" && typeof v.thread_id === "string" && typeof v.channel === "string" && typeof v.at_ms === "number";
}
var isPosted = (v) => isObject(v) && isMessage(v.message) && isEvent(v.event) && typeof v.replayed === "boolean";
var isBoardInfo = (v) => isObject(v) && typeof v.id === "string" && typeof v.archived === "boolean" && typeof v.created_at_ms === "number";
var isEventsBody = (v) => isObject(v) && Array.isArray(v.events) && v.events.every(isEvent) && (v.cursor === null || typeof v.cursor === "string") && typeof v.timed_out === "boolean";
var isChannelsBody = (v) => isObject(v) && Array.isArray(v.threads) && v.threads.every(isThreadSummary);
var isChannelListBody = (v) => isObject(v) && Array.isArray(v.channels) && v.channels.every(isChannelSummary);
function isJoinResponse(v) {
  return isObject(v) && typeof v.token === "string" && v.token.length > 0 && typeof v.board === "string" && isRole(v.role) && isKind(v.kind) && typeof v.expires_at_ms === "number";
}

// src/api.ts
function retryAfter(response) {
  const raw = response.headers.get("retry-after");
  return raw !== null && /^\d+$/.test(raw.trim()) ? Number(raw.trim()) : null;
}
async function errorDetail(response) {
  try {
    const body = await response.json();
    const error = isObject(body) && isObject(body.error) ? body.error : null;
    return {
      code: error !== null && typeof error.code === "string" ? error.code : null,
      message: error !== null && typeof error.message === "string" ? error.message : null
    };
  } catch {
    return { code: null, message: null };
  }
}
async function refusal(response) {
  const { status } = response;
  if (status === 429) return new RateLimited(retryAfter(response));
  const { code, message } = await errorDetail(response);
  if (status === 400 && code === "invalid_cursor") return new InvalidCursor();
  if (status === 400 && code === "invalid_input" && message !== null) return new InvalidInput(message);
  if (status === 409 && code === "board_archived") return new BoardArchived();
  return errorFor(status);
}
function query(params) {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== void 0) q.set(k, String(v));
  const s = q.toString();
  return s === "" ? "" : `?${s}`;
}
var boardPath = (board) => `/v1/boards/${encodeURIComponent(board)}`;
var Api = class {
  #base;
  #fetch;
  /** The request token of the current session, from the last sign-in or `session()`. */
  #csrf = null;
  /**
   * Called once when a session this client held ends under it: any call answered 401 while a
   * request token is held. Every screen and every later call (reads, waits, posts) is covered
   * without wrapping. A 401 with no session held (a refused token at sign-in) does not call it.
   */
  onSessionEnded = null;
  constructor(base = "", fetchFn = (input2, init) => fetch(input2, init)) {
    this.#base = base;
    this.#fetch = fetchFn;
  }
  /** Who the caller is. A 401 means network mode with no session. */
  async whoami() {
    return this.#call("GET", "/v1/whoami", isWhoAmI);
  }
  /** Trades `token` for a session cookie (set by the server) and keeps the request token. */
  async startSession(token) {
    const info = await this.#call("POST", "/v1/session", isSessionInfo, { body: { token } });
    this.#csrf = info.csrf;
    return info;
  }
  /** The current session, with a fresh request token, which is kept for later writes. */
  async session() {
    const info = await this.#call("GET", "/v1/session", isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }
  /**
   * Ends the current session on the server; the server clears the cookie. The request token is
   * forgotten only once the server has ended the session: after a failure that leaves it open (no
   * answer, a 5xx) it is kept, so a retry and any other write still send it.
   */
  async endSession() {
    await this.#call("DELETE", "/v1/session", null);
    this.#csrf = null;
  }
  /** Redeems an invite for a new member called `name` and a token, returned once. */
  async join(invite, name) {
    return this.#call("POST", "/v1/join", isJoinResponse, { body: { invite, name } });
  }
  /** The channels of `board` that hold a thread, in the server's order. */
  async channelList(board, options = {}) {
    const path = `${boardPath(board)}/channel-list${query({ prefix: options.prefix, limit: options.limit })}`;
    return (await this.#call("GET", path, isChannelListBody)).channels;
  }
  /**
   * The threads of every channel under `prefix` (whole path segments), most recent first.
   * `before` is the id of the last thread of the previous page.
   */
  async threads(board, prefix, options = {}) {
    const path = `${boardPath(board)}/channels${query({ prefix, limit: options.limit, before: options.before })}`;
    return (await this.#call("GET", path, isChannelsBody)).threads;
  }
  /** One thread: its root and its replies in log order. */
  async thread(board, id) {
    return this.#call("GET", `${boardPath(board)}/threads/${encodeURIComponent(id)}`, isThread);
  }
  /** The board itself: whether it is archived (it then takes no posts; reads still work). */
  async board(board) {
    return this.#call("GET", boardPath(board), isBoardInfo);
  }
  /** Starts a new thread in `channel` (which need not exist yet: a channel exists once it has a thread). */
  async post(board, content, options) {
    return this.#send(board, { channel: content.channel, text: content.text, labels: content.labels }, options);
  }
  /** Replies in thread `thread`. */
  async reply(board, content, options) {
    return this.#send(board, { thread: content.thread, text: content.text, labels: content.labels }, options);
  }
  /** A post: 201 for a new message, 200 when the server replays an earlier one with the same key. */
  async #send(board, body, options) {
    const headers = { "idempotency-key": options.key };
    if (options.as !== void 0 && options.as !== null) headers["x-stigmer-as"] = options.as;
    return this.#call("POST", `${boardPath(board)}/messages`, isPosted, { body, headers });
  }
  /**
   * Board events after a position (ADR 0005): `after` a cursor, `fromNow` (after the head as
   * the server reads it when the request arrives), or neither (from the beginning). With
   * `timeoutS` above zero the server holds the request until an event lands or the time is up;
   * such a request takes one of the server's wait slots, and a 429 means they are all taken.
   */
  async events(board, options) {
    const params = { after: options.after, from_now: options.fromNow === true ? "true" : void 0, timeout_s: options.timeoutS };
    return this.#call("GET", `${boardPath(board)}/events${query(params)}`, isEventsBody, options.signal === void 0 ? {} : { signal: options.signal });
  }
  async #call(method, path, check, options = {}) {
    const headers = { accept: "application/json", ...options.headers };
    if (method !== "GET" && this.#csrf !== null) headers["x-stigmer-csrf"] = this.#csrf;
    const init = { method, headers, credentials: "same-origin", redirect: "error", cache: "no-store" };
    if (options.signal !== void 0) init.signal = options.signal;
    if (options.body !== void 0) {
      headers["content-type"] = "application/json";
      init.body = JSON.stringify(options.body);
    }
    let response;
    try {
      response = await this.#fetch(`${this.#base}${path}`, init);
    } catch {
      throw new Network();
    }
    if (response.status === 401 && this.#csrf !== null) {
      this.#csrf = null;
      this.onSessionEnded?.();
    }
    if (!response.ok) throw await refusal(response);
    if (check === null) return void 0;
    let parsed;
    try {
      parsed = await response.json();
    } catch {
      throw new ApiError("bad_response", response.status);
    }
    if (!check(parsed)) throw new ApiError("bad_response", response.status);
    return parsed;
  }
};

// src/local-name.ts
var LOCAL_NAME_KEY = "stigmer.localName";
var MAX_NAME_CHARS = 64;
var NAME = /^[a-z0-9._-]+$/;
function isValidName(name) {
  return name.length >= 1 && name.length <= MAX_NAME_CHARS && NAME.test(name);
}
function defaultStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}
function loadLocalName(storage = defaultStorage()) {
  if (storage === null) return null;
  let saved;
  try {
    saved = storage.getItem(LOCAL_NAME_KEY);
  } catch {
    return null;
  }
  return saved !== null && isValidName(saved) ? saved : null;
}
function saveLocalName(name, storage = defaultStorage()) {
  if (!isValidName(name)) throw new Error("not a valid name");
  if (storage === null) return;
  try {
    storage.setItem(LOCAL_NAME_KEY, name);
  } catch {
  }
}

// src/messages.ts
var MESSAGES = {
  unreachable: "Could not reach the server.",
  tooManyAttempts: "Too many attempts. Wait a minute and try again.",
  sessionEnded: "Your session ended. Sign in again.",
  notUnderstood: "The server's answer was not understood.",
  serverAnswered: (status) => `The server answered ${status}.`,
  tokenRefused: "That token is not valid, has expired or was revoked.",
  tokenEmpty: "Paste your token first.",
  signInFailed: "Sign-in did not work. Try again.",
  signOutFailed: "Sign-out did not work. Try again.",
  inviteRefused: "That invite did not work.",
  inviteEmpty: "Paste your invite first.",
  nameTaken: "That name is already taken on this board. Choose another name.",
  joinLocalMode: "This server runs in local mode, where there is nothing to join. Reload the page.",
  tokenSaveNow: "Save this token now. It is shown once.",
  copied: "Copied",
  copyFailed: "Copy did not work. Select the token and copy it yourself.",
  sessionNotStarted: "The session did not start. Keep the token and try again, or sign in with it later.",
  namePrompt: "Choose the name your messages are posted under",
  nameHint: `Lowercase letters, digits, dots, underscores and hyphens, up to ${MAX_NAME_CHARS} characters.`,
  nameInvalid: `Choose a name of lowercase letters, digits, dots, underscores or hyphens, up to ${MAX_NAME_CHARS} characters.`,
  boardsLater: "Boards are chosen in a later step. Sign in with a board's token to read it.",
  loading: "Loading...",
  refreshing: "Refreshing...",
  noChannels: "No channels yet. Messages posted to this board appear here.",
  noThreads: "No threads in this channel yet.",
  chooseChannel: "Select a channel to see its threads.",
  chooseThread: "Select a thread to read it.",
  channelsFailed: "Could not load channels. Try again.",
  threadsFailed: "Could not load threads. Try again.",
  moreThreadsFailed: "Could not load more threads. Try again.",
  threadFailed: "Could not load this thread. Try again.",
  boardNotFound: "This board was not found, or you cannot see it.",
  threadNotFound: "This thread was not found, or you cannot see it.",
  boardForbidden: "You do not have permission to read this board.",
  slowDown: "Too many requests. Wait a moment and try again.",
  unreachableRetry: "Could not reach the server. Check the connection and try again.",
  live: "live",
  reconnecting: "reconnecting",
  limited: "paused: too many open waits",
  stopped: "Live updates stopped",
  stoppedForbidden: "You no longer have permission to read this board.",
  stoppedNotFound: "This board was not found, or you cannot see it.",
  stoppedOther: "Live updates stopped. Try again.",
  limitedHint: "The server is holding as many live connections as it allows. The board still works: Refresh shows new messages, and Retry tries live updates again."
};

// src/session.ts
function modeOf(who) {
  if (who.mode !== void 0) return who.mode;
  return who.board === null && !who.instance_admin ? "local" : "network";
}
function meOf(info) {
  const me = { principal: info.principal, kind: info.kind, role: info.role, scope: "instance" };
  if ("board" in info.scope) {
    me.scope = "board";
    me.board = info.scope.board;
  }
  return me;
}
function networkState(info) {
  return { mode: "network", me: meOf(info) };
}
function localState(name) {
  return { mode: "local", me: { principal: name, role: null, scope: "instance" } };
}
var SessionStore = class {
  constructor(api) {
    this.api = api;
    api.onSessionEnded = () => this.#set({ kind: "signed-out", notice: MESSAGES.sessionEnded });
  }
  api;
  #phase = { kind: "loading" };
  #listeners = /* @__PURE__ */ new Set();
  /** The server's mode, once known: a 401 from whoami means network mode. */
  #mode = null;
  get phase() {
    return this.#phase;
  }
  /** The server's mode, or null before the first answer. */
  get mode() {
    return this.#mode;
  }
  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn) {
    this.#listeners.add(fn);
    return () => this.#listeners.delete(fn);
  }
  #set(phase) {
    this.#phase = phase;
    for (const fn of this.#listeners) fn(phase);
  }
  /** Asks the server who the page is and moves to the matching phase. Never throws. */
  async load() {
    let who;
    try {
      who = await this.api.whoami();
    } catch (err) {
      if (err instanceof Unauthorized) {
        this.#mode = "network";
        this.#set({ kind: "signed-out", notice: null });
      } else {
        this.#set({ kind: "error", message: loadError(err) });
      }
      return;
    }
    this.#mode = modeOf(who);
    if (this.#mode === "local") {
      const name = loadLocalName();
      this.#set(name === null ? { kind: "local-name", current: null } : { kind: "signed-in", state: localState(name) });
      return;
    }
    try {
      this.#set({ kind: "signed-in", state: networkState(await this.api.session()) });
    } catch (err) {
      if (err instanceof Unauthorized) this.#set({ kind: "signed-out", notice: null });
      else this.#set({ kind: "error", message: loadError(err) });
    }
  }
  /** Starts a session with `token`. Errors are thrown to the screen; the token is not kept. */
  async signIn(token) {
    const info = await this.api.startSession(token);
    this.#set({ kind: "signed-in", state: networkState(info) });
  }
  /** Redeems an invite; the caller shows the token once, then signs in with it. */
  async join(invite, name) {
    return this.api.join(invite, name);
  }
  /** Network mode: ends the session on the server. Local mode: asks for a name again. */
  async signOut() {
    const phase = this.#phase;
    if (phase.kind === "signed-in" && phase.state.mode === "local") {
      this.#set({ kind: "local-name", current: phase.state.me?.principal ?? null });
      return;
    }
    try {
      await this.api.endSession();
    } catch (err) {
      if (err instanceof Unauthorized) return;
      throw err;
    }
    this.#set({ kind: "signed-out", notice: null });
  }
  /** Local mode: checks and saves the name, then shows the board. Throws on an invalid name. */
  setLocalName(name) {
    saveLocalName(name);
    this.#set({ kind: "signed-in", state: localState(name) });
  }
  /** Network mode: asks the server whether the session still holds (on returning to the page). */
  async check() {
    const phase = this.#phase;
    if (phase.kind !== "signed-in" || phase.state.mode !== "network") return;
    try {
      this.#set({ kind: "signed-in", state: networkState(await this.api.session()) });
    } catch {
    }
  }
};
function loadError(err) {
  if (err instanceof Network) return MESSAGES.unreachable;
  if (err instanceof ApiError && (err.status < 200 || err.status > 299)) return MESSAGES.serverAnswered(err.status);
  return MESSAGES.notUnderstood;
}

// src/dom.ts
var TAGS = /* @__PURE__ */ new Set([
  "div",
  "span",
  "p",
  "h1",
  "h2",
  "h3",
  "h4",
  "ul",
  "ol",
  "li",
  "button",
  "input",
  "textarea",
  "select",
  "option",
  "label",
  "strong",
  "em",
  "code",
  "pre",
  "small",
  "section",
  "nav",
  "header",
  "footer",
  "main",
  "aside"
]);
var ATTRIBUTES = /* @__PURE__ */ new Set([
  "class",
  "id",
  "type",
  "value",
  "placeholder",
  "disabled",
  "title",
  "role",
  "tabindex",
  "for",
  "name",
  "rows",
  "cols",
  "min",
  "max",
  "readonly",
  "autocomplete",
  "spellcheck",
  "autocapitalize"
]);
var PREFIXED = /^(aria|data)-[a-z0-9]+(-[a-z0-9]+)*$/;
var IDENTIFIER = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;
var CLOBBERING = /* @__PURE__ */ new Set(["location", "document", "window", "cookie", "body", "forms", "attributes"]);
var SCRIPT_URL = /^[\s\x00-\x1f]*javascript:/i;
function checkAttribute(name, value) {
  const lower = name.toLowerCase();
  if (!ATTRIBUTES.has(lower) && !PREFIXED.test(lower)) {
    throw new Error(`h: attribute ${name} is not allowed`);
  }
  if (lower === "id" || lower === "name") {
    if (!IDENTIFIER.test(value) || CLOBBERING.has(value.toLowerCase())) {
      throw new Error(`h: this ${lower} value is not allowed`);
    }
  }
  if (SCRIPT_URL.test(value)) {
    throw new Error("h: a script URL value is not allowed");
  }
}
function setAttr(el, name, value) {
  checkAttribute(name, value);
  el.setAttribute(name.toLowerCase(), value);
}
function h(tag, props = null, ...children) {
  const name = tag.toLowerCase();
  if (!TAGS.has(name)) {
    throw new Error(`h: <${tag}> is not allowed`);
  }
  const el = document.createElement(name);
  for (const [attr, value] of Object.entries(props ?? {})) {
    checkAttribute(attr, value);
    el.setAttribute(attr.toLowerCase(), value);
  }
  for (const child of children) {
    el.append(typeof child === "string" ? document.createTextNode(child) : child);
  }
  return el;
}

// src/env.ts
var NARROW_QUERY = "(max-width: 820px)";
var LIVE_TUNING = { chunkSeconds: 25, backoff: { minMs: 1e3, maxMs: 3e4 } };
var realTimers = {
  setTimeout: (fn, ms) => globalThis.setTimeout(fn, ms),
  clearTimeout: (id) => globalThis.clearTimeout(id)
};
function visibilityOf(doc) {
  return {
    hidden: () => doc.visibilityState === "hidden",
    subscribe(fn) {
      doc.addEventListener("visibilitychange", fn);
      return () => doc.removeEventListener("visibilitychange", fn);
    }
  };
}
function mediaWatch(query2) {
  const list = globalThis.matchMedia?.(query2);
  if (list === void 0) return { matches: () => false, subscribe: () => () => {
  } };
  return {
    matches: () => list.matches,
    subscribe(fn) {
      list.addEventListener("change", fn);
      return () => list.removeEventListener("change", fn);
    }
  };
}
function browserEnv(doc, over = {}) {
  return {
    timers: over.timers ?? realTimers,
    visibility: over.visibility !== void 0 ? over.visibility : doc === void 0 ? null : visibilityOf(doc),
    narrow: over.narrow ?? mediaWatch(NARROW_QUERY),
    live: over.live ?? LIVE_TUNING
  };
}

// src/ui/parts.ts
function brand() {
  return h("span", { class: "brand" }, h("span", { class: "brand-mark", "aria-hidden": "true" }), "stigmer");
}
function heading(title, props = {}) {
  return h("h1", { id: "screen-title", tabindex: "-1", ...props }, title);
}
function panel(title, ...children) {
  return h(
    "section",
    { class: "panel", "aria-labelledby": "screen-title" },
    h("div", { class: "panel-brand" }, brand()),
    title,
    ...children
  );
}
var hintId = (id) => `${id}-hint`;
function input(id, type, options = {}) {
  const props = {
    id,
    name: id,
    type,
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off"
  };
  if (options.withHint === true) props["aria-describedby"] = hintId(id);
  if (options.readOnly === true) props.readonly = "";
  return h("input", props);
}
function field(label, control, hint) {
  const parts = [h("label", { for: control.id }, label), control];
  if (hint !== void 0) parts.push(h("p", { id: hintId(control.id), class: "hint" }, hint));
  return h("div", { class: "field" }, ...parts);
}
function alertLine() {
  return h("p", { class: "error", role: "alert" });
}
function button(label, onClick, kind = "primary") {
  const el = h("button", { type: "button", class: `button ${kind}` }, label);
  el.addEventListener("click", onClick);
  return el;
}
function onEnter(control, fn) {
  control.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      fn();
    }
  });
}
function readError(err, fallback, notFound = MESSAGES.boardNotFound) {
  if (err instanceof NotFound) return { text: notFound, retry: false };
  if (err instanceof Forbidden) return { text: MESSAGES.boardForbidden, retry: false };
  if (err instanceof Unauthorized) return { text: MESSAGES.sessionEnded, retry: false };
  if (err instanceof RateLimited) return { text: MESSAGES.slowDown, retry: true };
  if (err instanceof Network) return { text: MESSAGES.unreachableRetry, retry: true };
  return { text: fallback, retry: true };
}
async function busy(buttons, work) {
  if (buttons.some((b) => b.disabled)) return;
  for (const b of buttons) b.disabled = true;
  try {
    await work();
  } finally {
    for (const b of buttons) b.disabled = false;
  }
}

// src/ui/join.ts
function joinError(err, store) {
  if (err instanceof Conflict) return store.mode === "network" ? MESSAGES.nameTaken : MESSAGES.joinLocalMode;
  if (err instanceof RateLimited) return MESSAGES.tooManyAttempts;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.inviteRefused;
}
function expiryDate(ms) {
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? "an unknown date" : date.toISOString().slice(0, 10);
}
function joinScreen(store, onBack, onJoined) {
  const invite = input("invite", "password");
  const name = input("join-name", "text", { withHint: true });
  const error = alertLine();
  const submit = async () => {
    const secret = invite.value.trim();
    const chosen = name.value.trim();
    if (!isValidName(chosen)) {
      error.textContent = MESSAGES.nameInvalid;
      name.focus();
      return;
    }
    if (secret === "") {
      error.textContent = MESSAGES.inviteEmpty;
      invite.focus();
      return;
    }
    error.textContent = "";
    try {
      const joined = await store.join(secret, chosen);
      invite.value = "";
      onJoined(joined, chosen);
    } catch (err) {
      error.textContent = joinError(err, store);
      if (err instanceof Conflict && store.mode === "network") {
        name.focus();
        return;
      }
      invite.value = "";
      invite.focus();
    }
  };
  const join = button("Join", () => void busy([join], submit));
  onEnter(invite, () => void busy([join], submit));
  onEnter(name, () => void busy([join], submit));
  const root2 = panel(
    heading("Join a board"),
    h("p", { class: "lede" }, "Paste the invite you were given, as text, and choose your name on the board."),
    error,
    field("Invite", invite),
    field("Your name", name, MESSAGES.nameHint),
    h("div", { class: "actions" }, join),
    h("p", { class: "aside" }, button("Back to sign in", onBack, "link"))
  );
  return { root: root2, focus: invite };
}
function tokenScreen(store, joined, name, copy) {
  const box = input("new-token", "text", { readOnly: true });
  box.value = joined.token;
  const status = h("span", { class: "copied", role: "status" });
  const error = alertLine();
  const copyButton = button(
    "Copy",
    () => void copy(box.value).then(
      () => {
        status.textContent = MESSAGES.copied;
      },
      () => {
        status.textContent = "";
        error.textContent = MESSAGES.copyFailed;
      }
    ),
    "plain"
  );
  const proceed = async () => {
    error.textContent = "";
    try {
      await store.signIn(box.value);
      box.value = "";
    } catch {
      error.textContent = MESSAGES.sessionNotStarted;
    }
  };
  const continueButton = button("Continue", () => void busy([continueButton], proceed));
  const title = heading(`Welcome to ${joined.board}`);
  const root2 = panel(
    title,
    h("p", { class: "lede" }, `You joined board ${joined.board} as ${name} (${joined.kind}, ${joined.role}).`),
    h("p", { class: "warning" }, MESSAGES.tokenSaveNow),
    h("p", { class: "hint" }, `Use it to sign in again and with the command line. It expires on ${expiryDate(joined.expires_at_ms)}.`),
    error,
    field("Your token", box),
    h("div", { class: "actions" }, copyButton, status),
    h("div", { class: "actions" }, continueButton)
  );
  return { root: root2, focus: title };
}

// src/ui/name.ts
function nameScreen(store, current) {
  const name = input("local-name", "text", { withHint: true });
  if (current !== null) name.value = current;
  const error = alertLine();
  const submit = async () => {
    try {
      store.setLocalName(name.value.trim());
    } catch {
      error.textContent = MESSAGES.nameInvalid;
      name.focus();
    }
  };
  const save = button("Continue", () => void busy([save], submit));
  onEnter(name, () => void busy([save], submit));
  const root2 = panel(
    heading(MESSAGES.namePrompt),
    h("p", { class: "lede" }, "This server runs in local mode, for this machine only, so there is no sign-in. Your name is kept in this browser."),
    error,
    field("Name", name, MESSAGES.nameHint),
    h("div", { class: "actions" }, save)
  );
  return { root: root2, focus: name };
}

// src/board.ts
var THREAD_PAGE = 50;
var COALESCE_MS = 200;
var loading = { state: "loading" };
function begin(previous, keep) {
  if (keep === false || previous?.state !== "ready") return loading;
  return keep === "quiet" ? previous : { state: "ready", value: previous.value, refreshing: true };
}
function failed(now, error, keep = false) {
  if (now?.state === "ready" && keep === "quiet") return now;
  return now?.state === "ready" ? { state: "ready", value: now.value, refreshing: false, refreshError: error } : { state: "failed", error };
}
var nothingPending = () => ({ channels: false, threads: false, thread: false });
var ready = (value) => ({ state: "ready", value, refreshing: false });
var isUnder = (channel, path) => channel === path || channel.startsWith(`${path}/`);
function mergeThreads(listed, page) {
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
var BoardState = class {
  constructor(api, board, options = {}) {
    this.api = api;
    this.board = board;
    this.#me = options.me ?? null;
    this.#timers = options.timers ?? realTimers;
  }
  api;
  board;
  #s = {
    channels: loading,
    channel: null,
    threads: null,
    moreThreads: false,
    more: { state: "idle" },
    threadId: null,
    threadChannel: null,
    thread: null,
    unread: {}
  };
  #listeners = /* @__PURE__ */ new Set();
  #channelsGen = 0;
  #threadsGen = 0;
  #threadGen = 0;
  /** Orders quiet thread-list reloads among themselves. */
  #liveThreadsGen = 0;
  /** The person's own name: their events are never unread. */
  #me;
  #timers;
  /** The highest seq counted or seen per channel. */
  #seen = /* @__PURE__ */ new Map();
  /** Whether the selected channel's threads or the conversation are in view. */
  #viewing = true;
  #pending = nothingPending();
  #flush = null;
  #disposed = false;
  get snapshot() {
    return this.#s;
  }
  /** Calls `fn` on every change; returns a function that stops it. */
  subscribe(fn) {
    this.#listeners.add(fn);
    return () => this.#listeners.delete(fn);
  }
  #set(patch) {
    this.#s = { ...this.#s, ...patch };
    for (const fn of this.#listeners) fn(this.#s);
  }
  /**
   * Loads the channel list (`keep`: showing the old one meanwhile). The selected channel stays
   * when it is still listed; otherwise the first channel is selected. Never throws.
   */
  async loadChannels(keep = false) {
    const gen = ++this.#channelsGen;
    this.#set({ channels: begin(this.#s.channels, keep) });
    let channels;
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
    if (first === void 0) {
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
  async selectChannel(path) {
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
  async loadThreads(keep = false) {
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
  async loadMoreThreads() {
    const { channel, threads, moreThreads, more } = this.#s;
    if (channel === null || threads?.state !== "ready" || threads.refreshing || !moreThreads || more.state === "loading") return;
    const last = threads.value.at(-1);
    if (last === void 0) return;
    const gen = this.#threadsGen;
    this.#set({ more: { state: "loading" } });
    try {
      const page = await this.api.threads(this.board, channel, { limit: THREAD_PAGE, before: last.thread_id });
      if (gen !== this.#threadsGen) return;
      const now = this.#s.threads;
      this.#set({
        threads: ready(mergeThreads(now?.state === "ready" ? now.value : threads.value, page)),
        moreThreads: page.length === THREAD_PAGE,
        more: { state: "idle" }
      });
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ more: { state: "failed", error } });
    }
  }
  /** Opens thread `id` of `channel` and loads it. Never throws. */
  async openThread(id, channel) {
    this.#set({ threadId: id, threadChannel: channel, thread: null });
    await this.loadThread();
  }
  /** Loads the open thread (`keep`: showing the old one meanwhile). */
  async loadThread(keep = false) {
    const id = this.#s.threadId;
    if (id === null) return;
    const gen = ++this.#threadGen;
    this.#set({ thread: begin(this.#s.thread, keep) });
    try {
      const thread = await this.api.thread(this.board, id);
      if (gen === this.#threadGen) this.#set({ thread: ready(thread), threadChannel: thread.root.channel });
    } catch (error) {
      if (gen === this.#threadGen) this.#set({ thread: failed(this.#s.thread, error, keep) });
    }
  }
  /** Reloads the channel list, the selected channel's threads and the open thread, keeping what is shown meanwhile. */
  async refresh() {
    await Promise.all([this.loadChannels(true), this.loadThreads(true), this.loadThread(true)]);
  }
  /**
   * Whether the selected channel's threads or the conversation are in view (the narrow layout
   * shows one pane at a time). Coming into view marks the selected channel's events seen.
   */
  setViewing(viewing) {
    if (this.#viewing === viewing) return;
    this.#viewing = viewing;
    const channel = this.#s.channel;
    if (viewing && channel !== null) this.#set({ unread: this.#unreadSeenUnder(channel) });
  }
  /** The unread counts with every channel under `path` cleared. */
  #unreadSeenUnder(path) {
    const next = {};
    for (const [channel, n] of Object.entries(this.#s.unread)) if (!isUnder(channel, path)) next[channel] = n;
    return next;
  }
  /** Takes in live events: counts unread ones and schedules the reloads they call for. */
  applyEvents(events) {
    if (this.#disposed) return;
    const { channels, channel, threadId } = this.#s;
    const listed = channels.state === "ready" ? new Set(channels.value.map((c) => c.path)) : null;
    let unread = null;
    for (const e of events) {
      if (listed !== null && !listed.has(e.channel)) this.#pending.channels = true;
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
  #reload() {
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
  async #reloadThreads() {
    const channel = this.#s.channel;
    if (channel === null) return;
    const gen = this.#threadsGen;
    const live = ++this.#liveThreadsGen;
    let page;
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
  dispose() {
    this.#disposed = true;
    if (this.#flush !== null) this.#timers.clearTimeout(this.#flush);
    this.#flush = null;
  }
};

// src/live.ts
var PROBE_SECONDS = 1;
var Live = class {
  constructor(api, board, handlers, env = {}) {
    this.api = api;
    this.board = board;
    this.handlers = handlers;
    const tuning = env.live ?? LIVE_TUNING;
    this.#chunkSeconds = tuning.chunkSeconds;
    this.#backoff = tuning.backoff;
    this.#timers = env.timers ?? realTimers;
    this.#visibility = env.visibility ?? null;
    this.#delayMs = this.#backoff.minMs;
  }
  api;
  board;
  handlers;
  #chunkSeconds;
  #backoff;
  #timers;
  #visibility;
  #start = { kind: "now" };
  #running = false;
  #stopped = false;
  /** Hidden: nothing is in flight until the page is shown again. */
  #paused = false;
  #status = null;
  #reason = void 0;
  #delayMs;
  #request = null;
  #pinRequest = null;
  #timer = null;
  #unsubscribe = null;
  /** Bumped whenever what is in flight is abandoned; an answer for an older run is dropped. */
  #run = 0;
  /** The last status reported, or null before the first answer. */
  get status() {
    return this.#status;
  }
  /**
   * Reads the board's position once, without waiting, and makes every later request resume after
   * it: ADR 0005's order is to read the position, then the board, then wait, so the page pins
   * before it reads its lists and nothing posted in between is missed. A read that does not wait
   * holds no wait slot, so this runs on a hidden page too. On an empty board the feed starts from
   * the beginning. After a failure the start is unchanged, and the loop's first read asks again.
   */
  async pin() {
    await this.#pin(this.#run);
  }
  async #pin(run) {
    if (this.#stopped) return;
    const request = new AbortController();
    this.#pinRequest = request;
    try {
      const answer = await this.api.events(this.board, { fromNow: true, timeoutS: 0, signal: request.signal });
      if (run === this.#run && !this.#stopped) this.#start = answer.cursor === null ? { kind: "beginning" } : { kind: "after", cursor: answer.cursor };
    } catch {
    } finally {
      if (this.#pinRequest === request) this.#pinRequest = null;
    }
  }
  /** Starts following the board. Calling it again, or after stop(), does nothing. */
  start() {
    if (this.#running || this.#stopped) return;
    this.#running = true;
    if (this.#visibility !== null) this.#unsubscribe = this.#visibility.subscribe(() => this.#visibilityChanged());
    this.#connect();
  }
  /** Stops for good: aborts the pending request and cancels any retry. No handler is called after. */
  stop() {
    this.#stopped = true;
    this.#running = false;
    this.#halt();
    this.#unsubscribe?.();
    this.#unsubscribe = null;
  }
  /**
   * Connects again now, from the last cursor: after "limited", or to skip a backoff delay. After
   * "stopped" it starts over with a new pin.
   */
  retry() {
    if (!this.#running) return;
    this.#delayMs = this.#backoff.minMs;
    if (this.#status === "stopped") void this.#restart();
    else this.#connect();
  }
  async #restart() {
    this.#halt();
    const run = this.#run;
    await this.#pin(run);
    if (run === this.#run && this.#running) this.#connect();
  }
  /** Abandons what is in flight: the request is aborted and a pending retry cancelled. */
  #halt() {
    this.#run++;
    this.#request?.abort();
    this.#request = null;
    this.#pinRequest?.abort();
    this.#pinRequest = null;
    if (this.#timer !== null) this.#timers.clearTimeout(this.#timer);
    this.#timer = null;
  }
  #connect() {
    this.#halt();
    this.#paused = this.#visibility?.hidden() ?? false;
    if (this.#paused) return;
    void this.#loop(this.#run);
  }
  #visibilityChanged() {
    if (!this.#running) return;
    if (this.#visibility?.hidden() === true) {
      this.#halt();
      this.#paused = true;
    } else if (this.#paused && this.#status !== "limited" && this.#status !== "stopped") {
      this.#connect();
    }
  }
  #setStatus(status, reason) {
    if (this.#status === status && this.#reason === reason) return;
    this.#status = status;
    this.#reason = reason;
    this.#call(() => this.handlers.onStatus(status, reason));
  }
  /**
   * Calls a handler. One that throws stops the feed, reported as "stopped" for an unknown reason;
   * what it threw (which could hold event data) goes nowhere.
   */
  #call(fn) {
    try {
      fn();
      return true;
    } catch {
      this.#halt();
      if (this.#status !== "stopped") {
        this.#status = "stopped";
        this.#reason = "error";
        try {
          this.handlers.onStatus("stopped", "error");
        } catch {
        }
      }
      return false;
    }
  }
  /** One read that does not wait, then waits, until `run` is abandoned or a request fails. */
  async #loop(run) {
    let timeoutS = 0;
    for (; ; ) {
      const start = this.#start;
      const request = new AbortController();
      this.#request = request;
      let answer;
      try {
        answer = await this.api.events(this.board, {
          ...start.kind === "after" ? { after: start.cursor } : {},
          ...start.kind === "now" ? { fromNow: true } : {},
          timeoutS,
          signal: request.signal
        });
      } catch (err) {
        if (run === this.#run) void this.#failed(err, run, timeoutS);
        return;
      }
      if (run !== this.#run) return;
      if (answer.cursor !== null) this.#start = { kind: "after", cursor: answer.cursor };
      else if (start.kind === "now") this.#start = { kind: "beginning" };
      this.#delayMs = this.#backoff.minMs;
      if (timeoutS > 0 || this.#status !== "limited") this.#setStatus("live");
      if (run !== this.#run) return;
      const events = answer.events;
      if (events.length > 0 && !this.#call(() => this.handlers.onEvents(events))) return;
      if (run !== this.#run) return;
      timeoutS = this.#status === "limited" ? PROBE_SECONDS : this.#chunkSeconds;
    }
  }
  async #failed(err, run, timeoutS) {
    this.#request = null;
    if (err instanceof Unauthorized) {
      this.#setStatus("stopped", "signed_out");
      return;
    }
    if (err instanceof RateLimited && timeoutS > 0) {
      this.#setStatus("limited");
      return;
    }
    if (err instanceof InvalidCursor) {
      this.#start = { kind: "now" };
      await this.#pin(run);
      if (run !== this.#run) return;
      this.handlers.onResync();
      if (this.#running && run === this.#run) this.#connect();
      return;
    }
    if (!retryable(err)) {
      this.#setStatus("stopped", err instanceof ApiError && err.status === 403 ? "forbidden" : err instanceof ApiError && err.status === 404 ? "not_found" : "error");
      return;
    }
    this.#setStatus("reconnecting");
    if (run !== this.#run) return;
    let delay = this.#delayMs;
    if (err instanceof RateLimited && err.retryAfterS !== null) delay = Math.min(err.retryAfterS * 1e3, this.#backoff.maxMs);
    else this.#delayMs = Math.min(delay * 2, this.#backoff.maxMs);
    this.#timer = this.#timers.setTimeout(() => {
      this.#timer = null;
      this.#connect();
    }, delay);
  }
};
function retryable(err) {
  return err instanceof Network || err instanceof RateLimited || err instanceof ApiError && err.status >= 500;
}

// src/text.ts
var FORMAT = /^\p{Cf}$/u;
function isEscaped(ch) {
  return needsEscape(ch, ch.codePointAt(0) ?? 0);
}
function needsEscape(ch, cp) {
  if (cp === 10 || cp === 9) return false;
  if (cp < 32 || cp >= 127 && cp <= 159) return true;
  if (cp === 8232 || cp === 8233) return true;
  if (cp >= 55296 && cp <= 57343) return true;
  if (cp >= 917504 && cp <= 917631) return true;
  return FORMAT.test(ch);
}
function displayText(raw) {
  const text = raw.replace(/\r\n/g, "\n");
  const out = [];
  for (const ch of text) {
    const cp = ch.codePointAt(0) ?? 0;
    out.push(needsEscape(ch, cp) ? "\\u{" + cp.toString(16) + "}" : ch);
  }
  return out.join("");
}

// src/ui/live-status.ts
function stopNote(reason) {
  if (reason === "forbidden") return MESSAGES.stoppedForbidden;
  if (reason === "not_found") return MESSAGES.stoppedNotFound;
  return MESSAGES.stoppedOther;
}
function liveIndicator(onRetry, fallback) {
  const text = h("span", { class: "live-text" });
  const pill = h("span", { class: "live-pill", "data-state": "none" }, h("span", { class: "live-dot", "aria-hidden": "true" }), text);
  const note2 = h("span", { class: "live-note" });
  const region = h("span", { class: "live-status", role: "status" }, pill, note2);
  const retry = button("Retry", onRetry, "plain");
  setAttr(retry, "class", "button plain live-retry");
  setAttr(retry, "aria-describedby", "live-hint");
  const hint = h("span", { id: "live-hint", class: "visually-hidden" }, MESSAGES.limitedHint);
  const root2 = h("span", { class: "live" }, region);
  const setText = (el, words) => {
    if (el.textContent !== words) el.textContent = words;
  };
  const withRetry = (on) => {
    if (on) {
      if (!root2.contains(retry)) root2.append(retry, hint);
      return;
    }
    if (!root2.contains(retry)) return;
    const focused = document.activeElement === retry;
    root2.replaceChildren(region);
    if (focused) fallback.focus();
  };
  return {
    root: root2,
    set(status, reason) {
      if (status === "stopped" && reason === "signed_out") {
        setAttr(pill, "data-state", "none");
        setText(text, "");
        setText(note2, "");
        withRetry(false);
        return;
      }
      setAttr(pill, "data-state", status);
      setText(text, MESSAGES[status]);
      setText(note2, status === "stopped" ? stopNote(reason) : "");
      setAttr(pill, "title", status === "limited" ? MESSAGES.limitedHint : "");
      withRetry(status === "limited" || status === "stopped");
    }
  };
}

// src/ui/format.ts
var DATE_TIME = new Intl.DateTimeFormat(void 0, { dateStyle: "medium", timeStyle: "short" });
var count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
function timeLabel(atMs) {
  const date = new Date(atMs);
  const valid = !Number.isNaN(date.getTime());
  return h("span", { class: "time", title: valid ? date.toISOString() : "" }, valid ? DATE_TIME.format(date) : "unknown time");
}

// src/ui/list.ts
function itemList(entries, spec) {
  const buttons = /* @__PURE__ */ new Map();
  const list = h(
    "ul",
    { class: "items" },
    ...entries.map((entry) => {
      const key = spec.key(entry);
      const props = { type: "button", class: `item ${spec.kind}` };
      if (key === spec.current) props["aria-current"] = "true";
      const button2 = h("button", props, ...spec.content(entry));
      button2.addEventListener("click", () => spec.onPick(entry));
      buttons.set(key, button2);
      return h("li", null, button2);
    })
  );
  return { list, buttons };
}

// src/ui/channels.ts
var badgeText = (n) => n > 99 ? "99+" : String(n);
function badge(n, path) {
  return h(
    "span",
    { class: "badge" },
    h("span", { "aria-hidden": "true" }, badgeText(n)),
    h("span", { class: "visually-hidden" }, `${n} unread in ${displayText(path)}`)
  );
}
function channelList(channels, selected, unread, onSelect) {
  return itemList(channels, {
    key: (c) => c.path,
    current: selected,
    kind: "channel",
    content: (c) => {
      const parts = [h("span", { class: "path" }, displayText(c.path))];
      const side = h("span", { class: "side" }, h("span", { class: "count" }, count(c.thread_count, "thread", "threads")));
      const n = unread[c.path] ?? 0;
      if (n > 0) side.append(badge(n, c.path));
      parts.push(side);
      return parts;
    },
    onPick: (c) => onSelect(c.path)
  });
}

// src/ui/message.ts
function avatarClass(kind) {
  switch (kind) {
    case "human":
      return "avatar round human";
    case "agent":
    case "bridge":
      return `avatar square ${kind}`;
    case void 0:
      return "avatar round neutral";
  }
}
function initial(name) {
  const first = Array.from(name)[0];
  return first === void 0 || isEscaped(first) ? "?" : first.toUpperCase();
}
function messageItem(m) {
  const head = h("p", { class: "message-head" }, h("span", { class: "author" }, displayText(m.author)));
  if (m.author_kind !== void 0) head.append(h("span", { class: "tag kind-tag" }, m.author_kind));
  head.append(timeLabel(m.at_ms));
  const main = h("div", { class: "message-main" }, head, h("p", { class: "message-text" }, displayText(m.text)));
  if (m.labels.length > 0) {
    main.append(
      h(
        "ul",
        { class: "labels", "aria-label": "Labels" },
        ...m.labels.map((l) => h("li", { class: "chip" }, `${displayText(l.key)}=${displayText(l.value)}`))
      )
    );
  }
  return h(
    "li",
    { class: "message" },
    h("div", { class: "gutter" }, h("span", { class: "seq", title: "Position in the board's log" }, `#${m.seq}`)),
    h("div", { class: avatarClass(m.author_kind), "aria-hidden": "true" }, initial(m.author)),
    main
  );
}

// src/ui/conversation.ts
var MESSAGE_PAGE = 200;
var BOTTOM_SLACK_PX = 32;
function atBottom(el) {
  const { scrollTop, scrollHeight, clientHeight } = el;
  if (typeof scrollTop !== "number" || typeof scrollHeight !== "number" || typeof clientHeight !== "number") return true;
  return scrollHeight - scrollTop - clientHeight <= BOTTOM_SLACK_PX;
}
function toBottom(el) {
  if (typeof el.scrollHeight === "number") el.scrollTop = el.scrollHeight;
}
var newMessages = (n) => `${n} new ${n === 1 ? "message" : "messages"}`;
function conversationView(thread, scroller, heading2) {
  const pane = scroller;
  let messages = [thread.root, ...thread.replies];
  let start = Math.max(0, messages.length - MESSAGE_PAGE);
  let unseen = 0;
  const list = h("ol", { class: "messages" }, ...messages.slice(start).map(messageItem));
  const earlier = h("button", { type: "button", class: "button plain earlier" }, "Show earlier messages");
  const top = h("div", { class: "earlier-bar" });
  const jump = h("button", { type: "button", class: "button primary jump" });
  const bottom = h("div", { class: "new-bar" });
  const said = h("p", { class: "visually-hidden", role: "status" });
  const root2 = h("div", { class: "conversation" }, top, list, bottom, said);
  const mark = () => {
    setAttr(list, "class", start > 0 ? "messages has-earlier" : "messages");
    if (start > 0) {
      setAttr(earlier, "aria-label", `Show earlier messages (${start} not shown)`);
      if (top.childNodes.length === 0) top.append(earlier);
    } else {
      top.replaceChildren();
    }
  };
  const markUnseen = () => {
    setAttr(root2, "class", unseen === 0 ? "conversation" : "conversation has-new");
    if (unseen === 0) {
      bottom.replaceChildren();
      return;
    }
    jump.textContent = newMessages(unseen);
    if (bottom.childNodes.length === 0) bottom.append(jump);
  };
  earlier.addEventListener("click", () => {
    const n = Math.min(MESSAGE_PAGE, start);
    const before = scroller.scrollHeight;
    list.prepend(...messages.slice(start - n, start).map(messageItem));
    start -= n;
    mark();
    if (typeof before === "number" && typeof scroller.scrollHeight === "number") scroller.scrollTop += scroller.scrollHeight - before;
    if (start === 0) heading2.focus({ preventScroll: true });
  });
  jump.addEventListener("click", () => {
    unseen = 0;
    markUnseen();
    toBottom(pane);
    heading2.focus({ preventScroll: true });
  });
  mark();
  return {
    root: root2,
    update(next) {
      const all = [next.root, ...next.replies];
      if (all.length < messages.length || messages.some((m, i) => all[i]?.id !== m.id)) return false;
      const added = all.length - messages.length;
      if (added === 0) return true;
      const following = atBottom(pane);
      list.append(...all.slice(messages.length).map(messageItem));
      messages = all;
      if (following) {
        toBottom(pane);
      } else {
        unseen += added;
        markUnseen();
        said.textContent = `${newMessages(unseen)} in this thread`;
      }
      return true;
    },
    scrolled() {
      if (unseen > 0 && atBottom(pane)) {
        unseen = 0;
        markUnseen();
      }
    }
  };
}

// src/ui/threads.ts
function threadList(threads, channel, openId, onOpen) {
  return itemList(threads, {
    key: (t) => t.thread_id,
    current: openId,
    kind: "thread",
    content: (t) => {
      const meta = h("span", { class: "meta" });
      if (t.channel !== channel) meta.append(h("span", { class: "path" }, displayText(t.channel)));
      meta.append(h("span", null, count(t.reply_count, "reply", "replies")), timeLabel(t.last_at_ms));
      return [h("span", { class: "preview" }, displayText(t.root_text_preview)), meta];
    },
    onPick: onOpen
  });
}

// src/ui/panes.ts
function makePane({ tag, label, before = [], after = [] }) {
  const name = label.toLowerCase();
  const heading2 = h("h2", { id: `${name}-title`, tabindex: "-1" }, label);
  const sub = h("p", { class: "pane-sub" });
  const status = h("p", { class: "status", role: "status" });
  const alert = h("p", { class: "error", role: "alert" });
  const body = h("div", { class: "pane-body" });
  const root2 = h(
    tag,
    { class: `pane pane-${name}`, "aria-label": label, "aria-busy": "false" },
    h("div", { class: "pane-head" }, ...before, h("div", { class: "pane-title" }, heading2, sub), ...after),
    status,
    alert,
    body
  );
  return { root: root2, heading: heading2, sub, status, alert, body, items: /* @__PURE__ */ new Map(), drawnFrom: null };
}
function setLiveText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}
function unchanged(pane, inputs) {
  const last = pane.drawnFrom;
  if (last !== null && last.length === inputs.length && last.every((x, i) => x === inputs[i])) return true;
  pane.drawnFrom = inputs;
  return false;
}
function redraw(pane, content, items = /* @__PURE__ */ new Map()) {
  const active = document.activeElement;
  const hadFocus = active !== null && pane.body.contains(active);
  let focusedKey = null;
  for (const [key, b] of pane.items) if (b === active) focusedKey = key;
  pane.body.replaceChildren(...content);
  pane.items = items;
  if (!hadFocus) return;
  const next = focusedKey === null ? void 0 : items.get(focusedKey);
  if (next !== void 0) next.focus();
  else pane.heading.focus();
}
function showProgress(pane, data, extraLoading = false) {
  const refreshing = data?.state === "ready" && data.refreshing;
  const loading2 = data?.state === "loading" || extraLoading;
  setLiveText(pane.status, loading2 ? MESSAGES.loading : refreshing ? MESSAGES.refreshing : "");
  setAttr(pane.root, "aria-busy", loading2 || refreshing ? "true" : "false");
}
function focusItem(pane, key) {
  const item = key === null ? void 0 : pane.items.get(key);
  if (item === void 0) pane.heading.focus();
  else item.focus();
}
function backButton(label, onClick) {
  const el = h("button", { type: "button", class: "button plain back" }, label);
  el.addEventListener("click", onClick);
  return el;
}
var note = (text) => h("p", { class: "empty" }, text);
function panesView(state, options) {
  const narrow = () => options.narrow.matches();
  let view = "channels";
  let conversation = null;
  const refresh = button(
    "Refresh",
    () => {
      void state.refresh();
      options.onRefresh?.();
    },
    "plain"
  );
  const channelsPane = makePane({ tag: "nav", label: "Channels", after: [refresh] });
  const threadsPane = makePane({ tag: "section", label: "Threads", before: [backButton("Back to channels", () => back())] });
  const conversationPane = makePane({ tag: "section", label: "Conversation", before: [backButton("Back to threads", () => back())] });
  const root2 = h("div", { class: "panes", "data-view": view }, channelsPane.root, threadsPane.root, conversationPane.root);
  const viewing = () => state.setViewing(!narrow() || view !== "channels");
  const show = (next) => {
    view = next;
    setAttr(root2, "data-view", view);
    viewing();
  };
  viewing();
  conversationPane.root.addEventListener("scroll", () => conversation?.view.scrolled());
  const back = () => {
    const s = state.snapshot;
    if (view === "conversation") {
      show("threads");
      focusItem(threadsPane, s.threadId);
    } else if (view === "threads") {
      show("channels");
      focusItem(channelsPane, s.channel);
    }
  };
  root2.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && narrow() && view !== "channels") {
      event.preventDefault();
      back();
    }
  });
  const selectChannel = (path) => {
    void state.selectChannel(path);
    show("threads");
    if (narrow()) threadsPane.heading.focus();
  };
  const openThread = (t) => {
    void state.openThread(t.thread_id, t.channel);
    show("conversation");
    conversationPane.heading.focus();
  };
  const showFailure = (pane, error, words, retry, kept = false) => {
    const e = readError(error, words.fallback, words.notFound);
    setLiveText(pane.alert, e.text);
    if (kept) return;
    const again = button("Try again", () => {
      pane.heading.focus();
      void retry();
    }, "plain");
    redraw(pane, e.retry ? [again] : []);
  };
  const loadMore = () => {
    const before = state.snapshot.threads;
    const n = before?.state === "ready" ? before.value.length : 0;
    void state.loadMoreThreads().then(() => {
      const after = state.snapshot.threads;
      const next = after?.state === "ready" ? after.value[n] : void 0;
      if (next !== void 0) threadsPane.items.get(next.thread_id)?.focus();
    });
  };
  const drawChannels = (s) => {
    const c = s.channels;
    showProgress(channelsPane, c);
    const words = { fallback: MESSAGES.channelsFailed };
    if (c.state === "ready" && c.refreshError !== void 0) showFailure(channelsPane, c.refreshError, words, () => state.loadChannels(), true);
    else if (c.state !== "failed") setLiveText(channelsPane.alert, "");
    if (unchanged(channelsPane, [c.state, c.state === "ready" ? c.value : c, s.channel, s.unread])) return;
    if (c.state === "failed") return showFailure(channelsPane, c.error, words, () => state.loadChannels());
    if (c.state === "loading") return redraw(channelsPane, []);
    if (c.value.length === 0) return redraw(channelsPane, [note(MESSAGES.noChannels)]);
    const { list, buttons } = channelList(c.value, s.channel, s.unread, selectChannel);
    redraw(channelsPane, [list], buttons);
  };
  const drawThreads = (s) => {
    setLiveText(threadsPane.sub, s.channel === null ? "" : displayText(s.channel));
    const t = s.threads;
    showProgress(threadsPane, t, s.more.state === "loading");
    const words = { fallback: MESSAGES.threadsFailed };
    if (t?.state === "ready" && t.refreshError !== void 0) showFailure(threadsPane, t.refreshError, words, () => state.loadThreads(), true);
    else if (t?.state === "ready" && s.more.state === "failed") setLiveText(threadsPane.alert, MESSAGES.moreThreadsFailed);
    else if (t?.state !== "failed") setLiveText(threadsPane.alert, "");
    if (unchanged(threadsPane, [s.channel, t?.state, t?.state === "ready" ? t.value : t, s.moreThreads, s.more.state, s.threadId])) return;
    if (t === null) return redraw(threadsPane, [note(MESSAGES.chooseChannel)]);
    if (t.state === "failed") return showFailure(threadsPane, t.error, words, () => state.loadThreads());
    if (t.state === "loading") return redraw(threadsPane, []);
    if (t.value.length === 0) return redraw(threadsPane, [note(MESSAGES.noThreads)]);
    const { list, buttons } = threadList(t.value, s.channel, s.threadId, openThread);
    const content = [list];
    if (s.moreThreads) {
      const more = button(s.more.state === "failed" ? "Try loading more again" : "Load more", loadMore, "plain");
      more.disabled = s.more.state === "loading";
      content.push(h("div", { class: "more" }, more));
    }
    redraw(threadsPane, content, buttons);
  };
  const drawConversation = (s) => {
    const t = s.thread;
    showProgress(conversationPane, t);
    const words = { fallback: MESSAGES.threadFailed, notFound: MESSAGES.threadNotFound };
    if (t?.state === "ready" && t.refreshError !== void 0) showFailure(conversationPane, t.refreshError, words, () => state.loadThread(), true);
    else if (t?.state !== "failed") setLiveText(conversationPane.alert, "");
    if (unchanged(conversationPane, [s.threadId, t?.state, t?.state === "ready" ? t.value : t])) return;
    if (s.threadId === null) {
      conversation = null;
      setLiveText(conversationPane.sub, "");
      return redraw(conversationPane, [note(MESSAGES.chooseThread)]);
    }
    if (t === null || t.state === "loading") {
      conversation = null;
      return redraw(conversationPane, []);
    }
    if (t.state === "failed") {
      conversation = null;
      return showFailure(conversationPane, t.error, words, () => state.loadThread());
    }
    const thread = t.value;
    setLiveText(conversationPane.sub, `${displayText(thread.root.channel)} · ${count(thread.replies.length, "reply", "replies")}`);
    if (conversation !== null && conversation.id === s.threadId && conversation.view.update(thread)) return;
    conversation = { id: s.threadId, view: conversationView(thread, conversationPane.root, conversationPane.heading) };
    redraw(conversationPane, [conversation.view.root]);
  };
  const draw = (s) => {
    drawChannels(s);
    drawThreads(s);
    drawConversation(s);
  };
  const stopDrawing = state.subscribe(draw);
  draw(state.snapshot);
  const stopWidth = options.narrow.subscribe(viewing);
  return {
    root: root2,
    dispose() {
      stopWidth();
      stopDrawing();
    }
  };
}

// src/ui/shell.ts
function scopeText(state) {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== void 0) return `board ${displayText(state.me.board)}`;
  return "whole server";
}
function boardOf(state) {
  if (state.mode === "local") return "main";
  return state.me?.scope === "board" ? state.me.board ?? null : null;
}
function boardBody(store, state, env, title) {
  const board = boardOf(state);
  if (board === null) return { root: h("p", { class: "placeholder" }, MESSAGES.boardsLater), status: null, dispose: () => {
  } };
  const boardState = new BoardState(store.api, board, { me: state.me?.principal ?? null, timers: env.timers });
  const live = new Live(
    store.api,
    board,
    {
      onEvents: (events) => boardState.applyEvents(events),
      onStatus: (status, reason) => indicator.set(status, reason),
      onResync: () => void boardState.refresh()
    },
    env
  );
  const indicator = liveIndicator(() => live.retry(), title);
  const unsubscribe = boardState.subscribe((s) => {
    if (s.channels.state === "ready") live.start();
  });
  const view = panesView(boardState, {
    narrow: env.narrow,
    // Refresh reloads the lists; a feed that is not live reconnects now.
    onRefresh: () => {
      if (live.status !== "live") live.retry();
    }
  });
  let gone = false;
  void live.pin().then(() => {
    if (!gone) void boardState.loadChannels();
  });
  return {
    root: view.root,
    status: indicator.root,
    dispose: () => {
      gone = true;
      live.stop();
      unsubscribe();
      boardState.dispose();
      view.dispose();
    }
  };
}
function shellScreen(store, state, env) {
  const error = alertLine();
  const title = heading(scopeText(state), { class: "scope" });
  const me = state.me;
  const who = h("span", { class: "you" }, "you: ", h("strong", null, displayText(me?.principal ?? "unknown")));
  if (me?.kind !== void 0) who.append(" ", h("span", { class: "tag" }, me.kind));
  const leave = state.mode === "local" ? button("Change name", () => void store.signOut(), "plain") : button(
    "Sign out",
    () => void busy([leave], async () => {
      error.textContent = "";
      try {
        await store.signOut();
      } catch (err) {
        error.textContent = err instanceof Network ? MESSAGES.unreachable : MESSAGES.signOutFailed;
      }
    }),
    "plain"
  );
  const body = boardBody(store, state, env, title);
  const bar = h("header", { class: "topbar" }, brand(), title);
  if (body.status !== null) bar.append(body.status);
  bar.append(h("span", { class: "spacer" }), who, leave);
  const root2 = h("div", { class: "shell" }, bar, h("main", { class: "board" }, error, body.root));
  return { root: root2, focus: title, dispose: body.dispose };
}

// src/ui/signin.ts
function signInError(err) {
  if (err instanceof Unauthorized) return MESSAGES.tokenRefused;
  if (err instanceof RateLimited) return MESSAGES.tooManyAttempts;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.signInFailed;
}
function signInScreen(store, notice, onJoin) {
  const token = input("token", "password");
  const error = alertLine();
  const submit = async () => {
    const value = token.value.trim();
    token.value = "";
    if (value === "") {
      error.textContent = MESSAGES.tokenEmpty;
      token.focus();
      return;
    }
    error.textContent = "";
    try {
      await store.signIn(value);
    } catch (err) {
      error.textContent = signInError(err);
      token.focus();
    }
  };
  const signIn = button("Sign in", () => void busy([signIn], submit));
  onEnter(token, () => void busy([signIn], submit));
  const root2 = panel(
    heading("Sign in"),
    h("p", { class: "lede" }, "Paste the token you were given for this server. It starts a session in this browser and is not kept by the page."),
    error,
    field("Token", token),
    h("div", { class: "actions" }, signIn),
    h("p", { class: "aside" }, "New here? ", button("Join with an invite", onJoin, "link"))
  );
  const screen = { root: root2, focus: token };
  if (notice !== null) screen.announce = { line: error, text: notice };
  return screen;
}

// src/ui/app.ts
function sameSignIn(a, b) {
  const x = a.me;
  const y = b.me;
  if (a.mode !== b.mode || x === void 0 !== (y === void 0)) return false;
  return x === void 0 || y === void 0 || x.principal === y.principal && x.kind === y.kind && x.role === y.role && x.scope === y.scope && x.board === y.board;
}
var ANNOUNCE_DELAY_MS = 100;
function browserClipboard(text) {
  const clipboard = globalThis.navigator?.clipboard;
  return clipboard === void 0 ? Promise.reject(new Error("no clipboard")) : clipboard.writeText(text);
}
function centred(screen) {
  return { ...screen, root: h("main", { class: "centre" }, screen.root) };
}
function mount(root2, store, host) {
  const env = browserEnv(host.events, host.env);
  let current = null;
  let shown = null;
  const show = (screen) => {
    current?.dispose?.();
    current = screen;
    shown = null;
    root2.replaceChildren(screen.root);
    screen.focus?.focus();
    const message = screen.announce;
    if (message !== void 0) {
      setTimeout(() => {
        message.line.textContent = message.text;
      }, host.announceDelayMs ?? ANNOUNCE_DELAY_MS);
    }
  };
  const signedOut = (notice) => {
    const toJoin = () => show(
      centred(
        joinScreen(
          store,
          () => signedOut(null),
          (joined, name) => show(centred(tokenScreen(store, joined, name, host.copy)))
        )
      )
    );
    show(centred(signInScreen(store, notice, toJoin)));
  };
  const render = (phase) => {
    switch (phase.kind) {
      case "loading":
        show(centred({ root: panel(heading("Loading"), h("p", { class: "lede" }, "Asking the server who you are…")) }));
        return;
      case "error": {
        const line = alertLine();
        const title = heading("Something went wrong");
        show(centred({ root: panel(title, line), focus: title, announce: { line, text: phase.message } }));
        return;
      }
      case "local-name":
        show(centred(nameScreen(store, phase.current)));
        return;
      case "signed-out":
        signedOut(phase.notice);
        return;
      case "signed-in":
        if (shown !== null && sameSignIn(shown, phase.state)) return;
        show(shellScreen(store, phase.state, env));
        shown = phase.state;
        return;
    }
  };
  store.subscribe(render);
  render(store.phase);
  host.events?.addEventListener("visibilitychange", () => {
    if (host.events?.visibilityState === "visible") void store.check();
  });
  return {
    dispose() {
      current?.dispose?.();
      current = null;
      shown = null;
    }
  };
}

// src/main.ts
var root = document.getElementById("app");
if (root !== null) {
  const store = new SessionStore(new Api(""));
  const page = mount(root, store, { copy: browserClipboard, events: document });
  globalThis.addEventListener("pagehide", (event) => {
    if (!event.persisted) page.dispose();
  });
  void store.load();
}
