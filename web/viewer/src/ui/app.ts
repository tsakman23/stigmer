// Which screen shows: plain in-memory state, no router. Nothing about the session goes into the
// URL, the history or the title.

import { h } from "../dom";
import type { Phase, SessionStore } from "../session";
import { joinScreen, tokenScreen, type Clipboard } from "./join";
import { nameScreen } from "./name";
import { panel, type Screen } from "./parts";
import { shellScreen } from "./shell";
import { signInScreen } from "./signin";

/** What the page needs from its surroundings, so tests can supply their own. */
export type Host = {
  /** Writes text to the clipboard. */
  copy: Clipboard;
  /** The document, for the "page shown again" signal; none in tests that do not need it. */
  events?: Pick<Document, "addEventListener" | "visibilityState">;
};

/** The browser's own clipboard. Unavailable outside a secure context: then copying fails plainly. */
export function browserClipboard(text: string): Promise<void> {
  const clipboard = globalThis.navigator?.clipboard;
  return clipboard === undefined ? Promise.reject(new Error("no clipboard")) : clipboard.writeText(text);
}

function centred(screen: Screen): Screen {
  return { root: h("main", { class: "centre" }, screen.root), focus: screen.focus };
}

/** Shows the store's phase in `root` and follows it from then on. */
export function mount(root: HTMLElement, store: SessionStore, host: Host): void {
  const show = (screen: Screen): void => {
    root.replaceChildren(screen.root);
    screen.focus?.focus();
  };
  const signedOut = (notice: string | null): void => {
    const toJoin = (): void =>
      show(
        centred(
          joinScreen(
            store,
            () => signedOut(null),
            (joined, name) => show(centred(tokenScreen(store, joined, name, host.copy))),
          ),
        ),
      );
    show(centred(signInScreen(store, notice, toJoin)));
  };
  const render = (phase: Phase): void => {
    switch (phase.kind) {
      case "loading":
        show(centred({ root: panel("Loading", h("p", { class: "lede" }, "Asking the server who you are…")) }));
        return;
      case "error":
        show(centred({ root: panel("Something went wrong", h("p", { class: "error", role: "alert" }, phase.message)) }));
        return;
      case "local-name":
        show(centred(nameScreen(store, phase.current)));
        return;
      case "signed-out":
        signedOut(phase.notice);
        return;
      case "signed-in":
        show(shellScreen(store, phase.state));
        return;
    }
  };
  store.subscribe(render);
  render(store.phase);
  host.events?.addEventListener("visibilitychange", () => {
    if (host.events?.visibilityState === "visible") void store.check();
  });
}
