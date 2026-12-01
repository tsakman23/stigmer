// src/dom.ts
var TAGS = /* @__PURE__ */ new Set([
  "div",
  "span",
  "p",
  "h1",
  "h2",
  "h3",
  "h4",
  "ul",
  "ol",
  "li",
  "button",
  "input",
  "textarea",
  "select",
  "option",
  "label",
  "strong",
  "em",
  "code",
  "pre",
  "small",
  "section",
  "nav",
  "header",
  "footer",
  "main",
  "aside"
]);
var ATTRIBUTES = /* @__PURE__ */ new Set([
  "class",
  "id",
  "type",
  "value",
  "placeholder",
  "disabled",
  "title",
  "role",
  "tabindex",
  "for",
  "name",
  "rows",
  "cols",
  "min",
  "max"
]);
var PREFIXED = /^(aria|data)-[a-z0-9]+(-[a-z0-9]+)*$/;
var IDENTIFIER = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;
var CLOBBERING = /* @__PURE__ */ new Set(["location", "document", "window", "cookie", "body", "forms", "attributes"]);
var SCRIPT_URL = /^[\s\x00-\x1f]*javascript:/i;
function checkAttribute(name, value) {
  const lower = name.toLowerCase();
  if (!ATTRIBUTES.has(lower) && !PREFIXED.test(lower)) {
    throw new Error(`h: attribute ${name} is not allowed`);
  }
  if (lower === "id" || lower === "name") {
    if (!IDENTIFIER.test(value) || CLOBBERING.has(value.toLowerCase())) {
      throw new Error(`h: this ${lower} value is not allowed`);
    }
  }
  if (SCRIPT_URL.test(value)) {
    throw new Error("h: a script URL value is not allowed");
  }
}
function h(tag, props = null, ...children) {
  const name = tag.toLowerCase();
  if (!TAGS.has(name)) {
    throw new Error(`h: <${tag}> is not allowed`);
  }
  const el = document.createElement(name);
  for (const [attr, value] of Object.entries(props ?? {})) {
    checkAttribute(attr, value);
    el.setAttribute(attr.toLowerCase(), value);
  }
  for (const child of children) {
    el.append(typeof child === "string" ? document.createTextNode(child) : child);
  }
  return el;
}

// src/status.ts
function isWhoAmI(v) {
  if (typeof v !== "object" || v === null) return false;
  const o = v;
  return typeof o.principal === "string" && (o.board === null || o.board === void 0 || typeof o.board === "string") && typeof o.instance_admin === "boolean" && (o.mode === void 0 || o.mode === "local" || o.mode === "network");
}
async function loadStatus(fetchFn = (input, init) => fetch(input, init), server = "") {
  let response;
  try {
    response = await fetchFn(`${server}/v1/whoami`, {
      method: "GET",
      credentials: "same-origin",
      headers: { accept: "application/json" }
    });
  } catch {
    return { kind: "error", message: "Could not reach the server." };
  }
  if (response.status === 401) return { kind: "signed-out" };
  if (response.status !== 200) {
    return { kind: "error", message: `The server answered ${response.status}.` };
  }
  let body;
  try {
    body = await response.json();
  } catch {
    body = void 0;
  }
  if (!isWhoAmI(body)) {
    return { kind: "error", message: "The server's answer was not understood." };
  }
  const board = body.board ?? null;
  const mode = body.mode ?? legacyMode(body.instance_admin, board);
  if (mode === "local") return { kind: "local" };
  return { kind: "signed-in", name: body.principal, board, instanceAdmin: body.instance_admin };
}
function legacyMode(instanceAdmin, board) {
  return board === null && !instanceAdmin ? "local" : "network";
}
function statusText(status) {
  switch (status.kind) {
    case "local":
      return h("p", null, "Local mode: this server is for this machine only, with no sign-in.");
    case "signed-in":
      return h("p", null, signedInText(status.name, status.board, status.instanceAdmin));
    case "signed-out":
      return h("p", null, "Network mode. Sign-in is added in the next step.");
    case "error":
      return h("p", { class: "error", role: "alert" }, status.message);
  }
}
function signedInText(name, board, instanceAdmin) {
  if (board !== null) return `Signed in as ${name} on board ${board}.`;
  if (instanceAdmin) return `Signed in as ${name} (whole server).`;
  return `Signed in as ${name}.`;
}
function renderStatus(status) {
  return h("section", { class: "status" }, h("h1", null, "Stigmer viewer"), statusText(status));
}

// src/main.ts
var app = document.getElementById("app");
if (app !== null) {
  app.replaceChildren(h("p", null, "Loading…"));
  void loadStatus().then((status) => app.replaceChildren(renderStatus(status)));
}
