// Which screen shows: plain in-memory state, no router. Nothing about the session goes into the
// URL, the history or the title.

import { h } from "../dom";
import type { Phase, SessionStore } from "../session";
import { joinScreen, tokenScreen, type Clipboard } from "./join";
import { nameScreen } from "./name";
import { alertLine, heading, panel, type Screen } from "./parts";
import { shellScreen } from "./shell";
import { signInScreen } from "./signin";

/** What the page needs from its surroundings, so tests can supply their own. */
export type Host = {
  /** Writes text to the clipboard. */
  copy: Clipboard;
  /** The document, for the "page shown again" signal; none in tests that do not need it. */
  events?: Pick<Document, "addEventListener" | "visibilityState">;
  /** How long after a screen appears its message is announced (ms); tests use 0. */
  announceDelayMs?: number;
  /** Whether the window is narrow (one pane at a time); the browser's media query by default. */
  narrow?: () => boolean;
};

/** Long enough for screen readers to see the empty alert line before its text arrives. */
const ANNOUNCE_DELAY_MS = 100;

/** The browser's own clipboard. Unavailable outside a secure context: then copying fails plainly. */
export function browserClipboard(text: string): Promise<void> {
  const clipboard = globalThis.navigator?.clipboard;
  return clipboard === undefined ? Promise.reject(new Error("no clipboard")) : clipboard.writeText(text);
}

function centred(screen: Screen): Screen {
  return { ...screen, root: h("main", { class: "centre" }, screen.root) };
}

/** Shows the store's phase in `root` and follows it from then on. */
export function mount(root: HTMLElement, store: SessionStore, host: Host): void {
  const show = (screen: Screen): void => {
    root.replaceChildren(screen.root);
    screen.focus?.focus();
    const message = screen.announce;
    if (message !== undefined) {
      setTimeout(() => {
        message.line.textContent = message.text;
      }, host.announceDelayMs ?? ANNOUNCE_DELAY_MS);
    }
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
        show(centred({ root: panel(heading("Loading"), h("p", { class: "lede" }, "Asking the server who you are…")) }));
        return;
      case "error":
      {
        const line = alertLine();
        const title = heading("Something went wrong");
        show(centred({ root: panel(title, line), focus: title, announce: { line, text: phase.message } }));
        return;
      }
      case "local-name":
        show(centred(nameScreen(store, phase.current)));
        return;
      case "signed-out":
        signedOut(phase.notice);
        return;
      case "signed-in":
        show(shellScreen(store, phase.state, host.narrow === undefined ? {} : { narrow: host.narrow }));
        return;
    }
  };
  store.subscribe(render);
  render(store.phase);
  host.events?.addEventListener("visibilitychange", () => {
    if (host.events?.visibilityState === "visible") void store.check();
  });
}
