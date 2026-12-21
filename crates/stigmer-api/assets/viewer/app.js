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
var BoardExists = class extends Conflict {
};
var BoardProtected = class extends Conflict {
};
var NeedsNetworkMode = class extends Conflict {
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
var isCursorField = (v) => v === void 0 || typeof v === "string";
function isThread(v) {
  return isObject(v) && isMessage(v.root) && Array.isArray(v.replies) && v.replies.every(isMessage) && typeof v.has_more_after === "boolean" && typeof v.has_more_before === "boolean" && isCursorField(v.next_after) && isCursorField(v.prev_before);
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
var isBoardsBody = (v) => isObject(v) && Array.isArray(v.boards) && v.boards.every(isBoardInfo);
var isEventsBody = (v) => isObject(v) && Array.isArray(v.events) && v.events.every(isEvent) && (v.cursor === null || typeof v.cursor === "string") && typeof v.timed_out === "boolean";
var isChannelsBody = (v) => isObject(v) && Array.isArray(v.threads) && v.threads.every(isThreadSummary);
var isChannelListBody = (v) => isObject(v) && Array.isArray(v.channels) && v.channels.every(isChannelSummary);
function isJoinResponse(v) {
  return isObject(v) && typeof v.token === "string" && v.token.length > 0 && typeof v.board === "string" && isRole(v.role) && isKind(v.kind) && typeof v.expires_at_ms === "number";
}
var isSeen = (v) => v === null || typeof v === "number";
var isMemberInfo = (v) => isObject(v) && typeof v.name === "string" && isKind(v.kind) && isRole(v.role) && isSeen(v.last_seen_ms);
var isMembersBody = (v) => isObject(v) && Array.isArray(v.members) && v.members.every(isMemberInfo);
var isTokenInfo = (v) => isObject(v) && typeof v.id === "string" && typeof v.principal === "string" && isRole(v.role) && typeof v.expires_at_ms === "number" && typeof v.revoked === "boolean" && isSeen(v.last_seen_ms);
var isTokensBody = (v) => isObject(v) && Array.isArray(v.tokens) && v.tokens.every(isTokenInfo);
var isInviteCreated = (v) => isObject(v) && typeof v.invite === "string" && v.invite.length > 0 && typeof v.expires_at_ms === "number";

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
function conflictAs(err, make) {
  return err instanceof Conflict && !(err instanceof BoardArchived) ? make() : err;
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
  /**
   * Forgets the request token without asking the server, for a session the page knows has ended
   * (its board was archived from this page): a later 401 then does not report the session as
   * ended a second time, with the generic words.
   */
  forgetSession() {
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
  /**
   * One page of a thread (ADR 0025): its root and up to `limit` replies in log order, the newest
   * with `latest`, or the newest before the cursor `before`, and whether replies lie beyond it.
   */
  async thread(board, id, page = {}) {
    const q = query({ latest: page.latest === true ? "true" : void 0, before: page.before, limit: page.limit });
    return this.#call("GET", `${boardPath(board)}/threads/${encodeURIComponent(id)}${q}`, isThread);
  }
  /** The board itself: whether it is archived (it then takes no posts; reads still work). */
  async board(board) {
    return this.#call("GET", boardPath(board), isBoardInfo);
  }
  /**
   * The boards the caller may see, archived ones included: every board for the instance
   * credential and in local mode, only its own board for a board credential.
   */
  async boards() {
    return (await this.#call("GET", "/v1/boards", isBoardsBody)).boards;
  }
  /**
   * Creates the board `name` (the instance credential, or anyone in local mode). A name taken by
   * any board, archived or not, is `BoardExists`; a name the server refuses is `InvalidInput`
   * with its explanation.
   */
  async createBoard(name) {
    try {
      return await this.#call("POST", "/v1/boards", isBoardInfo, { body: { name } });
    } catch (err) {
      throw conflictAs(err, () => new BoardExists());
    }
  }
  /**
   * Archives `board` (its own admin, the instance credential, or anyone in local mode): it takes
   * no more posts, and in network mode its member and bridge tokens are revoked. `main` is
   * `BoardProtected`. Archiving an archived board answers it as it is.
   */
  async archiveBoard(board) {
    try {
      return await this.#call("POST", `${boardPath(board)}/archive`, isBoardInfo);
    } catch (err) {
      throw conflictAs(err, () => new BoardProtected());
    }
  }
  // Members, invites and tokens (a board admin of that board; network mode only, where a local
  // server answers 409, given as `NeedsNetworkMode`). A 403 is `Forbidden`, a board the caller
  // cannot see `NotFound`.
  /** The members of `board`, by name. */
  async members(board) {
    return (await this.#manage("GET", `${boardPath(board)}/members`, isMembersBody)).members;
  }
  /**
   * Removes the member `name` from `board`: every token of theirs on the board is revoked in the
   * same step, so every session started with one ends. An unknown member is `NotFound`.
   */
  async removeMember(board, name) {
    await this.#manage("DELETE", `${boardPath(board)}/members/${encodeURIComponent(name)}`, null);
  }
  /**
   * Mints a single-use invite into `board`. The answer holds the invite's secret, the only copy:
   * the caller shows it once and keeps it nowhere else. A request the server refuses (a kind and
   * role that do not go together, minutes out of range) is `InvalidInput` with its explanation.
   */
  async createInvite(board, request) {
    const body = { kind: request.kind, role: request.role, expires_in_minutes: request.expires_in_minutes };
    return this.#manage("POST", `${boardPath(board)}/invites`, isInviteCreated, { body });
  }
  /** The tokens of `board`, oldest first, revoked ones included: metadata only, never a secret. */
  async tokens(board) {
    return (await this.#manage("GET", `${boardPath(board)}/tokens`, isTokensBody)).tokens;
  }
  /**
   * Revokes the token `id` of `board`, which ends every session started with it. Revoking a
   * revoked token succeeds; an unknown id, or another board's, is `NotFound`.
   */
  async revokeToken(board, id) {
    await this.#manage("DELETE", `${boardPath(board)}/tokens/${encodeURIComponent(id)}`, null);
  }
  /** A members, invites or tokens call: a plain 409 there means the server is in local mode. */
  async #manage(method, path, check, options = {}) {
    try {
      return await this.#call(method, path, check, options);
    } catch (err) {
      throw conflictAs(err, () => new NeedsNetworkMode());
    }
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
    return this.#call("POST", `${boardPath(board)}/messages`, isPosted, options.signal === void 0 ? { body, headers } : { body, headers, signal: options.signal });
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

// src/limits.ts
var LIMITS = {
  /** Message text, in Unicode scalar values (code points), not UTF-16 units or bytes. */
  textChars: 1e4,
  labels: 32,
  labelKeyChars: 64,
  labelValueChars: 256,
  channelChars: 128,
  channelSegments: 8,
  idempotencyKeyChars: 128
};
var COUNTER_FROM = LIMITS.textChars * 9 / 10;
var SLUG = /^[a-z0-9._-]+$/;
var KEY_CHARS = /^[A-Za-z0-9._:-]+$/;
function charCount(s) {
  let count2 = 0;
  for (let i = 0; i < s.length; i++) {
    const unit = s.charCodeAt(i);
    if (unit >= 55296 && unit <= 56319 && i + 1 < s.length) {
      const next = s.charCodeAt(i + 1);
      if (next >= 56320 && next <= 57343) i++;
    }
    count2++;
  }
  return count2;
}

// src/local-name.ts
var LOCAL_NAME_KEY = "stigmer.localName";
var MAX_NAME_CHARS = 64;
function isValidName(name) {
  return name.length >= 1 && name.length <= MAX_NAME_CHARS && SLUG.test(name);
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

// src/messages.ts
var b = (name) => displayText(name);
var n = (x) => x.toLocaleString("en-US");
var MESSAGES = {
  unreachable: "Could not reach the server.",
  tooManyAttempts: "Too many attempts. Wait a minute and try again.",
  sessionEnded: "Your session ended. Sign in again.",
  notUnderstood: "The server's answer was not understood.",
  serverAnswered: (status) => `The server answered ${status}.`,
  // Every refusal reads the same, so nothing is revealed about which reason applied.
  tokenRefused: "That token is not valid, has expired or was revoked. (Archiving a board revokes its member and bridge tokens, and nobody can sign in to an archived board here.)",
  tokenEmpty: "Paste your token first.",
  signInFailed: "Sign-in did not work. Try again.",
  signOutFailed: "Sign-out did not work. Try again.",
  inviteRefused: "That invite did not work.",
  inviteEmpty: "Paste your invite first.",
  nameTaken: "That name is already taken on this board. Choose another name.",
  joinLocalMode: "This server runs in local mode, where there is nothing to join. Reload the page.",
  tokenSaveNow: "Save this token now. It is shown once.",
  copy: "Copy",
  copied: "Copied",
  copyFailed: "Copy did not work. Select the token and copy it yourself.",
  sessionNotStarted: "The session did not start. Keep the token and try again, or sign in with it later.",
  namePrompt: "Choose the name your messages are posted under",
  nameHint: `Lowercase letters, digits, dots, underscores and hyphens, up to ${MAX_NAME_CHARS} characters.`,
  nameInvalid: `Choose a name of lowercase letters, digits, dots, underscores or hyphens, up to ${MAX_NAME_CHARS} characters.`,
  retry: "Retry",
  boardsTitle: "Boards",
  boardsReadNote: "Reading a board needs that board's token. Sign out and sign in with it.",
  boardsLoading: "Loading boards...",
  boardsFailed: "Could not load the boards. Try again.",
  boardsEmpty: "No boards yet.",
  boardActive: "active",
  boardArchived: "archived",
  boardCurrent: "current",
  boardCreatedAt: "created ",
  boardMenu: "Board",
  boardMenuTitle: "Switch board",
  newBoard: "New board",
  createTitle: "Create a board",
  boardNameLabel: "Board name",
  boardNameHint: "1 to 64 lowercase letters, digits, dots, underscores or hyphens, not only dots. A board's name cannot be changed later.",
  boardNameEmpty: "Enter a board name.",
  boardNameTooLong: "A board name is at most 64 characters.",
  boardNameChars: "A board name uses only lowercase letters, digits, dots, underscores and hyphens.",
  boardNameDots: "A board name cannot be only dots.",
  createBoard: "Create board",
  boardExists: "A board with that name already exists.",
  createForbidden: "You do not have permission to create boards.",
  createRefused: (detail) => `The server refused the name: ${displayText(detail)}`,
  createFailed: "Could not create the board. Try again.",
  boardCreated: (name) => `Board ${b(name)} created.`,
  // Archiving. Each effect says exactly what the server does (ADR 0008, ADR 0018): posts are
  // refused; in network mode every member and bridge token of the board is revoked, admin tokens
  // are kept (they still read with the CLI), and no session can start or go on for an archived
  // board, so the page cannot open it again. Local mode has no tokens and reads archived boards.
  archiveBoard: "Archive board",
  archiveTitle: (name) => `Archive board ${b(name)}?`,
  archiveEffectLocal: "Nobody can post to it any more. You can still read it. This cannot be undone.",
  archiveEffectOwn: "Nobody can post to it any more, and its member and bridge tokens are revoked. Admin tokens are kept and can still read it with the command-line tool, but nobody can sign in to an archived board on this page, so you will be signed out. This cannot be undone.",
  archiveEffectInstance: "Nobody can post to it any more, and its member and bridge tokens are revoked. Its admins' tokens are kept and can still read it with the command-line tool, but nobody can sign in to an archived board on this page. This cannot be undone.",
  archiveTypeLabel: (name) => `Type ${b(name)} to confirm`,
  archiving: "Archiving...",
  archiveForbidden: "You do not have permission to archive this board.",
  archiveFailed: "Could not archive the board. Try again.",
  mainProtected: "The main board cannot be archived.",
  boardArchivedDone: (name) => `Board ${b(name)} archived.`,
  archivedSignedOut: (name) => `Board ${b(name)} was archived. Its member and bridge tokens were revoked, and nobody can sign in to an archived board on this page, so you are signed out.`,
  // Members, invites and tokens (a board admin, network mode). Each effect says what the server
  // does: removing a member revokes every token of theirs on the board in the same step, which
  // ends every session started with one; revoking a token ends every session started with it. The
  // server keeps no list of invites and has no way to withdraw one. Names come from the server and
  // go through displayText.
  viewConversation: "Conversation",
  viewManage: "Manage",
  viewSwitchLabel: "Board view",
  manageTitle: (name) => `Manage board ${b(name)}`,
  manageLocalNote: "Members, invites and tokens need network mode, and this server runs in local mode. To switch it, stop the server, run stigmerd admin enable-auth, then start the server again; the README says what network mode needs.",
  refresh: "Refresh",
  you: "you",
  membersTitle: "Members",
  membersLoading: "Loading members...",
  membersEmpty: "No members on this board.",
  membersOnlyYou: "You are the only member of this board. Create an invite below to add someone.",
  membersFailed: "Could not load the members. Try again.",
  lastSeen: "last seen ",
  neverSeen: "not seen yet",
  removeMember: "Remove",
  removeMemberConfirm: "Remove member",
  removing: "Removing...",
  removeTitle: (name) => `Remove ${b(name)} from board?`,
  removeEffect: "Every token they have on this board is revoked at once, so their command-line tool, agents and browser sessions stop working here. Their messages stay. To come back they need a new invite.",
  removeSelfTitle: "Remove yourself from this board?",
  removeSelfEffect: "Every token you have on this board is revoked at once, including the one this page signed in with, so you will be signed out. If you are the board's last admin, only the instance admin can add an admin again.",
  memberRemoved: (name) => `${b(name)} was removed from the board. Their tokens were revoked.`,
  memberGone: "That member is no longer on this board. Refresh to see the current list.",
  removedSelfSignedOut: (name) => `You removed yourself from board ${b(name)}. Your tokens on it were revoked, so you are signed out.`,
  invitesTitle: "Invite someone",
  invitesNote: "An invite lets one person or agent join this board once. The server keeps no list of invites, so an invite cannot be looked up or withdrawn later: it stops working once it is used or expires.",
  inviteKindLabel: "Who it is for",
  inviteKindHint: "A bridge is an intake bridge; it always has the bridge role.",
  inviteRoleLabel: "Role",
  inviteRoleHint: "Admins also manage members, invites and tokens. Members and bridges read and post.",
  inviteMinutesLabel: "Expires after (minutes)",
  inviteMinutesHint: (max, fallback) => `A whole number from 1 to ${n(max)} (7 days). The default is ${fallback} minutes.`,
  inviteMinutesInvalid: (max) => `Enter a whole number of minutes from 1 to ${n(max)}.`,
  kindHuman: "a person (human)",
  kindAgent: "an agent",
  kindBridge: "a bridge",
  createInvite: "Create invite",
  creatingInvite: "Creating...",
  inviteCreated: "Invite created. Copy it now: it is shown once.",
  inviteSecretLabel: "New invite (shown once)",
  inviteOnce: "Copy this invite now. It cannot be shown again: once you close it, it is gone from this page.",
  inviteFor: (kind, role) => `For ${kind}, role ${role}. Expires `,
  inviteHowToJoin: "Send it privately. A person opens this page, chooses Join with an invite on the sign-in screen and pastes it; an agent or script uses stigmer join.",
  inviteDone: "Done",
  inviteCopyFailed: "Copy did not work. The invite is selected: copy it with Ctrl+C or Cmd+C.",
  inviteCreateRefused: (detail) => `The server refused the invite: ${displayText(detail)}`,
  inviteFailed: "Could not create the invite. Try again.",
  inviteArchived: "This board is archived and takes no new members.",
  tokensTitle: "Tokens",
  tokensNote: "Each person or agent signs in with a token. Token secrets are never shown here; only the command-line tool or the join screen gives them out, once.",
  tokensLoading: "Loading tokens...",
  tokensEmpty: "No tokens on this board.",
  tokensFailed: "Could not load the tokens. Try again.",
  tokenActive: "active",
  tokenRevoked: "revoked",
  tokenExpired: "expired",
  tokenId: "id ",
  tokenExpires: "expires ",
  lastUsed: "last used ",
  neverUsed: "never used",
  revokeToken: "Revoke",
  revokeTokenConfirm: "Revoke token",
  revoking: "Revoking...",
  revokeTitle: (name, id) => `Revoke token ${b(id)} of ${b(name)}?`,
  revokeEffect: "It stops working at once, for the command-line tool, agents and every browser session started with it. This cannot be undone. Their other tokens keep working.",
  revokeOwnEffect: "This is one of your own tokens. It stops working at once, for the command-line tool and every browser session started with it: if this page signed in with it, you will be signed out. This cannot be undone.",
  tokenRevokedDone: (id) => `Token ${b(id)} revoked.`,
  tokenGone: "That token was not found on this board. Refresh to see the current list.",
  ownTokenSignedOut: "You revoked the token this page signed in with, so you are signed out.",
  manageForbidden: "You do not have permission to manage this board's members, invites and tokens.",
  manageLocalMode: "This server runs in local mode, which has no members, invites or tokens. Reload the page.",
  actionFailed: "That did not work. Try again.",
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
  replyLabel: "Reply to this thread",
  firstMessageLabel: "First message",
  newThread: "New thread",
  newThreadIn: "Start a new thread",
  channelLabel: "Channel",
  channelHint: `Lowercase letters, digits, . _ - and / between up to ${LIMITS.channelSegments} parts, at most ${LIMITS.channelChars} characters. A new name makes a new channel.`,
  labelsLabel: "Labels",
  labelsCount: (n2) => `Labels (${n2})`,
  addLabelLabel: "Add a label",
  pendingLabel: (label) => `Add or clear "${label}" before sending.`,
  labelsHint: "Press Enter to add. Labels are fixed once posted.",
  sendHint: "Ctrl+Enter or Cmd+Enter sends; Enter starts a new line.",
  replyRegion: "Reply",
  add: "Add",
  labelsToPost: "Labels to post",
  removeLabel: (label) => `Remove label ${label}`,
  send: "Send",
  sending: "Sending...",
  cancel: "Cancel",
  posted: "Message posted",
  archived: "This board is archived. You can still read it.",
  counter: (used) => `${n(used)} of ${n(LIMITS.textChars)}`,
  counterNear: (used) => `${n(used)} of ${n(LIMITS.textChars)} characters used.`,
  counterOver: (used) => `${n(used - LIMITS.textChars)} ${used - LIMITS.textChars === 1 ? "character" : "characters"} over the limit of ${n(LIMITS.textChars)}. Shorten the message to send it.`,
  textEmpty: "Write a message first.",
  textNul: "The message cannot contain a NUL character.",
  channelEmpty: "Choose a channel first.",
  channelTooLong: `A channel is at most ${LIMITS.channelChars} characters.`,
  channelTooDeep: `A channel has at most ${LIMITS.channelSegments} parts separated by /.`,
  channelEmptyPart: "A channel cannot start or end with /, or have // in it.",
  channelChars: "A channel uses only lowercase letters, digits, dots, underscores, hyphens and /.",
  labelShape: "Labels look like key=value.",
  labelKey: `A label key uses only lowercase letters, digits, dots, underscores and hyphens, up to ${LIMITS.labelKeyChars} characters.`,
  labelValue: `A label value is 1 to ${LIMITS.labelValueChars} characters.`,
  labelNul: "A label cannot contain a NUL character.",
  tooManyLabels: `A message can have at most ${LIMITS.labels} labels.`,
  postUnreachable: "Could not reach the server. Your message was not lost: try again.",
  postServerFailed: "The server could not post the message. Your message was not lost: try again.",
  postForbidden: "You do not have permission to post here.",
  postThreadNotFound: "This thread was not found.",
  postTooLarge: `The message is too large. A message holds at most ${n(LIMITS.textChars)} characters and ${LIMITS.labels} labels.`,
  postKeyReused: "The message changed while an earlier try was still unanswered. Send it again.",
  postTimedOut: "The server did not answer in time. Your message may or may not have been saved: try again (it will not be posted twice).",
  postKeyFailed: "The page could not prepare this message for sending. Reload the page and try again.",
  postNotUnderstood: "The server's answer was not understood. Check the conversation before you send again.",
  postRefused: (detail) => `The server refused the message: ${detail}`,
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
    api.onSessionEnded = () => this.#set({ kind: "signed-out", notice: this.#endedNotice ?? MESSAGES.sessionEnded });
  }
  api;
  #phase = { kind: "loading" };
  #listeners = /* @__PURE__ */ new Set();
  /** The server's mode, once known: a 401 from whoami means network mode. */
  #mode = null;
  /**
   * Local mode: the board the page shows, chosen with the board switcher. Kept in memory only (no
   * storage, nothing in the URL), so a reload opens `main` again; changing name keeps it.
   */
  localBoard = "main";
  /** What a session ending under the page says, while the page knows a better reason than the generic one. */
  #endedNotice = null;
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
  /**
   * The board this session's credential belongs to was archived from this page. The server ends
   * every session of an archived board (ADR 0018), so the page signs out at once, saying why, and
   * forgets the request token without a request: a 401 still on its way does not replace the
   * notice with the generic one.
   */
  boardArchived(board) {
    this.api.forgetSession();
    this.#set({ kind: "signed-out", notice: MESSAGES.archivedSignedOut(board) });
  }
  /**
   * The signed-in admin removed themselves from `board`. The server revoked every token of theirs
   * on it in the same step, this page's own included, so the session has ended: sign out at once,
   * saying why, and forget the request token so a 401 on its way does not replace the notice.
   */
  removedSelf(board) {
    this.api.forgetSession();
    this.#set({ kind: "signed-out", notice: MESSAGES.removedSelfSignedOut(board) });
  }
  /**
   * One of the signed-in person's own tokens was revoked. The server does not say which token a
   * session was started with, so the page asks whether its session still holds: if not, it was
   * this one, and the page signs out saying so (also when another request's 401 got there first).
   * True when signed out. Any other failure leaves the next request to tell.
   */
  async ownTokenRevoked() {
    this.#endedNotice = MESSAGES.ownTokenSignedOut;
    try {
      await this.api.session();
      return false;
    } catch (err) {
      if (!(err instanceof Unauthorized)) return false;
      const phase = this.#phase;
      if (!(phase.kind === "signed-out" && phase.notice === MESSAGES.ownTokenSignedOut)) {
        this.api.forgetSession();
        this.#set({ kind: "signed-out", notice: MESSAGES.ownTokenSignedOut });
      }
      return true;
    } finally {
      this.#endedNotice = null;
    }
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
  if (buttons.some((b2) => b2.disabled)) return;
  for (const b2 of buttons) b2.disabled = true;
  try {
    await work();
  } finally {
    for (const b2 of buttons) b2.disabled = false;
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

// src/board-load.ts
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
function withLatest(held, page) {
  const last = held.replies.at(-1);
  const i = last === void 0 || held.root.id !== page.root.id ? -1 : page.replies.findIndex((m) => m.id === last.id);
  if (i < 0) return page;
  return { ...held, replies: [...held.replies, ...page.replies.slice(i + 1)], has_more_after: page.has_more_after, next_after: page.next_after };
}
function mergeThreads(listed, page) {
  const fresh = new Map(page.map((t) => [t.thread_id, t]));
  const merged = listed.map((t) => fresh.get(t.thread_id) ?? t);
  const seen2 = new Set(listed.map((t) => t.thread_id));
  for (const t of page) {
    if (!seen2.has(t.thread_id)) {
      seen2.add(t.thread_id);
      merged.push(t);
    }
  }
  return merged;
}

// src/board.ts
var KNOWN_POSTS = 1e3;
var THREAD_PAGE = 50;
var MESSAGE_PAGE = 200;
var MESSAGE_KINDS = /* @__PURE__ */ new Set(["thread.created", "message.replied"]);
var COALESCE_MS = 200;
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
    unread: {},
    archived: false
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
  /** Messages this page posted and has already shown (the newest KNOWN_POSTS): their events need no reload. */
  #known = /* @__PURE__ */ new Set();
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
  /**
   * Loads the open thread's newest MESSAGE_PAGE replies (`keep`: showing the old one meanwhile,
   * and keeping the earlier replies it holds when the new page reaches back to them).
   */
  async loadThread(keep = false) {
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
  async loadEarlier() {
    const t = this.#s.thread;
    if (t?.state !== "ready" || !t.value.has_more_before || t.value.prev_before === void 0) return;
    const { root: root2, prev_before: before } = t.value;
    const same = (now) => !this.#disposed && now?.state === "ready" && now.value.root.id === root2.id && now.value.prev_before === before;
    try {
      const page = await this.api.thread(this.board, root2.id, { before, limit: MESSAGE_PAGE });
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
  async loadInfo() {
    try {
      const info = await this.api.board(this.board);
      if (!this.#disposed && info.archived !== this.#s.archived) this.#set({ archived: info.archived });
    } catch {
    }
  }
  /** A post was refused because the board is archived. */
  markArchived() {
    if (!this.#s.archived) this.#set({ archived: true });
  }
  /** Remembers a posted message, forgetting the oldest beyond KNOWN_POSTS (a Set keeps insertion order). */
  #remember(id) {
    this.#known.add(id);
    if (this.#known.size <= KNOWN_POSTS) return;
    const oldest = this.#known.values().next().value;
    if (oldest !== void 0) this.#known.delete(oldest);
  }
  /**
   * Shows a reply this page posted: the open thread gains it at once (once: a message already
   * there, from a replay or a live reload, is not added again), and the selected channel's
   * threads reload quietly for the new reply count.
   */
  posted(message) {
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
  async postedThread(message) {
    this.#remember(message.id);
    this.#threadGen++;
    this.#set({ threadId: message.id, threadChannel: message.channel, thread: ready({ root: message, replies: [], has_more_after: false, has_more_before: false }) });
    const { channels, channel } = this.#s;
    const listed = channels.state === "ready" && channels.value.some((c) => c.path === message.channel);
    const work = [];
    work.push(channel !== null && isUnder(message.channel, channel) ? this.#reloadThreads() : this.selectChannel(message.channel));
    if (!listed) work.push(this.loadChannels("quiet"));
    await Promise.all(work);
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
    for (const [channel, n2] of Object.entries(this.#s.unread)) if (!isUnder(channel, path)) next[channel] = n2;
    return next;
  }
  /** Takes in live events: counts unread ones and schedules the reloads they call for. */
  applyEvents(events) {
    if (this.#disposed) return;
    const { channels, channel, threadId } = this.#s;
    const listed = channels.state === "ready" ? new Set(channels.value.map((c) => c.path)) : null;
    let unread = null;
    for (const e of events) {
      if (!MESSAGE_KINDS.has(e.kind)) continue;
      if (this.#known.has(e.message_id)) {
        this.#seen.set(e.channel, Math.max(e.seq, this.#seen.get(e.channel) ?? 0));
        continue;
      }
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

// src/compose.ts
var POST_TIMEOUT_MS = 3e4;
var targetKey = (t) => t.kind === "reply" ? `thread:${t.thread}` : "new";
var emptyDraft = () => ({ text: "", labels: [], labelInput: "", channel: "", key: null, keyFor: null, error: null });
var Drafts = class {
  #drafts = /* @__PURE__ */ new Map();
  /** The draft for `target`, made empty the first time. */
  get(target) {
    const key = targetKey(target);
    let draft = this.#drafts.get(key);
    if (draft === void 0) {
      draft = emptyDraft();
      this.#drafts.set(key, draft);
    }
    return draft;
  }
  /** Forgets the draft for `target` (after a success). */
  drop(target) {
    this.#drafts.delete(targetKey(target));
  }
  /** Forgets every draft. */
  clear() {
    this.#drafts.clear();
  }
  get size() {
    return this.#drafts.size;
  }
};
var lastResort = 0;
function randomKey(source = globalThis) {
  const crypto = source.crypto;
  if (typeof crypto?.randomUUID === "function") return crypto.randomUUID();
  if (typeof crypto?.getRandomValues === "function") {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    return Array.from(bytes, (b2) => b2.toString(16).padStart(2, "0")).join("");
  }
  lastResort++;
  return `k-${Date.now().toString(36)}-${lastResort.toString(36)}-${Math.random().toString(36).slice(2)}`;
}
function requestOf(target, draft) {
  return JSON.stringify([targetKey(target), target.kind === "new" ? draft.channel : null, draft.text, draft.labels]);
}
function keyForSend(target, draft, make = randomKey) {
  const request = requestOf(target, draft);
  if (draft.key !== null && draft.keyFor === request) return draft.key;
  const key = make();
  if (key.length < 1 || key.length > LIMITS.idempotencyKeyChars || !KEY_CHARS.test(key)) throw new Error("bad idempotency key");
  draft.key = key;
  draft.keyFor = request;
  return key;
}
function textProblem(text) {
  if (text.trim() === "") return MESSAGES.textEmpty;
  if (text.includes("\0")) return MESSAGES.textNul;
  if (charCount(text) > LIMITS.textChars) return MESSAGES.counterOver(charCount(text));
  return null;
}
function channelProblem(raw) {
  if (raw === "") return MESSAGES.channelEmpty;
  if (raw.length > LIMITS.channelChars) return MESSAGES.channelTooLong;
  const parts = raw.split("/");
  if (parts.some((p) => p === "")) return MESSAGES.channelEmptyPart;
  if (parts.some((p) => !SLUG.test(p))) return MESSAGES.channelChars;
  if (parts.length > LIMITS.channelSegments) return MESSAGES.channelTooDeep;
  return null;
}
function parseLabel(raw, labels) {
  const at = raw.indexOf("=");
  if (at < 0) return { error: MESSAGES.labelShape };
  const key = raw.slice(0, at).trim();
  const value = raw.slice(at + 1).trim();
  if (key.includes("\0") || value.includes("\0")) return { error: MESSAGES.labelNul };
  if (key === "" && value === "") return { error: MESSAGES.labelShape };
  if (key.length > LIMITS.labelKeyChars || !SLUG.test(key)) return { error: MESSAGES.labelKey };
  const n2 = charCount(value);
  if (n2 < 1 || n2 > LIMITS.labelValueChars) return { error: MESSAGES.labelValue };
  if (labels.some((l) => l.key === key && l.value === value)) return { duplicate: true };
  if (labels.length >= LIMITS.labels) return { error: MESSAGES.tooManyLabels };
  return { label: { key, value } };
}
function postFailure(err, target) {
  const say = (text) => ({ text, archived: false });
  if (err instanceof BoardArchived) return { text: MESSAGES.archived, archived: true };
  if (err instanceof Network) return say(MESSAGES.postUnreachable);
  if (err instanceof Forbidden) return say(MESSAGES.postForbidden);
  if (err instanceof NotFound) return say(target.kind === "reply" ? MESSAGES.postThreadNotFound : MESSAGES.boardNotFound);
  if (err instanceof TooLarge) return say(MESSAGES.postTooLarge);
  if (err instanceof RateLimited) return say(MESSAGES.slowDown);
  if (err instanceof InvalidInput) return say(MESSAGES.postRefused(displayText(err.detail)));
  if (err instanceof Unauthorized) return say(MESSAGES.sessionEnded);
  if (err instanceof ApiError && err.status === 409) return say(MESSAGES.postKeyReused);
  if (err instanceof ApiError && err.status >= 500) return say(MESSAGES.postServerFailed);
  return say(MESSAGES.postNotUnderstood);
}
var keyRefused = (err) => err instanceof ApiError && err.status === 409 && !(err instanceof BoardArchived);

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

// src/boards.ts
var BOARD_NAME_MAX = 64;
var NAME_CHARS = /^[a-z0-9._-]+$/;
var DOTS_ONLY = /^\.+$/;
function boardNameProblem(name) {
  if (name === "") return MESSAGES.boardNameEmpty;
  if (!NAME_CHARS.test(name)) return MESSAGES.boardNameChars;
  if (name.length > BOARD_NAME_MAX) return MESSAGES.boardNameTooLong;
  if (DOTS_ONLY.test(name)) return MESSAGES.boardNameDots;
  return null;
}
var archivable = (board) => board !== "main";
function archiveFailure(err) {
  if (err instanceof BoardProtected) return MESSAGES.mainProtected;
  if (err instanceof Forbidden) return MESSAGES.archiveForbidden;
  if (err instanceof NotFound) return MESSAGES.boardNotFound;
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.archiveFailed;
}
function createFailure(err) {
  if (err instanceof BoardExists) return MESSAGES.boardExists;
  if (err instanceof Forbidden) return MESSAGES.createForbidden;
  if (err instanceof InvalidInput) return MESSAGES.createRefused(err.detail);
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.createFailed;
}

// src/ui/confirm.ts
function confirmPanel(options) {
  let working = false;
  const ready2 = () => options.ready?.() ?? true;
  const error = alertLine();
  const cancel = button(MESSAGES.cancel, () => {
    if (!working) options.onCancel();
  }, "plain");
  const confirm = button(options.action, () => void go(), "primary");
  setAttr(confirm, "class", "button danger");
  const sync = () => {
    confirm.disabled = working || !ready2();
    cancel.disabled = working;
    for (const control of options.controls ?? []) control.disabled = working;
    confirm.textContent = working ? options.working : options.action;
  };
  const go = async () => {
    if (working || !ready2()) return;
    working = true;
    error.textContent = "";
    sync();
    try {
      await options.run();
      working = false;
      sync();
    } catch (err) {
      working = false;
      sync();
      error.textContent = options.failure(err);
      (options.afterError?.() ?? cancel).focus();
    }
  };
  const parts = [
    h("h2", { id: `${options.id}-title`, class: "section-title" }, options.title),
    h("p", { id: `${options.id}-desc` }, options.effect)
  ];
  if (options.field !== void 0) parts.push(options.field);
  const root2 = h(
    "section",
    {
      class: options.className ?? "action-confirm",
      role: "alertdialog",
      "aria-labelledby": `${options.id}-title`,
      "aria-describedby": `${options.id}-desc`
    },
    ...parts,
    error,
    h("div", { class: "actions" }, cancel, confirm)
  );
  root2.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    if (!working) options.onCancel();
  });
  sync();
  return { root: root2, cancel, sync, go, working: () => working };
}

// src/ui/board-archive.ts
var EFFECT = {
  local: MESSAGES.archiveEffectLocal,
  own: MESSAGES.archiveEffectOwn,
  instance: MESSAGES.archiveEffectInstance
};
function archivePanel(board, effect, archive, onCancel) {
  const name = input("archive-confirm-name", "text");
  const panel2 = confirmPanel({
    id: "archive",
    className: "archive-confirm",
    title: MESSAGES.archiveTitle(board),
    effect: EFFECT[effect],
    action: MESSAGES.archiveBoard,
    working: MESSAGES.archiving,
    field: field(MESSAGES.archiveTypeLabel(board), name),
    controls: [name],
    ready: () => name.value === board,
    run: archive,
    failure: archiveFailure,
    afterError: () => name,
    onCancel
  });
  name.addEventListener("input", () => panel2.sync());
  onEnter(name, () => void panel2.go());
  return { root: panel2.root, cancel: panel2.cancel };
}

// src/ui/board-create.ts
function createBoardForm(create, onCreated) {
  const name = input("board-name", "text", { withHint: true });
  const error = alertLine();
  setAttr(error, "id", "board-name-error");
  setAttr(name, "aria-describedby", "board-name-hint board-name-error");
  const refuse = (text) => {
    error.textContent = text;
    setAttr(name, "aria-invalid", "true");
    name.focus();
  };
  const submit = async () => {
    const value = name.value;
    const problem = boardNameProblem(value);
    if (problem !== null) {
      refuse(problem);
      return;
    }
    error.textContent = "";
    setAttr(name, "aria-invalid", "false");
    let board;
    try {
      board = await create(value);
    } catch (err) {
      refuse(createFailure(err));
      return;
    }
    name.value = "";
    onCreated(board);
  };
  const send = button(MESSAGES.createBoard, () => void busy([send], submit));
  onEnter(name, () => void busy([send], submit));
  const root2 = h(
    "section",
    { class: "board-create", "aria-labelledby": "board-create-title" },
    h("h2", { id: "board-create-title", class: "section-title" }, MESSAGES.createTitle),
    field(MESSAGES.boardNameLabel, name, MESSAGES.boardNameHint),
    error,
    h("div", { class: "actions" }, send)
  );
  return { root: root2, field: name };
}

// src/ui/format.ts
var DATE_TIME = new Intl.DateTimeFormat(void 0, { dateStyle: "medium", timeStyle: "short" });
var count = (n2, one, many) => `${n2} ${n2 === 1 ? one : many}`;
function timeLabel(atMs) {
  const date = new Date(atMs);
  const valid = !Number.isNaN(date.getTime());
  return h("span", { class: "time", title: valid ? date.toISOString() : "" }, valid ? DATE_TIME.format(date) : "unknown time");
}

// src/ui/boards.ts
function stateTag(archived) {
  return h("span", { class: "tag board-state", "data-state": archived ? "archived" : "active" }, archived ? MESSAGES.boardArchived : MESSAGES.boardActive);
}
function boardsScreen(api, status) {
  let list = loading;
  let gen = 0;
  let gone = false;
  let closeConfirm = () => {
  };
  const area = h("div", { class: "board-list-area" });
  const title = h("h2", { id: "boards-title", class: "screen-title", tabindex: "-1" }, MESSAGES.boardsTitle);
  const row2 = (board) => {
    const li = h("li", { class: "board-row" });
    const facts = h(
      "div",
      { class: "board-facts" },
      h("span", { class: "board-name" }, displayText(board.id)),
      stateTag(board.archived),
      h("span", { class: "board-created" }, MESSAGES.boardCreatedAt, timeLabel(board.created_at_ms))
    );
    li.append(facts);
    if (board.archived) return li;
    if (!archivable(board.id)) {
      li.append(h("div", { class: "board-actions" }, h("p", { class: "hint protected" }, MESSAGES.mainProtected)));
      return li;
    }
    const slot = h("div", { class: "confirm-slot" });
    const start = button(MESSAGES.archiveBoard, () => {
      closeConfirm();
      const panel2 = archivePanel(
        board.id,
        "instance",
        async () => {
          const archived = await api.archiveBoard(board.id);
          closeConfirm = () => {
          };
          update(archived);
          status.textContent = MESSAGES.boardArchivedDone(archived.id);
          title.focus();
        },
        () => closeConfirm(true)
      );
      closeConfirm = (refocus = false) => {
        slot.replaceChildren();
        start.disabled = false;
        closeConfirm = () => {
        };
        if (refocus) start.focus();
      };
      start.disabled = true;
      slot.replaceChildren(panel2.root);
      panel2.cancel.focus();
    }, "plain");
    li.append(h("div", { class: "board-actions" }, start), slot);
    return li;
  };
  const draw = () => {
    if (list.state === "loading") {
      area.replaceChildren(h("p", { class: "hint" }, MESSAGES.boardsLoading));
      return;
    }
    if (list.state === "failed") {
      const { text, retry } = readError(list.error, MESSAGES.boardsFailed);
      const parts = [h("p", { class: "error", role: "alert" }, text)];
      if (retry) parts.push(button(MESSAGES.retry, () => void load(), "plain"));
      area.replaceChildren(...parts);
      return;
    }
    const boards = list.value;
    closeConfirm = () => {
    };
    const ul = h("ul", { class: "board-rows", "aria-labelledby": "boards-title" }, ...boards.map(row2));
    area.replaceChildren(boards.length === 0 ? h("p", { class: "hint" }, MESSAGES.boardsEmpty) : ul);
    if (list.refreshing) setAttr(area, "aria-busy", "true");
    else setAttr(area, "aria-busy", "false");
  };
  const load = async () => {
    const mine = ++gen;
    list = begin(list, true);
    draw();
    try {
      const boards = await api.boards();
      if (mine === gen && !gone) list = ready(boards);
    } catch (error) {
      if (mine === gen && !gone) list = failed(list, error);
    }
    if (!gone) draw();
  };
  const update = (board) => {
    gen++;
    if (list.state !== "ready") return void load();
    const has = list.value.some((x) => x.id === board.id);
    list = ready(has ? list.value.map((x) => x.id === board.id ? board : x) : [...list.value, board]);
    draw();
  };
  const create = createBoardForm(
    (name) => api.createBoard(name),
    (board) => {
      update(board);
      status.textContent = MESSAGES.boardCreated(board.id);
    }
  );
  const root2 = h(
    "section",
    { class: "boards-screen", "aria-labelledby": "boards-title" },
    title,
    h("p", { class: "lede" }, MESSAGES.boardsReadNote),
    area,
    create.root
  );
  void load();
  return {
    root: root2,
    focus: title,
    dispose: () => {
      gone = true;
    }
  };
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
  const retry = button(MESSAGES.retry, onRetry, "plain");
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

// src/manage.ts
var INVITE_DEFAULT_MINUTES = 60;
var INVITE_MAX_MINUTES = 7 * 24 * 60;
var INVITE_KINDS = ["human", "agent", "bridge"];
var rolesFor = (kind) => kind === "bridge" ? ["bridge"] : ["member", "admin"];
function parseMinutes(raw) {
  const text = raw.trim();
  if (!/^\d{1,6}$/.test(text)) return null;
  const minutes = Number(text);
  return minutes >= 1 && minutes <= INVITE_MAX_MINUTES ? minutes : null;
}
function tokenState(token, nowMs) {
  if (token.revoked) return "revoked";
  return nowMs >= token.expires_at_ms ? "expired" : "active";
}
function manageFailure(err, fallback, notFound = MESSAGES.boardNotFound) {
  if (err instanceof Forbidden) return MESSAGES.manageForbidden;
  if (err instanceof NotFound) return notFound;
  if (err instanceof NeedsNetworkMode) return MESSAGES.manageLocalMode;
  if (err instanceof BoardArchived) return MESSAGES.inviteArchived;
  if (err instanceof InvalidInput) return MESSAGES.inviteCreateRefused(err.detail);
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return fallback;
}
var retryable2 = (err) => !(err instanceof Forbidden || err instanceof NotFound || err instanceof NeedsNetworkMode);

// src/ui/invites.ts
var KIND_WORDS = {
  human: MESSAGES.kindHuman,
  agent: MESSAGES.kindAgent,
  bridge: MESSAGES.kindBridge
};
function select(id, hint) {
  const props = { id, name: id };
  if (hint) props["aria-describedby"] = `${id}-hint`;
  return h("select", props);
}
function fill(control, choices) {
  control.replaceChildren(...choices.map(([value, words]) => h("option", { value }, words)));
  control.value = choices[0]?.[0] ?? "";
}
function row(label, control, hint) {
  return h("div", { class: "field" }, h("label", { for: control.id }, label), control, h("p", { id: `${control.id}-hint`, class: "hint" }, hint));
}
function invitesSection(ctx) {
  let gone = false;
  const kind = select("invite-kind", true);
  const role = select("invite-role", true);
  fill(kind, INVITE_KINDS.map((k) => [k, KIND_WORDS[k]]));
  const roles = () => fill(role, rolesFor(kind.value).map((r) => [r, r]));
  roles();
  kind.addEventListener("change", roles);
  const minutes = h("input", {
    id: "invite-minutes",
    name: "invite-minutes",
    type: "number",
    min: "1",
    max: String(INVITE_MAX_MINUTES),
    autocomplete: "off",
    "aria-describedby": "invite-minutes-hint"
  });
  minutes.value = String(INVITE_DEFAULT_MINUTES);
  const error = alertLine();
  const result = h("div", { class: "invite-result" });
  let box = null;
  const clear = () => {
    if (box !== null) box.value = "";
    box = null;
    result.replaceChildren();
  };
  const create = button(MESSAGES.createInvite, () => void busy([create], submit));
  const show = (secret, expiresAtMs, forKind, forRole) => {
    const shown = input("new-invite", "text", { readOnly: true });
    shown.value = secret;
    box = shown;
    const copied = h("span", { class: "copied", role: "status" });
    const copyError = alertLine();
    const copy = button(
      MESSAGES.copy,
      () => {
        const current = box;
        if (current === null) return;
        copyError.textContent = "";
        void ctx.copy(current.value).then(
          () => {
            copied.textContent = MESSAGES.copied;
          },
          () => {
            copied.textContent = "";
            current.focus();
            current.select();
            copyError.textContent = MESSAGES.inviteCopyFailed;
          }
        );
      },
      "plain"
    );
    const done = button(MESSAGES.inviteDone, () => {
      clear();
      ctx.status.textContent = "";
      create.focus();
    });
    result.replaceChildren(
      h("p", { class: "warning" }, MESSAGES.inviteOnce),
      field(MESSAGES.inviteSecretLabel, shown),
      copyError,
      h("div", { class: "actions" }, copy, copied, done),
      h("p", { class: "hint" }, MESSAGES.inviteFor(KIND_WORDS[forKind], forRole), timeLabel(expiresAtMs), "."),
      h("p", { class: "hint" }, MESSAGES.inviteHowToJoin)
    );
    shown.focus();
  };
  const submit = async () => {
    clear();
    error.textContent = "";
    const asked = parseMinutes(minutes.value);
    if (asked === null) {
      error.textContent = MESSAGES.inviteMinutesInvalid(INVITE_MAX_MINUTES);
      minutes.focus();
      return;
    }
    const forKind = kind.value;
    const forRole = role.value;
    create.textContent = MESSAGES.creatingInvite;
    try {
      const made = await ctx.store.api.createInvite(ctx.board, { kind: forKind, role: forRole, expires_in_minutes: asked });
      if (gone) return;
      ctx.status.textContent = MESSAGES.inviteCreated;
      show(made.invite, made.expires_at_ms, forKind, forRole);
    } catch (err) {
      if (!gone) error.textContent = manageFailure(err, MESSAGES.inviteFailed);
    } finally {
      create.textContent = MESSAGES.createInvite;
    }
  };
  const root2 = h(
    "section",
    { class: "manage-section", "aria-labelledby": "invites-title" },
    h("h2", { id: "invites-title", class: "section-title" }, MESSAGES.invitesTitle),
    h("p", { class: "hint" }, MESSAGES.invitesNote),
    h(
      "div",
      { class: "invite-form" },
      row(MESSAGES.inviteKindLabel, kind, MESSAGES.inviteKindHint),
      row(MESSAGES.inviteRoleLabel, role, MESSAGES.inviteRoleHint),
      row(MESSAGES.inviteMinutesLabel, minutes, MESSAGES.inviteMinutesHint(INVITE_MAX_MINUTES, INVITE_DEFAULT_MINUTES))
    ),
    error,
    h("div", { class: "actions" }, create),
    result
  );
  return {
    root: root2,
    dispose: () => {
      gone = true;
      clear();
    }
  };
}

// src/ui/manage-list.ts
var Confirmations = class {
  #open = null;
  #count = 0;
  #listeners = /* @__PURE__ */ new Set();
  /** True while a confirmation is open. */
  get isOpen() {
    return this.#open !== null;
  }
  /** Calls `fn` when a confirmation opens or closes. */
  subscribe(fn) {
    this.#listeners.add(fn);
  }
  #changed() {
    for (const fn of this.#listeners) fn();
  }
  ask = (start, slot, confirm) => {
    if (this.#open?.working() === true) return;
    this.#open?.close(false);
    const close = (refocus) => {
      slot.replaceChildren();
      start.disabled = false;
      if (this.#open?.slot === slot) {
        this.#open = null;
        this.#changed();
      }
      if (refocus) start.focus();
    };
    const panel2 = confirmPanel({
      ...confirm,
      id: `confirm-${++this.#count}`,
      run: async () => {
        await confirm.run();
        close(false);
        confirm.done?.();
      },
      onCancel: () => close(true)
    });
    this.#open = { slot, close, working: panel2.working };
    start.disabled = true;
    slot.replaceChildren(panel2.root);
    this.#changed();
    panel2.cancel.focus();
  };
  /** Closes the open confirmation if it is inside `area` (whose rows are being redrawn) and idle. */
  dropWithin(area) {
    const open = this.#open;
    if (open !== null && !open.working() && area.contains(open.slot)) open.close(false);
  }
  /** Closes whatever is open (the view is going). */
  closeAll() {
    this.#open?.close(false);
  }
};
function listSection(options) {
  let list = loading;
  let gen = 0;
  let gone = false;
  const titleId = `${options.id}-title`;
  const area = h("div", { class: "manage-list-area" });
  const ask = options.confirmations.ask;
  const draw = () => {
    options.confirmations.dropWithin(area);
    if (list.state === "loading") {
      area.replaceChildren(h("p", { class: "hint" }, options.loadingText));
      return;
    }
    if (list.state === "failed") {
      const parts3 = [h("p", { class: "error", role: "alert" }, manageFailure(list.error, options.failedText))];
      if (retryable2(list.error)) parts3.push(button(MESSAGES.retry, () => void load(false), "plain"));
      area.replaceChildren(...parts3);
      return;
    }
    const items = list.value;
    const parts2 = [];
    if (list.refreshError !== void 0) {
      parts2.push(h("p", { class: "error", role: "alert" }, manageFailure(list.refreshError, options.failedText)));
    }
    if (items.length === 0) {
      parts2.push(h("p", { class: "hint" }, options.emptyText));
    } else {
      parts2.push(h("ul", { class: "manage-rows", "aria-labelledby": titleId }, ...items.map((item) => options.row(item, ask))));
      const extra = options.extra?.(items) ?? null;
      if (extra !== null) parts2.push(h("p", { class: "hint" }, extra));
    }
    area.replaceChildren(...parts2);
    setAttr(area, "aria-busy", list.refreshing ? "true" : "false");
  };
  const load = async (keep) => {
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
  const parts = [title];
  if (options.note !== void 0) parts.push(h("p", { class: "hint" }, options.note));
  const root2 = h("section", { class: "manage-section", "aria-labelledby": titleId }, ...parts, area);
  void load(false);
  return {
    root: root2,
    focus: () => title.focus(),
    reload: () => load(true),
    dispose: () => {
      gone = true;
    }
  };
}
function tags(role, kind, mine) {
  const out = [];
  if (mine) out.push(h("span", { class: "tag tag-you" }, MESSAGES.you));
  out.push(h("span", { class: "tag" }, role));
  if (kind !== null) out.push(h("span", { class: "tag" }, kind));
  return out;
}

// src/ui/members.ts
var seen = (atMs) => h("span", { class: "manage-meta" }, ...atMs === null ? [MESSAGES.neverSeen] : [MESSAGES.lastSeen, timeLabel(atMs)]);
function membersSection(ctx, onRemoved) {
  const api = ctx.store.api;
  const row2 = (member, ask) => {
    const mine = member.name === ctx.me;
    const slot = h("div", { class: "confirm-slot" });
    const start = button(
      MESSAGES.removeMember,
      () => ask(start, slot, {
        title: mine ? MESSAGES.removeSelfTitle : MESSAGES.removeTitle(member.name),
        effect: mine ? MESSAGES.removeSelfEffect : MESSAGES.removeEffect,
        action: MESSAGES.removeMemberConfirm,
        working: MESSAGES.removing,
        failure: (err) => manageFailure(err, MESSAGES.actionFailed, MESSAGES.memberGone),
        run: async () => {
          await api.removeMember(ctx.board, member.name);
          if (mine) ctx.store.removedSelf(ctx.board);
          else ctx.status.textContent = MESSAGES.memberRemoved(member.name);
        },
        // After the panel has closed: the lists are read again (the page has gone if it was you).
        done: () => {
          if (mine) return;
          section.focus();
          onRemoved();
        }
      }),
      "plain"
    );
    return h(
      "li",
      { class: "manage-row" },
      h("div", { class: "manage-facts" }, h("span", { class: "manage-name" }, displayText(member.name)), ...tags(member.role, member.kind, mine), seen(member.last_seen_ms)),
      h("div", { class: "manage-actions" }, start),
      slot
    );
  };
  const section = listSection({
    id: "members",
    title: MESSAGES.membersTitle,
    loadingText: MESSAGES.membersLoading,
    failedText: MESSAGES.membersFailed,
    emptyText: MESSAGES.membersEmpty,
    extra: (members) => members.length === 1 && members[0]?.name === ctx.me ? MESSAGES.membersOnlyYou : null,
    load: () => api.members(ctx.board),
    row: row2,
    confirmations: ctx.confirmations
  });
  return section;
}

// src/ui/tokens.ts
var STATE_WORDS = {
  active: MESSAGES.tokenActive,
  revoked: MESSAGES.tokenRevoked,
  expired: MESSAGES.tokenExpired
};
function tokensSection(ctx) {
  const api = ctx.store.api;
  let section = null;
  const row2 = (token, ask) => {
    const mine = token.principal === ctx.me;
    const state = tokenState(token, ctx.now());
    const facts = h(
      "div",
      { class: "manage-facts" },
      h("span", { class: "manage-name" }, displayText(token.principal)),
      ...tags(token.role, null, mine),
      h("span", { class: "tag token-state", "data-state": state }, STATE_WORDS[state]),
      h("span", { class: "manage-meta" }, MESSAGES.tokenId, h("code", null, displayText(token.id))),
      h("span", { class: "manage-meta" }, MESSAGES.tokenExpires, timeLabel(token.expires_at_ms)),
      h("span", { class: "manage-meta" }, ...token.last_seen_ms === null ? [MESSAGES.neverUsed] : [MESSAGES.lastUsed, timeLabel(token.last_seen_ms)])
    );
    const li = h("li", { class: "manage-row" }, facts);
    let signedOut = false;
    if (state !== "active") return li;
    const slot = h("div", { class: "confirm-slot" });
    const start = button(
      MESSAGES.revokeToken,
      () => ask(start, slot, {
        title: MESSAGES.revokeTitle(token.principal, token.id),
        effect: mine ? MESSAGES.revokeOwnEffect : MESSAGES.revokeEffect,
        action: MESSAGES.revokeTokenConfirm,
        working: MESSAGES.revoking,
        failure: (err) => manageFailure(err, MESSAGES.actionFailed, MESSAGES.tokenGone),
        run: async () => {
          await api.revokeToken(ctx.board, token.id);
          ctx.status.textContent = MESSAGES.tokenRevokedDone(token.id);
          signedOut = mine && await ctx.store.ownTokenRevoked();
        },
        done: () => {
          if (signedOut) return;
          section?.focus();
          void section?.reload();
        }
      }),
      "plain"
    );
    li.append(h("div", { class: "manage-actions" }, start), slot);
    return li;
  };
  section = listSection({
    id: "tokens",
    title: MESSAGES.tokensTitle,
    note: MESSAGES.tokensNote,
    loadingText: MESSAGES.tokensLoading,
    failedText: MESSAGES.tokensFailed,
    emptyText: MESSAGES.tokensEmpty,
    load: () => api.tokens(ctx.board),
    row: row2,
    confirmations: ctx.confirmations
  });
  return section;
}

// src/ui/manage.ts
var TITLE_ID = "manage-title";
function frame(title, ...children) {
  return h("section", { class: "manage-screen", "aria-labelledby": TITLE_ID }, title, ...children);
}
function manageView(given) {
  const ctx = { ...given, confirmations: new Confirmations() };
  const title = h("h2", { id: TITLE_ID, class: "screen-title", tabindex: "-1" }, MESSAGES.manageTitle(ctx.board));
  const tokens = tokensSection(ctx);
  const members = membersSection(ctx, () => {
    void members.reload();
    void tokens.reload();
  });
  const invites = invitesSection(ctx);
  const refresh = button(
    MESSAGES.refresh,
    () => {
      void members.reload();
      void tokens.reload();
    },
    "plain"
  );
  ctx.confirmations.subscribe(() => {
    refresh.disabled = ctx.confirmations.isOpen;
  });
  const head = h("div", { class: "manage-head" }, title, refresh);
  return {
    root: frame(head, members.root, invites.root, tokens.root),
    focus: title,
    dispose: () => {
      ctx.confirmations.closeAll();
      members.dispose();
      invites.dispose();
      tokens.dispose();
    }
  };
}
function localManageView() {
  const title = h("h2", { id: TITLE_ID, class: "screen-title", tabindex: "-1" }, MESSAGES.viewManage);
  return { root: frame(title, h("p", { class: "lede manage-note" }, MESSAGES.manageLocalNote)), focus: title, dispose: () => {
  } };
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
var badgeText = (n2) => n2 > 99 ? "99+" : String(n2);
function badge(n2, path) {
  return h(
    "span",
    { class: "badge" },
    h("span", { "aria-hidden": "true" }, badgeText(n2)),
    h("span", { class: "visually-hidden" }, `${n2} unread in ${displayText(path)}`)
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
      const n2 = unread[c.path] ?? 0;
      if (n2 > 0) side.append(badge(n2, c.path));
      parts.push(side);
      return parts;
    },
    onPick: (c) => onSelect(c.path)
  });
}

// src/ui/label-chips.ts
var labelText = (l) => `${displayText(l.key)}=${displayText(l.value)}`;
function labelChips(options) {
  const { onAdd, onRemove } = options;
  const input2 = h("input", {
    id: "compose-label",
    name: "compose-label",
    type: "text",
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off",
    placeholder: "key=value",
    "aria-describedby": "compose-label-hint"
  });
  const add = button(MESSAGES.add, onAdd, "plain");
  const error = h("p", { class: "error", role: "alert" });
  const toggle = h(
    "button",
    { type: "button", class: "button plain labels-toggle", "aria-expanded": "false", "aria-controls": "compose-labels" },
    MESSAGES.labelsLabel
  );
  const popover = h(
    "div",
    { id: "compose-labels", class: "label-popover", role: "group", "aria-label": MESSAGES.labelsLabel },
    h("label", { for: "compose-label" }, MESSAGES.addLabelLabel),
    h("div", { class: "label-entry" }, input2, add),
    h("p", { id: "compose-label-hint", class: "hint" }, MESSAGES.labelsHint),
    error
  );
  const root2 = h("div", { class: "compose-labels" }, toggle);
  const list = h("ul", { class: "chips", "aria-label": MESSAGES.labelsToPost });
  let removers = [];
  let locked = "open";
  let isOpen = false;
  const apply = () => {
    input2.readOnly = locked !== "open";
    input2.disabled = locked === "closed";
    add.disabled = locked !== "open";
    toggle.disabled = locked !== "open";
    for (const r of removers) r.disabled = locked !== "open";
  };
  const outside = (event) => {
    const target = event.target;
    if ([root2, list, ...options.keepOpenOn].some((el) => el.contains(target))) return;
    close("none");
  };
  function open() {
    if (isOpen || locked === "closed") return;
    isOpen = true;
    setAttr(toggle, "aria-expanded", "true");
    root2.append(popover);
    document.addEventListener("pointerdown", outside);
    input2.focus();
  }
  function close(focus = "auto") {
    if (!isOpen) return;
    const hadFocus = popover.contains(document.activeElement);
    isOpen = false;
    setAttr(toggle, "aria-expanded", "false");
    root2.replaceChildren(toggle);
    document.removeEventListener("pointerdown", outside);
    error.textContent = "";
    if (focus === "toggle") (toggle.disabled ? options.fallbackFocus : toggle).focus();
    else if (focus === "auto" && hadFocus) toggle.focus();
  }
  toggle.addEventListener("click", () => isOpen ? close() : open());
  for (const el of [root2, list]) {
    el.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !isOpen) return;
      event.preventDefault();
      event.stopPropagation();
      close("toggle");
    });
  }
  input2.addEventListener("input", () => {
    error.textContent = "";
  });
  return {
    root: root2,
    toggle,
    list,
    input: input2,
    draw(labels, focusAt) {
      removers = [];
      list.replaceChildren(
        ...labels.map((l, i) => {
          const text = labelText(l);
          const remove = h(
            "button",
            { type: "button", class: "chip-remove" },
            h("span", { "aria-hidden": "true" }, "×"),
            h("span", { class: "visually-hidden" }, MESSAGES.removeLabel(text))
          );
          remove.addEventListener("click", () => onRemove(i));
          remove.addEventListener("keydown", (event) => {
            const key = event.key;
            if (key === "Delete" || key === "Backspace") {
              event.preventDefault();
              onRemove(i);
            }
          });
          removers.push(remove);
          return h("li", { class: "chip compose-chip" }, h("span", { class: "chip-text" }, text), remove);
        })
      );
      toggle.textContent = labels.length === 0 ? MESSAGES.labelsLabel : MESSAGES.labelsCount(labels.length);
      apply();
      if (focusAt !== void 0) (removers[Math.min(focusAt, removers.length - 1)] ?? toggle).focus();
    },
    lock(state) {
      locked = state;
      apply();
      if (state === "closed") close();
    },
    open,
    close,
    get isOpen() {
      return isOpen;
    },
    refuse(message) {
      open();
      error.textContent = message;
      input2.focus();
    }
  };
}

// src/ui/composer.ts
var levelOf = (n2) => n2 > LIMITS.textChars ? "over" : n2 >= COUNTER_FROM ? "near" : "under";
function composerView(state, deps, hooks) {
  const makeKey = deps.makeKey ?? (() => randomKey());
  const timers = deps.timers ?? realTimers;
  const timeoutMs = deps.timeoutMs ?? POST_TIMEOUT_MS;
  let mode = "reply";
  let threadId = state.snapshot.threadId;
  let archived = state.snapshot.archived;
  const sending = /* @__PURE__ */ new Set();
  let level = "under";
  const text = h("textarea", { id: "compose-text", name: "compose-text", rows: "2", "aria-describedby": "compose-counter compose-send-hint" });
  const textLabel = h("label", { for: "compose-text" }, MESSAGES.replyLabel);
  const counter = h("p", { id: "compose-counter", class: "counter", "data-level": "under" });
  const channel = h("input", {
    id: "compose-channel",
    name: "compose-channel",
    type: "text",
    autocomplete: "off",
    spellcheck: "false",
    autocapitalize: "off",
    "aria-describedby": "compose-channel-hint"
  });
  const channelField = h(
    "div",
    { class: "field" },
    h("label", { for: "compose-channel" }, MESSAGES.channelLabel),
    channel,
    h("p", { id: "compose-channel-hint", class: "hint" }, MESSAGES.channelHint)
  );
  const cancel = button(MESSAGES.cancel, () => leaveNewThread(), "plain");
  const head = h("div", { class: "composer-head" }, h("h3", null, MESSAGES.newThreadIn), cancel);
  const alert = h("p", { class: "error", role: "alert" });
  const said = h("p", { class: "visually-hidden", role: "status" });
  const send = button(MESSAGES.send, () => void submit());
  const hint = h("p", { id: "compose-send-hint", class: "hint send-hint" }, MESSAGES.sendHint);
  const chips = labelChips({ onAdd: () => addLabel(), onRemove: (i) => removeLabel(i), keepOpenOn: [send], fallbackFocus: text });
  const fields = h("div", { class: "composer-fields" });
  const foot = h("div", { class: "composer-foot" });
  const actions = h("div", { class: "composer-send" }, chips.root, chips.list, counter, send);
  const root2 = h("section", { class: "composer", "aria-label": MESSAGES.replyRegion, "aria-busy": "false" });
  const newThread = button(MESSAGES.newThread, () => enterNewThread(), "plain");
  const target = () => mode === "new" ? { kind: "new" } : threadId === null ? null : { kind: "reply", thread: threadId };
  const sameTarget = (a, b2) => a !== null && b2 !== null && targetKey(a) === targetKey(b2);
  const draft = () => {
    const t = target();
    return t === null ? null : deps.drafts.get(t);
  };
  const busyHere = () => {
    const t = target();
    return t !== null && sending.has(targetKey(t));
  };
  const applyLocks = () => {
    const busy2 = busyHere();
    const closed = archived;
    text.readOnly = busy2;
    channel.readOnly = busy2;
    text.disabled = closed;
    channel.disabled = closed;
    chips.lock(closed ? "closed" : busy2 ? "sending" : "open");
    cancel.disabled = busy2;
    send.disabled = closed || busy2 || level === "over";
    send.textContent = busy2 ? MESSAGES.sending : MESSAGES.send;
    newThread.disabled = closed;
    setAttr(root2, "aria-busy", busy2 ? "true" : "false");
    if (closed) alert.textContent = MESSAGES.archived;
  };
  const updateCounter = (announce) => {
    const n2 = charCount(text.value);
    const next = levelOf(n2);
    counter.textContent = next === "under" ? "" : next === "over" ? MESSAGES.counterOver(n2) : MESSAGES.counter(n2);
    setAttr(counter, "data-level", next);
    if (announce && next !== level && next !== "under") said.textContent = next === "over" ? MESSAGES.counterOver(n2) : MESSAGES.counterNear(n2);
    level = next;
  };
  const layout = () => {
    const d = draft();
    chips.close();
    if (d === null) {
      foot.replaceChildren(alert);
      root2.replaceChildren(...archived ? [foot] : []);
      applyLocks();
      return;
    }
    setAttr(root2, "aria-label", mode === "new" ? MESSAGES.newThread : MESSAGES.replyRegion);
    textLabel.textContent = mode === "new" ? MESSAGES.firstMessageLabel : MESSAGES.replyLabel;
    text.value = d.text;
    channel.value = d.channel;
    chips.input.value = d.labelInput;
    chips.draw(d.labels);
    alert.textContent = d.error ?? "";
    updateCounter(false);
    fields.replaceChildren(...mode === "new" ? [head, channelField] : [], textLabel, text);
    foot.replaceChildren(hint, alert, actions);
    root2.replaceChildren(fields, foot, said);
    applyLocks();
  };
  const showError = (message, focus) => {
    alert.textContent = message;
    focus?.focus();
  };
  const addLabel = () => {
    const d = draft();
    if (d === null || busyHere() || archived) return false;
    const raw = chips.input.value;
    if (raw.trim() === "") return true;
    const parsed = parseLabel(raw, d.labels);
    if ("error" in parsed) {
      chips.refuse(parsed.error);
      return false;
    }
    if ("label" in parsed) d.labels = [...d.labels, parsed.label];
    d.labelInput = "";
    chips.input.value = "";
    chips.draw(d.labels);
    chips.input.focus();
    return true;
  };
  const removeLabel = (index) => {
    const d = draft();
    if (d === null || busyHere() || archived) return;
    d.labels = d.labels.filter((_, i) => i !== index);
    chips.draw(d.labels, index);
  };
  const enterNewThread = () => {
    if (archived) return;
    mode = "new";
    const d = deps.drafts.get({ kind: "new" });
    if (d.channel === "") d.channel = state.snapshot.channel ?? "";
    layout();
    hooks.onNewThread();
    (d.channel === "" ? channel : text).focus();
  };
  const leaveNewThread = () => {
    mode = "reply";
    layout();
    newThread.focus();
  };
  async function submit() {
    const t = target();
    const d = draft();
    if (t === null || d === null || archived || sending.has(targetKey(t))) return;
    const pending = chips.input.value.trim();
    if (pending !== "") {
      if (!chips.isOpen) return chips.refuse(MESSAGES.pendingLabel(displayText(pending)));
      if (!addLabel()) return;
    }
    const problem = t.kind === "new" ? channelProblem(d.channel) : null;
    if (problem !== null) return showError(problem, channel);
    const textIssue = textProblem(d.text);
    if (textIssue !== null) return showError(textIssue, text);
    const request = t.kind === "new" ? { channel: d.channel, text: d.text, labels: d.labels } : { thread: t.thread, text: d.text, labels: d.labels };
    const abort = new AbortController();
    let timedOut = false;
    let timer = null;
    const tk = targetKey(t);
    let keyed = false;
    let posted;
    try {
      const key = keyForSend(t, d, makeKey);
      keyed = true;
      sending.add(tk);
      d.error = null;
      alert.textContent = "";
      said.textContent = "";
      applyLocks();
      timer = timers.setTimeout(() => {
        timedOut = true;
        abort.abort();
      }, timeoutMs);
      posted = await deps.send(request, key, abort.signal);
    } catch (err) {
      const failure = !keyed ? { text: MESSAGES.postKeyFailed, archived: false } : timedOut ? { text: MESSAGES.postTimedOut, archived: false } : postFailure(err, t);
      sending.delete(tk);
      if (timer !== null) timers.clearTimeout(timer);
      if (keyRefused(err)) d.key = null;
      if (failure.archived) state.markArchived();
      else d.error = failure.text;
      applyLocks();
      if (sameTarget(t, target())) showError(failure.text, null);
      return;
    }
    sending.delete(tk);
    timers.clearTimeout(timer);
    deps.drafts.drop(t);
    const here = sameTarget(t, target());
    if (t.kind === "new") {
      mode = "reply";
      void state.postedThread(posted.message);
    } else {
      if (here) hooks.beforeReply();
      state.posted(posted.message);
    }
    if (here || t.kind === "new") {
      layout();
      text.focus();
      said.textContent = MESSAGES.posted;
    } else {
      applyLocks();
    }
  }
  text.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.text = text.value;
    updateCounter(true);
    applyLocks();
  });
  text.addEventListener("keydown", (event) => {
    const e = event;
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void submit();
    }
  });
  channel.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.channel = channel.value;
  });
  chips.input.addEventListener("input", () => {
    const d = draft();
    if (d !== null) d.labelInput = chips.input.value;
  });
  chips.input.addEventListener("keydown", (event) => {
    const e = event;
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) void submit();
    else addLabel();
  });
  const follow = (s) => {
    const opened = s.threadId !== threadId;
    const closed = s.archived !== archived;
    threadId = s.threadId;
    archived = s.archived;
    if (opened) mode = "reply";
    if (opened || closed) layout();
  };
  const stop = state.subscribe(follow);
  layout();
  return {
    root: root2,
    newThread,
    dispose() {
      chips.close();
      stop();
    }
  };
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
var NUMBER = new Intl.NumberFormat("en-US");
function replyLine(loaded, more, total) {
  const n2 = (k) => `${NUMBER.format(k)} ${k === 1 ? "reply" : "replies"}`;
  if (!more) return n2(loaded);
  const size = total !== void 0 && total > loaded ? n2(total) : `more than ${n2(loaded)}`;
  return `${size} · showing the newest ${NUMBER.format(loaded)}`;
}
var BOTTOM_SLACK_PX = 32;
function atBottom(el) {
  const { scrollTop, scrollHeight, clientHeight } = el;
  if (typeof scrollTop !== "number" || typeof scrollHeight !== "number" || typeof clientHeight !== "number") return true;
  return scrollHeight - scrollTop - clientHeight <= BOTTOM_SLACK_PX;
}
function toBottom(el) {
  if (typeof el.scrollHeight === "number") el.scrollTop = el.scrollHeight;
}
var newMessages = (n2) => `${n2} new ${n2 === 1 ? "message" : "messages"}`;
function conversationView(thread, scroller, heading2, loadEarlier = async () => {
}) {
  const pane = scroller;
  let messages = [thread.root, ...thread.replies];
  let more = thread.has_more_before === true;
  const first = () => more ? 1 : 0;
  let start = Math.max(first(), messages.length - MESSAGE_PAGE);
  let unseen = 0;
  let following = false;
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
      setAttr(earlier, "aria-label", more ? "Show earlier messages" : `Show earlier messages (${start} not shown)`);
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
  const reveal = () => {
    const n2 = Math.min(MESSAGE_PAGE, start - first());
    if (n2 === 0) return;
    const before = scroller.scrollHeight;
    const added = messages.slice(start - n2, start).map(messageItem);
    list.prepend(...added);
    start -= n2;
    mark();
    if (typeof before === "number" && typeof scroller.scrollHeight === "number") scroller.scrollTop += scroller.scrollHeight - before;
    if (start === 0 && added[0] !== void 0) {
      setAttr(added[0], "tabindex", "-1");
      added[0].focus({ preventScroll: true });
    }
  };
  let loading2 = false;
  earlier.addEventListener("click", () => {
    if (start > first()) return reveal();
    if (loading2) return;
    loading2 = true;
    setAttr(earlier, "aria-busy", "true");
    void loadEarlier().finally(() => {
      loading2 = false;
      setAttr(earlier, "aria-busy", "false");
      reveal();
    });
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
      const k = messages.length > 1 ? all.findIndex((m) => m.id === messages[1]?.id) : 1;
      if (all[0]?.id !== messages[0]?.id || k < 1 || messages.slice(1).some((m, i) => all[k + i]?.id !== m.id)) return false;
      start += k - 1;
      more = next.has_more_before === true;
      const held = messages.length + k - 1;
      const added = all.length - held;
      if (added === 0) {
        messages = all;
        mark();
        return true;
      }
      const toEnd = following || atBottom(pane);
      following = false;
      list.append(...all.slice(held).map(messageItem));
      messages = all;
      mark();
      if (toEnd) {
        unseen = 0;
        markUnseen();
        toBottom(pane);
      } else {
        unseen += added;
        markUnseen();
        said.textContent = `${newMessages(unseen)} in this thread`;
      }
      return true;
    },
    follow() {
      following = true;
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
  for (const [key, b2] of pane.items) if (b2 === active) focusedKey = key;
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
  const composer = options.compose === void 0 ? null : composerView(state, options.compose, {
    onNewThread: () => show("conversation"),
    beforeReply: () => conversation?.view.follow()
  });
  const channelsPane = makePane({ tag: "nav", label: "Channels", after: [refresh] });
  const threadsPane = makePane({
    tag: "section",
    label: "Threads",
    before: [backButton("Back to channels", () => back())],
    after: composer === null ? [] : [composer.newThread]
  });
  const conversationPane = makePane({ tag: "section", label: "Conversation", before: [backButton("Back to threads", () => back())] });
  const column = h("div", { class: "conversation-column" }, conversationPane.root);
  if (composer !== null) column.append(composer.root);
  const root2 = h("div", { class: "panes", "data-view": view }, channelsPane.root, threadsPane.root, column);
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
    const n2 = before?.state === "ready" ? before.value.length : 0;
    void state.loadMoreThreads().then(() => {
      const after = state.snapshot.threads;
      const next = after?.state === "ready" ? after.value[n2] : void 0;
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
    const listed = s.threads?.state === "ready" ? s.threads.value.find((x) => x.thread_id === thread.root.id) : void 0;
    setLiveText(conversationPane.sub, `${displayText(thread.root.channel)} · ${replyLine(thread.replies.length, thread.has_more_before, listed?.reply_count)}`);
    if (conversation !== null && conversation.id === s.threadId && conversation.view.update(thread)) return;
    conversation = { id: s.threadId, view: conversationView(thread, conversationPane.root, conversationPane.heading, () => state.loadEarlier()) };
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
      composer?.dispose();
    }
  };
}

// src/ui/switcher.ts
function boardSwitcher(api, options) {
  let current = "main";
  let open = false;
  let gen = 0;
  const label = h("span", { class: "switcher-label" });
  const toggle = h(
    "button",
    { type: "button", class: "button plain switcher-toggle", "aria-expanded": "false", "aria-controls": "board-menu" },
    h("span", { class: "switcher-caption" }, `${MESSAGES.boardMenu}: `),
    label
  );
  const list = h("div", { class: "switcher-list" });
  const actions = h("div", { class: "switcher-actions" });
  const panel2 = h(
    "div",
    { id: "board-menu", class: "switcher-panel", role: "group", "aria-labelledby": "board-menu-title" },
    h("h2", { id: "board-menu-title", class: "switcher-title" }, MESSAGES.boardMenuTitle),
    list,
    actions
  );
  const root2 = h("div", { class: "switcher" }, toggle);
  const item = (board) => {
    const here = board.id === current;
    const choose = h("button", { type: "button", class: "switcher-item" }, h("span", { class: "board-name" }, displayText(board.id)));
    if (board.archived) choose.append(" ", stateTag(true));
    if (here) {
      setAttr(choose, "aria-current", "true");
      choose.append(" ", h("span", { class: "tag board-current" }, MESSAGES.boardCurrent));
    }
    choose.addEventListener("click", () => {
      close(true);
      if (!here) options.onSelect(board.id);
    });
    return h("li", null, choose);
  };
  const load = async () => {
    const mine = ++gen;
    list.replaceChildren(h("p", { class: "hint" }, MESSAGES.boardsLoading));
    try {
      const boards = await api.boards();
      if (mine !== gen) return;
      list.replaceChildren(h("ul", { class: "switcher-items", "aria-labelledby": "board-menu-title" }, ...boards.map(item)));
    } catch (error) {
      if (mine !== gen) return;
      const { text, retry } = readError(error, MESSAGES.boardsFailed);
      list.replaceChildren(h("p", { class: "error", role: "alert" }, text));
      if (retry) list.append(button(MESSAGES.retry, () => void load(), "plain"));
    }
  };
  const showCreate = () => {
    const form = createBoardForm(
      (name) => api.createBoard(name),
      (board) => {
        close(true);
        options.onCreated(board);
      }
    );
    actions.replaceChildren(form.root);
    form.field.focus();
  };
  const drawActions = () => {
    const own = options.boardActions();
    actions.replaceChildren(button(MESSAGES.newBoard, showCreate, "plain"));
    if (own !== null) actions.append(own);
  };
  function close(focusToggle = false) {
    if (!open) return;
    open = false;
    gen++;
    setAttr(toggle, "aria-expanded", "false");
    root2.replaceChildren(toggle);
    if (focusToggle) toggle.focus();
  }
  function openPanel() {
    if (open) return;
    open = true;
    setAttr(toggle, "aria-expanded", "true");
    drawActions();
    root2.append(panel2);
    void load();
  }
  toggle.addEventListener("click", () => open ? close() : openPanel());
  for (const el of [toggle, panel2]) {
    el.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && open) {
        event.preventDefault();
        close(true);
      }
    });
  }
  return {
    root: root2,
    toggle,
    show(board, archived) {
      current = board;
      label.replaceChildren(h("span", { class: "board-name" }, displayText(board)));
      if (archived) label.append(" ", stateTag(true));
    },
    open: openPanel,
    close,
    get isOpen() {
      return open;
    }
  };
}

// src/ui/view-switch.ts
function viewSwitch(onChange) {
  const conversation = button(MESSAGES.viewConversation, () => onChange("conversation"), "plain");
  const manage = button(MESSAGES.viewManage, () => onChange("manage"), "plain");
  const show = (view) => {
    setAttr(conversation, "aria-pressed", view === "conversation" ? "true" : "false");
    setAttr(manage, "aria-pressed", view === "manage" ? "true" : "false");
  };
  show("conversation");
  const root2 = h("nav", { class: "view-switch", "aria-label": MESSAGES.viewSwitchLabel }, conversation, manage);
  return { root: root2, show };
}

// src/ui/shell.ts
function scopeText(state) {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== void 0) return `board ${displayText(state.me.board)}`;
  return "whole server";
}
function boardOf(state, localBoard = "main") {
  if (state.mode === "local") return localBoard;
  return state.me?.scope === "board" ? state.me.board ?? null : null;
}
function boardBody(store, board, state, env, title) {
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
  const drafts = new Drafts();
  const as = state.mode === "local" ? state.me?.principal ?? null : null;
  const api = store.api;
  const view = panesView(boardState, {
    compose: {
      drafts,
      timers: env.timers,
      send: (request, key, signal) => "thread" in request ? api.reply(board, request, { key, as, signal }) : api.post(board, request, { key, as, signal })
    },
    narrow: env.narrow,
    // Refresh reloads the lists; a feed that is not live reconnects now.
    onRefresh: () => {
      if (live.status !== "live") live.retry();
    }
  });
  let gone = false;
  void live.pin().then(() => {
    if (gone) return;
    void boardState.loadChannels();
    void boardState.loadInfo();
  });
  return {
    root: view.root,
    status: indicator.root,
    state: boardState,
    dispose: () => {
      gone = true;
      live.stop();
      unsubscribe();
      boardState.dispose();
      view.dispose();
      drafts.clear();
    }
  };
}
var canManage = (state) => state.mode === "local" || state.me?.scope === "board" && state.me.role === "admin";
function shellScreen(store, state, env, copy) {
  const error = alertLine();
  const notice = h("p", { class: "notice", role: "status" });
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
  const bar = h("header", { class: "topbar" }, brand(), title);
  const main = h("main", { class: "board" }, notice, error);
  const viewBar = h("div", { class: "view-bar" });
  const root2 = h("div", { class: "shell" }, bar, viewBar, main);
  const tail = (...extra2) => bar.append(h("span", { class: "spacer" }), ...extra2, who, leave);
  const board = boardOf(state, store.localBoard);
  if (board === null) {
    const screen = boardsScreen(store.api, notice);
    tail();
    main.append(screen.root);
    return { root: root2, focus: title, dispose: screen.dispose };
  }
  const liveSlot = h("span", { class: "live-slot" });
  const confirmSlot = h("div", { class: "confirm-slot" });
  let switcher = null;
  let body = null;
  let unwatch = () => {
  };
  let view = "conversation";
  let manage = null;
  let toggle = null;
  const place = () => {
    const shown = manage !== null ? manage.root : body?.root;
    main.replaceChildren(notice, error, confirmSlot, ...shown === void 0 ? [] : [shown]);
    toggle?.show(view);
  };
  const leaveManage = () => {
    manage?.dispose();
    manage = null;
    view = "conversation";
  };
  const choose = (next) => {
    if (next === view || body === null) return;
    notice.textContent = "";
    if (next === "conversation") {
      leaveManage();
      place();
      return;
    }
    view = "manage";
    const opened = state.mode === "local" ? localManageView() : manageView({ store, board: body.state.board, me: state.me?.principal ?? "", status: notice, now: () => Date.now(), copy });
    manage = opened;
    place();
    opened.focus.focus();
  };
  const open = (name) => {
    unwatch();
    body?.dispose();
    const next = boardBody(store, name, state, env, title);
    body = next;
    liveSlot.replaceChildren(next.status);
    confirmSlot.replaceChildren();
    leaveManage();
    place();
    if (switcher !== null) {
      const shown = switcher;
      let archived = next.state.snapshot.archived;
      shown.show(name, archived);
      unwatch = next.state.subscribe((snap) => {
        if (snap.archived === archived) return;
        archived = snap.archived;
        shown.show(name, archived);
      });
    }
  };
  const confirmArchive = (effect, back, done) => {
    if (body === null) return;
    const name = body.state.board;
    const close = () => confirmSlot.replaceChildren();
    const panel2 = archivePanel(
      name,
      effect,
      async () => {
        await store.api.archiveBoard(name);
        close();
        done(name);
      },
      () => {
        close();
        back().focus();
      }
    );
    notice.textContent = "";
    confirmSlot.replaceChildren(panel2.root);
    panel2.cancel.focus();
  };
  if (state.mode === "local") {
    switcher = boardSwitcher(store.api, {
      onSelect: (name) => {
        notice.textContent = "";
        store.localBoard = name;
        open(name);
      },
      onCreated: (created) => {
        store.localBoard = created.id;
        open(created.id);
        notice.textContent = MESSAGES.boardCreated(created.id);
      },
      boardActions: () => {
        if (body === null || body.state.snapshot.archived) return null;
        if (!archivable(body.state.board)) return h("p", { class: "hint protected" }, MESSAGES.mainProtected);
        return button(
          MESSAGES.archiveBoard,
          () => {
            const shown = switcher;
            if (shown === null) return;
            shown.close();
            confirmArchive("local", () => shown.toggle, (name) => {
              if (body?.state.board === name) body.state.markArchived();
              notice.textContent = MESSAGES.boardArchivedDone(name);
              shown.toggle.focus();
            });
          },
          "plain"
        );
      }
    });
    bar.append(switcher.root);
  }
  bar.append(liveSlot);
  if (canManage(state)) {
    toggle = viewSwitch(choose);
    viewBar.append(toggle.root);
  }
  const extra = [];
  if (state.mode === "network" && state.me?.role === "admin" && archivable(board)) {
    const archive = button(
      MESSAGES.archiveBoard,
      // The server ends this session once its board is archived: sign out, saying why.
      () => confirmArchive("own", () => archive, (name) => store.boardArchived(name)),
      "plain"
    );
    extra.push(archive);
  }
  tail(...extra);
  open(board);
  return {
    root: root2,
    focus: title,
    dispose: () => {
      unwatch();
      leaveManage();
      body?.dispose();
    }
  };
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
function sameSignIn(a, b2) {
  const x = a.me;
  const y = b2.me;
  if (a.mode !== b2.mode || x === void 0 !== (y === void 0)) return false;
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
        show(shellScreen(store, phase.state, env, host.copy));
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
