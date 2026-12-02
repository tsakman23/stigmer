// Members, invites and tokens without the screens: the server's invite limits, which invite
// requests it takes, a token's state, and the plain words for a refused call. The server checks
// everything again; these only let the person learn at once.

import { BoardArchived, Forbidden, InvalidInput, NeedsNetworkMode, Network, NotFound, RateLimited, type PrincipalKind, type Role, type TokenInfo } from "./api";
import { MESSAGES } from "./messages";

/** The server's default invite lifetime (`DEFAULT_INVITE_MINUTES` in admin_routes.rs). */
export const INVITE_DEFAULT_MINUTES = 60;
/** The longest invite lifetime the server takes: 7 days (`MAX_INVITE_MINUTES`). */
export const INVITE_MAX_MINUTES = 7 * 24 * 60;

/** The kinds an invite can be for, in the order the form offers them. */
export const INVITE_KINDS: readonly PrincipalKind[] = ["human", "agent", "bridge"];

/**
 * The roles an invite for `kind` may carry: the server takes the kind bridge with the role bridge
 * and the role bridge with nothing else.
 */
export const rolesFor = (kind: PrincipalKind): readonly Role[] => (kind === "bridge" ? ["bridge"] : ["member", "admin"]);

/** The minutes typed, or null when they are not a whole number the server takes. */
export function parseMinutes(raw: string): number | null {
  const text = raw.trim();
  if (!/^\d{1,6}$/.test(text)) return null;
  const minutes = Number(text);
  return minutes >= 1 && minutes <= INVITE_MAX_MINUTES ? minutes : null;
}

export type TokenState = "active" | "revoked" | "expired";

/** A token's state at `nowMs`: revoked first, then expired (the server refuses it at or after its expiry). */
export function tokenState(token: TokenInfo, nowMs: number): TokenState {
  if (token.revoked) return "revoked";
  return nowMs >= token.expires_at_ms ? "expired" : "active";
}

/**
 * Plain words for a refused members, invites or tokens call; `notFound` is what a 404 means for
 * this call. A 401 has already sent the page to sign-in.
 */
export function manageFailure(err: unknown, fallback: string, notFound: string = MESSAGES.boardNotFound): string {
  if (err instanceof Forbidden) return MESSAGES.manageForbidden;
  if (err instanceof NotFound) return notFound;
  if (err instanceof NeedsNetworkMode) return MESSAGES.manageLocalMode;
  if (err instanceof BoardArchived) return MESSAGES.inviteArchived;
  if (err instanceof InvalidInput) return MESSAGES.inviteCreateRefused(err.detail);
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return fallback;
}

/** Whether trying the same read again can help. */
export const retryable = (err: unknown): boolean =>
  !(err instanceof Forbidden || err instanceof NotFound || err instanceof NeedsNetworkMode);
