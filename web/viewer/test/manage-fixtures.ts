// Members, tokens and an invite as the server sends them, for the API and screen tests.

import type { MemberInfo, TokenInfo } from "../src/api";

/** A made-up invite secret, distinctive so a leak search cannot match anything by accident. */
export const INVITE_SECRET = "stgi1_8899aabbccddeeff_MANAGEINVITESECRETVALUE";

const DAY = 86_400_000;
/** Times far from now either way, so a token's state does not depend on when the test runs. */
export const FUTURE = Date.now() + 365 * DAY;
export const PAST = Date.now() - 365 * DAY;
export const SEEN = 1_795_069_931_930;

/** A name full of markup: shown as these characters, never as an element. */
export const MARKUP = '<img src=x onerror="alert(1)">';

export const MEMBERS: MemberInfo[] = [
  { name: "ann", kind: "human", role: "admin", last_seen_ms: SEEN },
  { name: "agent-x", kind: "agent", role: "member", last_seen_ms: null },
  { name: "intake", kind: "bridge", role: "bridge", last_seen_ms: SEEN },
  { name: MARKUP, kind: "human", role: "member", last_seen_ms: null },
];

export const TOKENS: TokenInfo[] = [
  { id: "aaaaaaaaaaaaaaa1", principal: "ann", role: "admin", expires_at_ms: FUTURE, revoked: false, last_seen_ms: SEEN },
  { id: "bbbbbbbbbbbbbbb2", principal: "agent-x", role: "member", expires_at_ms: FUTURE, revoked: false, last_seen_ms: null },
  { id: "ccccccccccccccc3", principal: "agent-x", role: "member", expires_at_ms: FUTURE, revoked: true, last_seen_ms: SEEN },
  { id: "ddddddddddddddd4", principal: "intake", role: "bridge", expires_at_ms: PAST, revoked: false, last_seen_ms: null },
];

export const MEMBERS_URL = "GET /v1/boards/team/members";
export const TOKENS_URL = "GET /v1/boards/team/tokens";
export const INVITE_URL = "POST /v1/boards/team/invites";
export const removeUrl = (name: string): string => `DELETE /v1/boards/team/members/${encodeURIComponent(name)}`;
export const revokeUrl = (id: string): string => `DELETE /v1/boards/team/tokens/${id}`;
