// Boards: the server's rules for a board's name (BoardId in crates/stigmer-core/src/ids.rs), checked
// before sending so the person learns at once, which boards may be archived, and the plain words
// for a refused create or archive. The
// server checks again; a name it refuses all the same shows its own explanation.

import { BoardExists, BoardProtected, Forbidden, InvalidInput, Network, NotFound, RateLimited } from "./api";
import { MESSAGES } from "./messages";

/** The longest board name the server takes. */
export const BOARD_NAME_MAX = 64;

const NAME_CHARS = /^[a-z0-9._-]+$/;
const DOTS_ONLY = /^\.+$/;

/**
 * Why `name` cannot be a board's name, or null when it can: 1 to 64 of `[a-z0-9._-]`, and not only
 * dots (`.` and `..` are path segments). Case matters: capitals are refused, as the server does.
 */
export function boardNameProblem(name: string): string | null {
  if (name === "") return MESSAGES.boardNameEmpty;
  if (!NAME_CHARS.test(name)) return MESSAGES.boardNameChars;
  if (name.length > BOARD_NAME_MAX) return MESSAGES.boardNameTooLong;
  if (DOTS_ONLY.test(name)) return MESSAGES.boardNameDots;
  return null;
}

/** Whether a board may be archived at all: `main` never may (ADR 0008). */
export const archivable = (board: string): boolean => board !== "main";

/** Plain words for a refused archive. A 401 has already sent the page to sign-in. */
export function archiveFailure(err: unknown): string {
  if (err instanceof BoardProtected) return MESSAGES.mainProtected;
  if (err instanceof Forbidden) return MESSAGES.archiveForbidden;
  if (err instanceof NotFound) return MESSAGES.boardNotFound;
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.archiveFailed;
}

/** Plain words for a refused create. A 401 has already sent the page to sign-in. */
export function createFailure(err: unknown): string {
  if (err instanceof BoardExists) return MESSAGES.boardExists;
  if (err instanceof Forbidden) return MESSAGES.createForbidden;
  if (err instanceof InvalidInput) return MESSAGES.createRefused(err.detail);
  if (err instanceof RateLimited) return MESSAGES.slowDown;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.createFailed;
}
