// Local mode: no sign-in, so the person chooses the name their messages are posted under. It is
// checked with the server's rules and kept in this browser. No server call is made here.

import { h } from "../dom";
import { MESSAGES } from "../messages";
import type { SessionStore } from "../session";
import { alertLine, busy, button, field, heading, input, onEnter, panel, type Screen } from "./parts";

export function nameScreen(store: SessionStore, current: string | null): Screen {
  const name = input("local-name", "text", { withHint: true });
  if (current !== null) name.value = current;
  const error = alertLine();
  const submit = async (): Promise<void> => {
    try {
      store.setLocalName(name.value.trim());
    } catch {
      error.textContent = MESSAGES.nameInvalid;
      name.focus();
    }
  };
  const save = button("Continue", () => void busy([save], submit));
  onEnter(name, () => void busy([save], submit));
  const root = panel(
    heading(MESSAGES.namePrompt),
    h("p", { class: "lede" }, "This server runs in local mode, for this machine only, so there is no sign-in. Your name is kept in this browser."),
    error,
    field("Name", name, MESSAGES.nameHint),
    h("div", { class: "actions" }, save),
  );
  return { root, focus: name };
}
