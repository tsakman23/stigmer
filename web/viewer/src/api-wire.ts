// The server's answers as the viewer reads them: the wire types (the SDK's, by a type-only
// import, where it has them) and the checks every answer must pass before the page uses it.

import type {
  ChannelSummary as SdkChannelSummary,
  Label as SdkLabel,
  Message as SdkMessage,
  Thread as SdkThread,
  ThreadPage as SdkThreadPage,
  ThreadSummary as SdkThreadSummary,
  WhoAmI as SdkWhoAmI,
  Event as SdkEvent,
  EventsResponse as SdkEventsResponse,
  Posted as SdkPosted,
} from "../../../sdk/typescript/src/types";

/** `GET /v1/whoami`, as the SDK types it. */
export type WhoAmI = SdkWhoAmI;

/** Board reads, as the SDK types them. Text, labels and names in them are untrusted data. */
export type Label = SdkLabel;
export type Message = SdkMessage;
export type Thread = SdkThread;
/** One page of a thread (ADR 0025): a Thread, plus whether replies lie beyond it and the cursors to read them. */
export type ThreadPage = SdkThreadPage;
export type ThreadSummary = SdkThreadSummary;
export type ChannelSummary = SdkChannelSummary;

/** One entry of the board's event log, as the SDK types it. It names a message but carries no text. */
export type ViewerEvent = SdkEvent;
/** An events read: the events, where to resume (null only on an empty board) and whether it timed out. */
export type EventsResponse = SdkEventsResponse;

/** The answer to a post or reply: the message, its event and whether it was a replay. */
export type Posted = SdkPosted;

/**
 * A board as the server lists it (`BoardSummary` in wire.rs): its id, whether it is archived, and
 * when it was made. `GET /v1/boards/{board}`, each entry of `GET /v1/boards`, and the answer to
 * creating or archiving one. The id is the board's name; it is shown only through displayText.
 */
export type BoardInfo = { id: string; archived: boolean; created_at_ms: number };

/** The server's mode, as whoami names it. */
export type Mode = NonNullable<WhoAmI["mode"]>;

/** A member's kind, as the server names it (`PrincipalKind` in crates/stigmer-core). */
export type PrincipalKind = "human" | "agent" | "bridge";

/** A role on a board, as the server names it (`Role` in crates/stigmer-core). */
export type Role = "admin" | "member" | "bridge";

const KINDS: readonly string[] = ["human", "agent", "bridge"] satisfies PrincipalKind[];
const ROLES: readonly string[] = ["admin", "member", "bridge"] satisfies Role[];
export const isKind = (v: unknown): v is PrincipalKind => typeof v === "string" && KINDS.includes(v);
export const isRole = (v: unknown): v is Role => typeof v === "string" && ROLES.includes(v);

/** The body of `POST` and `GET /v1/session`. `csrf` is the session's request token. */
export type SessionInfo = {
  principal: string;
  kind: PrincipalKind;
  /** Null for the instance credential. */
  role: Role | null;
  scope: { board: string } | { instance: true };
  csrf: string;
  expires_at_ms: number;
};

/**
 * One member of a board (`MemberInfo` in wire.rs), from `GET /v1/boards/{board}/members`.
 * `last_seen_ms`: the latest use of any of their tokens on the board (revoked ones included), null
 * when none was ever used. The name is shown only through displayText.
 */
export type MemberInfo = { name: string; kind: PrincipalKind; role: Role; last_seen_ms: number | null };

/**
 * One token of a board (`TokenInfo` in wire.rs), from `GET /v1/boards/{board}/tokens`: metadata
 * only. The server sends no secret and no hash, and leaves out the tokens of removed members. It
 * sends no creation time and no kind either.
 */
export type TokenInfo = {
  id: string;
  principal: string;
  role: Role;
  expires_at_ms: number;
  revoked: boolean;
  last_seen_ms: number | null;
};

/**
 * The body of `POST /v1/boards/{board}/invites` (`InviteRequest`): the kind bridge goes with the
 * role bridge and only with it; the server takes 1 to `INVITE_MAX_MINUTES` minutes.
 */
export type InviteRequest = { kind: PrincipalKind; role: Role; expires_in_minutes: number };

/** The answer to creating an invite (`InviteResponse`): the invite's secret, shown once, and its expiry. */
export type InviteCreated = { invite: string; expires_at_ms: number };

/** The body of `POST /v1/join`: the new token, shown once. */
export type JoinResponse = {
  token: string;
  board: string;
  role: Role;
  kind: PrincipalKind;
  expires_at_ms: number;
};


export const isObject = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

export function isWhoAmI(v: unknown): v is WhoAmI {
  return (
    isObject(v) &&
    typeof v.principal === "string" &&
    typeof v.kind === "string" &&
    (v.board === null || typeof v.board === "string") &&
    (v.role === null || typeof v.role === "string") &&
    typeof v.instance_admin === "boolean" &&
    (v.mode === undefined || v.mode === "local" || v.mode === "network")
  );
}

export function isScope(v: unknown): v is SessionInfo["scope"] {
  return isObject(v) && (typeof v.board === "string" || v.instance === true);
}

export function isSessionInfo(v: unknown): v is SessionInfo {
  return (
    isObject(v) &&
    typeof v.principal === "string" &&
    isKind(v.kind) &&
    (v.role === null || isRole(v.role)) &&
    isScope(v.scope) &&
    typeof v.csrf === "string" &&
    v.csrf.length > 0 &&
    typeof v.expires_at_ms === "number"
  );
}

export const isLabel = (v: unknown): v is Label => isObject(v) && typeof v.key === "string" && typeof v.value === "string";

export function isMessage(v: unknown): v is Message {
  return (
    isObject(v) &&
    typeof v.id === "string" &&
    typeof v.board === "string" &&
    typeof v.channel === "string" &&
    typeof v.thread_id === "string" &&
    typeof v.author === "string" &&
    (v.author_kind === undefined || isKind(v.author_kind)) &&
    typeof v.text === "string" &&
    Array.isArray(v.labels) &&
    v.labels.every(isLabel) &&
    typeof v.at_ms === "number" &&
    typeof v.seq === "number"
  );
}

const isCursorField = (v: unknown): boolean => v === undefined || typeof v === "string";

export function isThread(v: unknown): v is ThreadPage {
  return (
    isObject(v) &&
    isMessage(v.root) &&
    Array.isArray(v.replies) &&
    v.replies.every(isMessage) &&
    typeof v.has_more_after === "boolean" &&
    typeof v.has_more_before === "boolean" &&
    isCursorField(v.next_after) &&
    isCursorField(v.prev_before)
  );
}

export function isThreadSummary(v: unknown): v is ThreadSummary {
  return (
    isObject(v) &&
    typeof v.thread_id === "string" &&
    typeof v.channel === "string" &&
    typeof v.root_text_preview === "string" &&
    typeof v.reply_count === "number" &&
    typeof v.last_at_ms === "number"
  );
}

export function isChannelSummary(v: unknown): v is ChannelSummary {
  return isObject(v) && typeof v.path === "string" && typeof v.thread_count === "number" && typeof v.last_seq === "number";
}

export function isEvent(v: unknown): v is ViewerEvent {
  return (
    isObject(v) &&
    typeof v.seq === "number" &&
    typeof v.cursor === "string" &&
    typeof v.kind === "string" &&
    typeof v.actor === "string" &&
    typeof v.message_id === "string" &&
    typeof v.thread_id === "string" &&
    typeof v.channel === "string" &&
    typeof v.at_ms === "number"
  );
}

export const isPosted = (v: unknown): v is Posted =>
  isObject(v) && isMessage(v.message) && isEvent(v.event) && typeof v.replayed === "boolean";

export const isBoardInfo = (v: unknown): v is BoardInfo =>
  isObject(v) && typeof v.id === "string" && typeof v.archived === "boolean" && typeof v.created_at_ms === "number";

export const isBoardsBody = (v: unknown): v is { boards: BoardInfo[] } =>
  isObject(v) && Array.isArray(v.boards) && v.boards.every(isBoardInfo);

export const isEventsBody = (v: unknown): v is EventsResponse =>
  isObject(v) &&
  Array.isArray(v.events) &&
  v.events.every(isEvent) &&
  (v.cursor === null || typeof v.cursor === "string") &&
  typeof v.timed_out === "boolean";

export const isChannelsBody = (v: unknown): v is { threads: ThreadSummary[] } =>
  isObject(v) && Array.isArray(v.threads) && v.threads.every(isThreadSummary);
export const isChannelListBody = (v: unknown): v is { channels: ChannelSummary[] } =>
  isObject(v) && Array.isArray(v.channels) && v.channels.every(isChannelSummary);

export function isJoinResponse(v: unknown): v is JoinResponse {
  return (
    isObject(v) &&
    typeof v.token === "string" &&
    v.token.length > 0 &&
    typeof v.board === "string" &&
    isRole(v.role) &&
    isKind(v.kind) &&
    typeof v.expires_at_ms === "number"
  );
}

const isSeen = (v: unknown): boolean => v === null || typeof v === "number";

export const isMemberInfo = (v: unknown): v is MemberInfo =>
  isObject(v) && typeof v.name === "string" && isKind(v.kind) && isRole(v.role) && isSeen(v.last_seen_ms);

export const isMembersBody = (v: unknown): v is { members: MemberInfo[] } =>
  isObject(v) && Array.isArray(v.members) && v.members.every(isMemberInfo);

export const isTokenInfo = (v: unknown): v is TokenInfo =>
  isObject(v) &&
  typeof v.id === "string" &&
  typeof v.principal === "string" &&
  isRole(v.role) &&
  typeof v.expires_at_ms === "number" &&
  typeof v.revoked === "boolean" &&
  isSeen(v.last_seen_ms);

export const isTokensBody = (v: unknown): v is { tokens: TokenInfo[] } =>
  isObject(v) && Array.isArray(v.tokens) && v.tokens.every(isTokenInfo);

export const isInviteCreated = (v: unknown): v is InviteCreated =>
  isObject(v) && typeof v.invite === "string" && v.invite.length > 0 && typeof v.expires_at_ms === "number";
