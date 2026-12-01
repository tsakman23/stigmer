// The signed-in frame: a header naming the board, who you are and how to leave, and the body
// where the board will appear (Task V3). Every name here comes from the server or the person and
// is only ever text.

import { h } from "../dom";
import { Network } from "../api";
import { MESSAGES } from "../messages";
import type { SessionStore, SignInState } from "../session";
import { alertLine, brand, busy, button, heading, type Screen } from "./parts";

/** What the header says the session covers. */
function scopeText(state: SignInState): string {
  if (state.mode === "local") return "local mode";
  if (state.me?.scope === "board" && state.me.board !== undefined) return `board ${state.me.board}`;
  return "whole server";
}

export function shellScreen(store: SessionStore, state: SignInState): Screen {
  const error = alertLine();
  // The header's heading names what is open; focus lands on it after sign-in.
  const title = heading(scopeText(state), { class: "scope" });
  const me = state.me;
  const who = h("span", { class: "you" }, "you: ", h("strong", null, me?.principal ?? "unknown"));
  if (me?.kind !== undefined) who.append(" ", h("span", { class: "tag" }, me.kind));
  const leave =
    state.mode === "local"
      ? button("Change name", () => void store.signOut(), "plain")
      : button(
          "Sign out",
          () =>
            void busy([leave], async () => {
              error.textContent = "";
              try {
                await store.signOut();
              } catch (err) {
                // A 401 already took us back to sign-in; anything else is said here.
                error.textContent = err instanceof Network ? MESSAGES.unreachable : MESSAGES.signOutFailed;
              }
            }),
          "plain",
        );
  const root = h(
    "div",
    { class: "shell" },
    h(
      "header",
      { class: "topbar" },
      brand(),
      title,
      h("span", { class: "spacer" }),
      who,
      leave,
    ),
    h("main", { class: "board" }, error, h("p", { class: "placeholder" }, MESSAGES.boardPlaceholder)),
  );
  return { root, focus: title };
}
