// What the server says about the caller (`GET /v1/whoami`), and how the skeleton shows it.

import { h } from "./dom";

/** The server's mode as whoami names it. */
type Mode = "local" | "network";

/** The skeleton's view of the server. */
export type Status =
  | { kind: "local" }
  | { kind: "signed-in"; name: string; board: string | null; instanceAdmin: boolean }
  | { kind: "signed-out" }
  | { kind: "error"; message: string };

type WhoAmI = {
  principal: string;
  board: string | null;
  instance_admin: boolean;
  /** Absent only from a server older than the field. */
  mode?: Mode;
};

function isWhoAmI(v: unknown): v is WhoAmI {
  if (typeof v !== "object" || v === null) return false;
  const o = v as Record<string, unknown>;
  return (
    typeof o.principal === "string" &&
    (o.board === null || o.board === undefined || typeof o.board === "string") &&
    typeof o.instance_admin === "boolean" &&
    (o.mode === undefined || o.mode === "local" || o.mode === "network")
  );
}

/**
 * Asks `server` (the same origin by default) who the caller is. The browser sends the session
 * cookie, if any; the page never holds a credential.
 */
export async function loadStatus(
  fetchFn: typeof fetch = (input, init) => fetch(input, init),
  server = "",
): Promise<Status> {
  let response: Response;
  try {
    response = await fetchFn(`${server}/v1/whoami`, {
      method: "GET",
      credentials: "same-origin",
      headers: { accept: "application/json" },
    });
  } catch {
    return { kind: "error", message: "Could not reach the server." };
  }
  if (response.status === 401) return { kind: "signed-out" };
  if (response.status !== 200) {
    return { kind: "error", message: `The server answered ${response.status}.` };
  }
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    body = undefined;
  }
  if (!isWhoAmI(body)) {
    return { kind: "error", message: "The server's answer was not understood." };
  }
  const board = body.board ?? null;
  const mode = body.mode ?? legacyMode(body.instance_admin, board);
  if (mode === "local") return { kind: "local" };
  return { kind: "signed-in", name: body.principal, board, instanceAdmin: body.instance_admin };
}

/**
 * LEGACY FALLBACK, only for a server older than whoami's `mode` field: infers the mode from the
 * other fields. A local server answers for every caller as the whole-server admin, yet never
 * reports instance_admin (that flag is for network mode's instance credential); a network caller
 * is either that credential or a board member, who has a board. The fields it relies on are
 * pinned by a server test in crates/stigmer-api/tests/admin_identity.rs.
 */
function legacyMode(instanceAdmin: boolean, board: string | null): Mode {
  return board === null && !instanceAdmin ? "local" : "network";
}

function statusText(status: Status): HTMLElement {
  switch (status.kind) {
    case "local":
      return h("p", null, "Local mode: this server is for this machine only, with no sign-in.");
    case "signed-in":
      return h("p", null, signedInText(status.name, status.board, status.instanceAdmin));
    case "signed-out":
      return h("p", null, "Network mode. Sign-in is added in the next step.");
    case "error":
      return h("p", { class: "error", role: "alert" }, status.message);
  }
}

function signedInText(name: string, board: string | null, instanceAdmin: boolean): string {
  if (board !== null) return `Signed in as ${name} on board ${board}.`;
  if (instanceAdmin) return `Signed in as ${name} (whole server).`;
  return `Signed in as ${name}.`;
}

/** The skeleton page's content for `status`. */
export function renderStatus(status: Status): HTMLElement {
  return h("section", { class: "status" }, h("h1", null, "Stigmer viewer"), statusText(status));
}
