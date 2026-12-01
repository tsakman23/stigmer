// Entry point: shows who the server says the caller is.

import { h } from "./dom";
import { loadStatus, renderStatus } from "./status";

const app = document.getElementById("app");
if (app !== null) {
  app.replaceChildren(h("p", null, "Loading…"));
  void loadStatus().then((status) => app.replaceChildren(renderStatus(status)));
}
