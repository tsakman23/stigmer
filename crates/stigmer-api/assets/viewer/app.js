// src/dom.ts
var FORBIDDEN_TAGS = /* @__PURE__ */ new Set(["script", "iframe", "object", "embed", "style", "link", "base", "meta"]);
var FORBIDDEN_ATTRIBUTES = /* @__PURE__ */ new Set(["href", "src", "srcdoc", "xlink:href", "action", "formaction"]);
function forbiddenAttribute(name) {
  const lower = name.toLowerCase();
  return lower.startsWith("on") || FORBIDDEN_ATTRIBUTES.has(lower);
}
function h(tag, props = null, ...children) {
  const name = tag.toLowerCase();
  if (FORBIDDEN_TAGS.has(name)) {
    throw new Error(`h: <${name}> is not allowed`);
  }
  const el = document.createElement(name);
  for (const [attr, value] of Object.entries(props ?? {})) {
    if (forbiddenAttribute(attr)) {
      throw new Error(`h: attribute ${attr} is not allowed`);
    }
    el.setAttribute(attr, value);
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
  return typeof o.principal === "string" && (o.board === null || o.board === void 0 || typeof o.board === "string") && typeof o.instance_admin === "boolean";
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
  if (board === null && !body.instance_admin) return { kind: "local" };
  return { kind: "signed-in", name: body.principal, board };
}
function describe(status) {
  switch (status.kind) {
    case "local":
      return h("p", null, "Local mode: this server is for this machine only, with no sign-in.");
    case "signed-in":
      return h(
        "p",
        null,
        status.board === null ? `Signed in as ${status.name} (whole server).` : `Signed in as ${status.name} on board ${status.board}.`
      );
    case "signed-out":
      return h("p", null, "Network mode. Sign-in is added in the next step.");
    case "error":
      return h("p", { class: "error", role: "alert" }, status.message);
  }
}
function renderStatus(status) {
  return h("section", { class: "status" }, h("h1", null, "Stigmer viewer"), describe(status));
}

// src/main.ts
var app = document.getElementById("app");
if (app !== null) {
  app.replaceChildren(h("p", null, "Loading…"));
  void loadStatus().then((status) => app.replaceChildren(renderStatus(status)));
}
