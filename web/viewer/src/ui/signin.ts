// Network mode, no session: paste a token to sign in. The token goes into one request body;
// the field is emptied as soon as it is read, and the token is never shown, stored or put in an
// error.

import { h } from "../dom";
import { Network, RateLimited, Unauthorized } from "../api";
import type { SessionStore } from "../session";
import { alertLine, busy, button, field, input, onEnter, panel, type Screen } from "./parts";

export const SIGN_IN_TEXT = {
  refused: "That token is not valid, has expired or was revoked.",
  limited: "Too many attempts. Wait a minute and try again.",
  unreachable: "Could not reach the server.",
  empty: "Paste your token first.",
  other: "Sign-in did not work. Try again.",
} as const;

/** Plain words for a failed sign-in. */
function signInError(err: unknown): string {
  if (err instanceof Unauthorized) return SIGN_IN_TEXT.refused;
  if (err instanceof RateLimited) return SIGN_IN_TEXT.limited;
  if (err instanceof Network) return SIGN_IN_TEXT.unreachable;
  return SIGN_IN_TEXT.other;
}

/** The sign-in screen. `notice` says why the person is here again, if a session ended. */
export function signInScreen(store: SessionStore, notice: string | null, onJoin: () => void): Screen {
  const token = input("token", "password");
  const error = alertLine(notice ?? "");
  const submit = async (): Promise<void> => {
    const value = token.value.trim();
    token.value = "";
    if (value === "") {
      error.textContent = SIGN_IN_TEXT.empty;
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
  const root = panel(
    "Sign in",
    h("p", { class: "lede" }, "Paste the token you were given for this server. It starts a session in this browser and is not kept by the page."),
    error,
    field("Token", token),
    h("div", { class: "actions" }, signIn),
    h("p", { class: "aside" }, "New here? ", button("Join with an invite", onJoin, "link")),
  );
  return { root, focus: token };
}
