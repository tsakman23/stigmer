// Join a board with an invite: paste the invite text (never a link), choose a name, and get a
// token, shown once. Continue starts a session with it and takes it off the page.

import { h } from "../dom";
import { Conflict, Network, RateLimited, type JoinResponse } from "../api";
import { isValidName } from "../local-name";
import { MESSAGES } from "../messages";
import type { SessionStore } from "../session";
import { alertLine, busy, button, field, heading, input, onEnter, panel, type Screen } from "./parts";

/**
 * Plain words for a refused join. Every bad invite gets the same answer from the server, so one
 * message covers them all; a 409 from a network server is the name being taken on the board.
 */
function joinError(err: unknown, store: SessionStore): string {
  if (err instanceof Conflict) return store.mode === "network" ? MESSAGES.nameTaken : MESSAGES.joinLocalMode;
  if (err instanceof RateLimited) return MESSAGES.tooManyAttempts;
  if (err instanceof Network) return MESSAGES.unreachable;
  return MESSAGES.inviteRefused;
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
    // The name first: a bad name must not cost the person their pasted invite.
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
        // The name is taken; the invite was not used, so it stays for the next try.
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
  const root = panel(
    heading("Join a board"),
    h("p", { class: "lede" }, "Paste the invite you were given, as text, and choose your name on the board."),
    error,
    field("Invite", invite),
    field("Your name", name, MESSAGES.nameHint),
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
          status.textContent = MESSAGES.copied;
        },
        () => {
          status.textContent = "";
          error.textContent = MESSAGES.copyFailed;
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
      error.textContent = MESSAGES.sessionNotStarted;
    }
  };
  const continueButton = button("Continue", () => void busy([continueButton], proceed));
  const title = heading(`Welcome to ${joined.board}`);
  const root = panel(
    title,
    h("p", { class: "lede" }, `You joined board ${joined.board} as ${name} (${joined.kind}, ${joined.role}).`),
    h("p", { class: "warning" }, MESSAGES.tokenSaveNow),
    h("p", { class: "hint" }, `Use it to sign in again and with the command line. It expires on ${expiryDate(joined.expires_at_ms)}.`),
    error,
    field("Your token", box),
    h("div", { class: "actions" }, copyButton, status),
    h("div", { class: "actions" }, continueButton),
  );
  return { root, focus: title };
}
