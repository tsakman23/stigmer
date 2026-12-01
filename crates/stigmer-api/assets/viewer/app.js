// src/api.ts
var KINDS = ["human", "agent", "bridge"];
var ROLES = ["admin", "member", "bridge"];
var isKind = (v) => typeof v === "string" && KINDS.includes(v);
var isRole = (v) => typeof v === "string" && ROLES.includes(v);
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
  constructor() {
    super("rate_limited", 429);
  }
};
var Conflict = class extends ApiError {
  constructor() {
    super("conflict", 409);
  }
};
var BadRequest = class extends ApiError {
  constructor(status) {
    super("bad_request", status);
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
    case 429:
      return new RateLimited();
    default:
      return status >= 400 && status < 500 ? new BadRequest(status) : new ApiError("bad_response", status);
  }
}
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
var isChannelsBody = (v) => isObject(v) && Array.isArray(v.threads) && v.threads.every(isThreadSummary);
var isChannelListBody = (v) => isObject(v) && Array.isArray(v.channels) && v.channels.every(isChannelSummary);
function query(params) {
  const q = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== void 0) q.set(k, String(v));
  const s = q.toString();
  return s === "" ? "" : `?${s}`;
}
var boardPath = (board) => `/v1/boards/${encodeURIComponent(board)}`;
function isJoinResponse(v) {
  return isObject(v) && typeof v.token === "string" && v.token.length > 0 && typeof v.board === "string" && isRole(v.role) && isKind(v.kind) && typeof v.expires_at_ms === "number";
}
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
    return this.#call("GET", "/v1/whoami", void 0, isWhoAmI);
  }
  /** Trades `token` for a session cookie (set by the server) and keeps the request token. */
  async startSession(token) {
    const info = await this.#call("POST", "/v1/session", { token }, isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }
  /** The current session, with a fresh request token, which is kept for later writes. */
  async session() {
    const info = await this.#call("GET", "/v1/session", void 0, isSessionInfo);
    this.#csrf = info.csrf;
    return info;
  }
  /**
   * Ends the current session on the server; the server clears the cookie. The request token is
   * forgotten only once the server has ended the session: after a failure that leaves it open (no
   * answer, a 5xx) it is kept, so a retry and any other write still send it.
   */
  async endSession() {
    await this.#call("DELETE", "/v1/session", void 0, null);
    this.#csrf = null;
  }
  /** Redeems an invite for a new member called `name` and a token, returned once. */
  async join(invite, name) {
    return this.#call("POST", "/v1/join", { invite, name }, isJoinResponse);
  }
  /** The channels of `board` that hold a thread, in the server's order. */
  async channelList(board, options = {}) {
    const path = `${boardPath(board)}/channel-list${query({ prefix: options.prefix, limit: options.limit })}`;
    return (await this.#call("GET", path, void 0, isChannelListBody)).channels;
  }
  /**
   * The threads of every channel under `prefix` (whole path segments), most recent first.
   * `before` is the id of the last thread of the previous page.
   */
  async threads(board, prefix, options = {}) {
    const path = `${boardPath(board)}/channels${query({ prefix, limit: options.limit, before: options.before })}`;
    return (await this.#call("GET", path, void 0, isChannelsBody)).threads;
  }
  /** One thread: its root and its replies in log order. */
  async thread(board, id) {
    return this.#call("GET", `${boardPath(board)}/threads/${encodeURIComponent(id)}`, void 0, isThread);
  }
  async #call(method, path, body, check) {
    const headers = { accept: "application/json" };
    if (method !== "GET" && this.#csrf !== null) headers["x-stigmer-csrf"] = this.#csrf;
    const init = { method, headers, credentials: "same-origin", redirect: "error", cache: "no-store" };
    if (body !== void 0) {
      headers["content-type"] = "application/json";
      init.body = JSON.stringify(body);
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
    if (!response.ok) throw errorFor(response.status);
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
  noChannels: "No channels yet. Messages posted to this board appear here.",
  noThreads: "No threads in this channel yet.",
  chooseChannel: "Choose a channel to see its threads.",
  chooseThread: "Choose a thread to read it.",
  channelsFailed: "Could not load channels. Try again.",
  threadsFailed: "Could not load threads. Try again.",
  moreThreadsFailed: "Could not load more threads. Try again.",
  threadFailed: "Could not load this thread. Try again.",
  boardNotFound: "This board was not found, or you cannot see it.",
  threadNotFound: "This thread was not found, or you cannot see it.",
  boardForbidden: "You do not have permission to read this board.",
  slowDown: "Too many requests. Wait a moment and try again.",
  unreachableRetry: "Could not reach the server. Check the connection and try again."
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
var loading = { state: "loading" };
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
  constructor(api, board) {
    this.api = api;
    this.board = board;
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
    thread: null
  };
  #listeners = /* @__PURE__ */ new Set();
  // One counter per list: an answer is used only if nothing newer was asked for since.
  #channelsGen = 0;
  #threadsGen = 0;
  #threadGen = 0;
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
   * Loads the channel list. The selected channel stays when it is still listed; otherwise the
   * first channel is selected and its threads are loaded. Never throws.
   */
  async loadChannels() {
    const gen = ++this.#channelsGen;
    this.#set({ channels: loading });
    let channels;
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
    if (first === void 0) {
      this.#threadsGen++;
      this.#set({ channel: null, threads: null, moreThreads: false, more: { state: "idle" } });
      return;
    }
    await this.selectChannel(first.path);
  }
  /** Selects `path` and loads its first page of threads. The open thread stays open. */
  async selectChannel(path) {
    this.#set({ channel: path });
    await this.#loadThreads();
  }
  /** Loads the first page of the selected channel's threads again. */
  async reloadThreads() {
    await this.#loadThreads();
  }
  async #loadThreads() {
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
  async loadMoreThreads() {
    const { channel, threads, moreThreads, more } = this.#s;
    if (channel === null || threads?.state !== "ready" || !moreThreads || more.state === "loading") return;
    const last = threads.value.at(-1);
    if (last === void 0) return;
    const gen = this.#threadsGen;
    this.#set({ more: { state: "loading" } });
    try {
      const page = await this.api.threads(this.board, channel, { limit: THREAD_PAGE, before: last.thread_id });
      if (gen !== this.#threadsGen) return;
      this.#set({
        threads: { state: "ready", value: mergeThreads(threads.value, page) },
        moreThreads: page.length === THREAD_PAGE,
        more: { state: "idle" }
      });
    } catch (error) {
      if (gen === this.#threadsGen) this.#set({ more: { state: "failed", error } });
    }
  }
  /** Opens thread `id` and loads it. Never throws. */
  async openThread(id) {
    this.#set({ threadId: id });
    await this.reloadThread();
  }
  /** Loads the open thread again. */
  async reloadThread() {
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
  async refresh() {
    const before = this.#s.channel;
    await this.loadChannels();
    const reloads = [this.reloadThread()];
    if (this.#s.channel !== null && this.#s.channel === before) reloads.push(this.#loadThreads());
    await Promise.all(reloads);
  }
};

// src/text.ts
var FORMAT = /^\p{Cf}$/u;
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

// src/ui/channels.ts
var count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
function channelList(channels, selected, onSelect) {
  const buttons = /* @__PURE__ */ new Map();
  const list = h(
    "ul",
    { class: "items" },
    ...channels.map((c) => {
      const props = { type: "button", class: "item channel" };
      if (c.path === selected) props["aria-current"] = "true";
      const button2 = h(
        "button",
        props,
        h("span", { class: "path" }, displayText(c.path)),
        h("span", { class: "count" }, count(c.thread_count, "thread", "threads"))
      );
      button2.addEventListener("click", () => onSelect(c.path));
      buttons.set(c.path, button2);
      return h("li", null, button2);
    })
  );
  return { list, buttons };
}

// src/ui/message.ts
var FORMAT2 = new Intl.DateTimeFormat(void 0, { dateStyle: "medium", timeStyle: "short" });
function timeLabel(atMs) {
  const date = new Date(atMs);
  const valid = !Number.isNaN(date.getTime());
  return h("span", { class: "time", title: valid ? date.toISOString() : "" }, valid ? FORMAT2.format(date) : "unknown time");
}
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
  const first = Array.from(displayText(name))[0] ?? "?";
  return first.toUpperCase();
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
function conversation(thread) {
  return h("ol", { class: "messages" }, ...[thread.root, ...thread.replies].map(messageItem));
}

// src/ui/threads.ts
function threadList(threads, channel, openId, onOpen) {
  const buttons = /* @__PURE__ */ new Map();
  const list = h(
    "ul",
    { class: "items" },
    ...threads.map((t) => {
      const props = { type: "button", class: "item thread" };
      if (t.thread_id === openId) props["aria-current"] = "true";
      const meta = h("span", { class: "meta" });
      if (t.channel !== channel) meta.append(h("span", { class: "path" }, displayText(t.channel)));
      meta.append(h("span", null, count(t.reply_count, "reply", "replies")), timeLabel(t.last_at_ms));
      const button2 = h(
        "button",
        props,
        h("span", { class: "preview" }, displayText(t.root_text_preview)),
        meta
      );
      button2.addEventListener("click", () => onOpen(t.thread_id));
      buttons.set(t.thread_id, button2);
      return h("li", null, button2);
    })
  );
  return { list, buttons };
}

// src/ui/panes.ts
function narrowWindow() {
  return globalThis.matchMedia?.("(max-width: 820px)").matches ?? false;
}
function makePane(tag, label, id, title, head = [], tools = []) {
  const heading2 = h("h2", { id, tabindex: "-1" }, title);
  const sub = h("p", { class: "pane-sub" });
  const status = h("p", { class: "status", role: "status" });
  const alert = h("p", { class: "error", role: "alert" });
  const body = h("div", { class: "pane-body" });
  const root2 = h(
    tag,
    { class: `pane pane-${label.toLowerCase()}`, "aria-label": label },
    h("div", { class: "pane-head" }, ...head, h("div", { class: "pane-title" }, heading2, sub), ...tools),
    status,
    alert,
    body
  );
  return { root: root2, heading: heading2, sub, status, alert, body, buttons: /* @__PURE__ */ new Map() };
}
function say(el, text) {
  if (el.textContent !== text) el.textContent = text;
}
function redraw(pane, content, buttons = /* @__PURE__ */ new Map()) {
  const active = document.activeElement;
  let focusedKey = null;
  for (const [key, b] of pane.buttons) if (b === active) focusedKey = key;
  pane.body.replaceChildren(...content);
  pane.buttons = buttons;
  if (focusedKey !== null) buttons.get(focusedKey)?.focus();
}
function backButton(label, onClick) {
  const el = h("button", { type: "button", class: "button plain back" }, label);
  el.addEventListener("click", onClick);
  return el;
}
function focusItem(pane, key) {
  const item = key === null ? void 0 : pane.buttons.get(key);
  if (item === void 0) pane.heading.focus();
  else item.focus();
}
function emptyNote(text) {
  return h("p", { class: "empty" }, text);
}
function panesView(state, options = {}) {
  const narrow = options.narrow ?? narrowWindow;
  let view = "channels";
  const drawn = {};
  const refresh = button("Refresh", () => void state.refresh(), "plain");
  const channels = makePane("nav", "Channels", "channels-title", "Channels", [], [refresh]);
  const toChannels = backButton("Back to channels", () => back());
  const threads = makePane("section", "Threads", "threads-title", "Threads", [toChannels]);
  const toThreads = backButton("Back to threads", () => back());
  const talk = makePane("section", "Conversation", "conversation-title", "Conversation", [toThreads]);
  const root2 = h("div", { class: "panes", "data-view": view }, channels.root, threads.root, talk.root);
  const show = (next) => {
    view = next;
    setAttr(root2, "data-view", view);
  };
  const back = () => {
    const s = state.snapshot;
    if (view === "conversation") {
      show("threads");
      focusItem(threads, s.threadId);
    } else if (view === "threads") {
      show("channels");
      focusItem(channels, s.channel);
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
    if (narrow()) {
      show("threads");
      threads.heading.focus();
    }
  };
  const openThread = (id) => {
    void state.openThread(id);
    show("conversation");
    talk.heading.focus();
  };
  const retry = (pane, work) => button("Try again", () => {
    pane.heading.focus();
    void work();
  }, "plain");
  const loadMore = () => {
    const before = state.snapshot.threads;
    const n = before?.state === "ready" ? before.value.length : 0;
    threads.heading.focus();
    void state.loadMoreThreads().then(() => {
      const after = state.snapshot.threads;
      const next = after?.state === "ready" ? after.value[n] : void 0;
      if (next !== void 0) threads.buttons.get(next.thread_id)?.focus();
    });
  };
  const same = (a, b) => a !== void 0 && a.length === b.length && a.every((x, i) => x === b[i]);
  const drawChannels = (s) => {
    const inputs = [s.channels, s.channel];
    if (same(drawn.channels, inputs)) return;
    drawn.channels = inputs;
    const c = s.channels;
    say(channels.status, c.state === "loading" ? MESSAGES.loading : "");
    if (c.state === "failed") {
      const e = readError(c.error, MESSAGES.channelsFailed);
      say(channels.alert, e.text);
      redraw(channels, e.retry ? [retry(channels, () => state.loadChannels())] : []);
      return;
    }
    say(channels.alert, "");
    if (c.state === "loading") return redraw(channels, []);
    if (c.value.length === 0) return redraw(channels, [emptyNote(MESSAGES.noChannels)]);
    const { list, buttons } = channelList(c.value, s.channel, selectChannel);
    redraw(channels, [list], buttons);
  };
  const drawThreads = (s) => {
    const inputs = [s.channel, s.threads, s.moreThreads, s.more, s.threadId];
    if (same(drawn.threads, inputs)) return;
    drawn.threads = inputs;
    say(threads.sub, s.channel === null ? "" : displayText(s.channel));
    const t = s.threads;
    say(threads.status, t?.state === "loading" || s.more.state === "loading" ? MESSAGES.loading : "");
    if (t === null) {
      say(threads.alert, "");
      return redraw(threads, [emptyNote(MESSAGES.chooseChannel)]);
    }
    if (t.state === "failed") {
      const e = readError(t.error, MESSAGES.threadsFailed);
      say(threads.alert, e.text);
      return redraw(threads, e.retry ? [retry(threads, () => state.reloadThreads())] : []);
    }
    say(threads.alert, s.more.state === "failed" ? MESSAGES.moreThreadsFailed : "");
    if (t.state === "loading") return redraw(threads, []);
    if (t.value.length === 0) return redraw(threads, [emptyNote(MESSAGES.noThreads)]);
    const { list, buttons } = threadList(t.value, s.channel, s.threadId, openThread);
    const content = [list];
    if (s.moreThreads) {
      const more = button(s.more.state === "failed" ? "Try loading more again" : "Load more", loadMore, "plain");
      more.disabled = s.more.state === "loading";
      buttons.set("more", more);
      content.push(h("div", { class: "more" }, more));
    }
    redraw(threads, content, buttons);
  };
  const drawConversation = (s) => {
    const inputs = [s.threadId, s.thread];
    if (same(drawn.conversation, inputs)) return;
    drawn.conversation = inputs;
    const t = s.thread;
    say(talk.status, t?.state === "loading" ? MESSAGES.loading : "");
    if (t === null) {
      say(talk.sub, "");
      say(talk.alert, "");
      return redraw(talk, [emptyNote(MESSAGES.chooseThread)]);
    }
    if (t.state === "failed") {
      const e = readError(t.error, MESSAGES.threadFailed, MESSAGES.threadNotFound);
      say(talk.alert, e.text);
      return redraw(talk, e.retry ? [retry(talk, () => state.reloadThread())] : []);
    }
    say(talk.alert, "");
    if (t.state === "loading") return redraw(talk, []);
    const thread = t.value;
    say(talk.sub, `${displayText(thread.root.channel)} · ${count(thread.replies.length, "reply", "replies")}`);
    redraw(talk, [conversation(thread)]);
  };
  const draw = (s) => {
    drawChannels(s);
    drawThreads(s);
    drawConversation(s);
  };
  state.subscribe(draw);
  draw(state.snapshot);
  return root2;
}

// src/ui/shell.ts
function scopeText(state) {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== void 0) return `board ${state.me.board}`;
  return "whole server";
}
function boardOf(state) {
  if (state.mode === "local") return "main";
  return state.me?.scope === "board" ? state.me.board ?? null : null;
}
function boardBody(store, state, options) {
  const board = boardOf(state);
  if (board === null) return h("p", { class: "placeholder" }, MESSAGES.boardsLater);
  const boardState = new BoardState(store.api, board);
  const view = panesView(boardState, options);
  void boardState.loadChannels();
  return view;
}
function shellScreen(store, state, options = {}) {
  const error = alertLine();
  const title = heading(scopeText(state), { class: "scope" });
  const me = state.me;
  const who = h("span", { class: "you" }, "you: ", h("strong", null, me?.principal ?? "unknown"));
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
  const root2 = h(
    "div",
    { class: "shell" },
    h(
      "header",
      { class: "topbar" },
      brand(),
      title,
      h("span", { class: "spacer" }),
      who,
      leave
    ),
    h("main", { class: "board" }, error, boardBody(store, state, options))
  );
  return { root: root2, focus: title };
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
var ANNOUNCE_DELAY_MS = 100;
function browserClipboard(text) {
  const clipboard = globalThis.navigator?.clipboard;
  return clipboard === void 0 ? Promise.reject(new Error("no clipboard")) : clipboard.writeText(text);
}
function centred(screen) {
  return { ...screen, root: h("main", { class: "centre" }, screen.root) };
}
function mount(root2, store, host) {
  const show = (screen) => {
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
        show(shellScreen(store, phase.state, host.narrow === void 0 ? {} : { narrow: host.narrow }));
        return;
    }
  };
  store.subscribe(render);
  render(store.phase);
  host.events?.addEventListener("visibilitychange", () => {
    if (host.events?.visibilityState === "visible") void store.check();
  });
}

// src/main.ts
var root = document.getElementById("app");
if (root !== null) {
  const store = new SessionStore(new Api(""));
  mount(root, store, { copy: browserClipboard, events: document });
  void store.load();
}
