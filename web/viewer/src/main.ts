// Entry point: finds out who the page is and shows the matching screen.

import { Api } from "./api";
import { SessionStore } from "./session";
import { browserClipboard, mount } from "./ui/app";

const root = document.getElementById("app");
if (root !== null) {
  // The server address setting: the origin that served the page (design section 10).
  const store = new SessionStore(new Api(""));
  mount(root, store, { copy: browserClipboard, events: document });
  void store.load();
}
