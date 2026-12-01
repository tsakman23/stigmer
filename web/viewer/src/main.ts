// Entry point: finds out who the page is and shows the matching screen.

import { Api } from "./api";
import { SessionStore } from "./session";
import { browserClipboard, mount } from "./ui/app";

const root = document.getElementById("app");
if (root !== null) {
  // The server address setting: the origin that served the page (design section 10).
  const store = new SessionStore(new Api(""));
  const page = mount(root, store, { copy: browserClipboard, events: document });
  // Leaving the page stops live updates, so its wait does not linger on the server. A page kept
  // in the back-forward cache is not disposed: its aborted wait reconnects when it is shown again.
  globalThis.addEventListener("pagehide", (event) => {
    if (!(event as PageTransitionEvent).persisted) page.dispose();
  });
  void store.load();
}
