// Join a board with an invite: paste the invite text (never a link), choose a name, and get a
// token, shown once. Continue starts a session with it and takes it off the page.

import { h } from "../dom";
import { Network, RateLimited, type JoinResponse } from "../api";
import { isValidName, MAX_NAME_CHARS } from "../local-name";
import type { SessionStore } from "../session";
import { alertLine, busy, button, field, input, onEnter, panel, type Screen } from "./parts";

export const JOIN_TEXT = {
  refused: "That invite did not work.",
  limited: "Too many attempts. Wait a minute and try again.",
  unreachable: "Could not reach the server.",
  noInvite: "Paste your invite first.",
  badName: `Choose a name of lowercase letters, digits, dots, underscores or hyphens, up to ${MAX_NAME_CHARS} characters.`,
  saveNow: "Save this token now. It is shown once.",
  copied: "Copied",
  copyFailed: "Copy did not work. Select the token and copy it yourself.",
  startFailed: "The session did not start. Keep the token and try again, or sign in with it later.",
} as const;

export const NAME_HINT = `Lowercase letters, digits, dots, underscores and hyphens, up to ${MAX_NAME_CHARS} characters.`;

/** Plain words for a refused join: every bad invite gets the same answer from the server. */
function joinError(err: unknown): string {
  if (err instanceof RateLimited) return JOIN_TEXT.limited;
  if (err instanceof Network) return JOIN_TEXT.unreachable;
  return JOIN_TEXT.refused;
}

/** A UTC date such as 2027-03-01, or "an unknown date" for a value no date can hold. */
function expiryDate(ms: number): string {
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? "an unknown date" : date.toISOString().slice(0, 10);
}

export type Clipboard = (text: string) => Promise<void>;

/** The join form. `onJoined` gets the response and the name chosen. */
export function joinScreen(
  store: SessionStore,
  onBack: () => void,
  onJoined: (joined: JoinResponse, name: string) => void,
): Screen {
  const invite = input("invite", "password");
  const name = input("join-name", "text", { withHint: true });
  const error = alertLine();
  const submit = async (): Promise<void> => {
    const secret = invite.value.trim();
    const chosen = name.value.trim();
    invite.value = "";
    if (secret === "") {
      error.textContent = JOIN_TEXT.noInvite;
      invite.focus();
      return;
    }
    if (!isValidName(chosen)) {
      error.textContent = JOIN_TEXT.badName;
      name.focus();
      return;
    }
    error.textContent = "";
    try {
      onJoined(await store.join(secret, chosen), chosen);
    } catch (err) {
      error.textContent = joinError(err);
      invite.focus();
    }
  };
  const join = button("Join", () => void busy([join], submit));
  onEnter(invite, () => void busy([join], submit));
  onEnter(name, () => void busy([join], submit));
  const root = panel(
    "Join a board",
    h("p", { class: "lede" }, "Paste the invite you were given, as text, and choose your name on the board."),
    error,
    field("Invite", invite),
    field("Your name", name, NAME_HINT),
    h("div", { class: "actions" }, join),
    h("p", { class: "aside" }, button("Back to sign in", onBack, "link")),
  );
  return { root, focus: invite };
}

/**
 * The new token, shown once in a read-only box with a copy button. Continue signs in with it;
 * the box goes with this screen, and the token with it.
 */
export function tokenScreen(store: SessionStore, joined: JoinResponse, name: string, copy: Clipboard): Screen {
  const box = input("new-token", "text", { readOnly: true });
  box.value = joined.token;
  const status = h("span", { class: "copied", role: "status" });
  const error = alertLine();
  const copyButton = button(
    "Copy",
    () =>
      void copy(box.value).then(
        () => {
          status.textContent = JOIN_TEXT.copied;
        },
        () => {
          status.textContent = "";
          error.textContent = JOIN_TEXT.copyFailed;
        },
      ),
    "plain",
  );
  const proceed = async (): Promise<void> => {
    error.textContent = "";
    try {
      await store.signIn(box.value);
      box.value = "";
    } catch {
      error.textContent = JOIN_TEXT.startFailed;
    }
  };
  const continueButton = button("Continue", () => void busy([continueButton], proceed));
  const root = panel(
    `Welcome to ${joined.board}`,
    h("p", { class: "lede" }, `You joined board ${joined.board} as ${name} (${joined.kind}, ${joined.role}).`),
    h("p", { class: "warning" }, JOIN_TEXT.saveNow),
    h("p", { class: "hint" }, `Use it to sign in again and with the command line. It expires on ${expiryDate(joined.expires_at_ms)}.`),
    error,
    field("Your token", box),
    h("div", { class: "actions" }, copyButton, status),
    h("div", { class: "actions" }, continueButton),
  );
  return { root, focus: copyButton };
}
