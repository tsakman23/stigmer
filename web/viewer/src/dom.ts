// The only way the viewer builds markup: elements from an allow-listed tag, allow-listed attributes
// set one by one with setAttribute, and children appended as nodes. A string child always becomes
// a text node, so text from the server (message bodies, names, labels) can never become markup
// (ADR 0006, ADR 0019). Anything not on a list below throws.

export type Child = Node | string;
export type Props = Readonly<Record<string, string>>;

/** Plain content and form controls. No element here loads, runs or submits anything. */
const TAGS = new Set([
  "div", "span", "p", "h1", "h2", "h3", "h4", "ul", "ol", "li", "button", "input", "textarea",
  "select", "option", "label", "strong", "em", "code", "pre", "small", "section", "nav", "header",
  "footer", "main", "aside",
]);

/** Attributes that only describe; none takes a URL, a style or code. */
const ATTRIBUTES = new Set([
  "class", "id", "type", "value", "placeholder", "disabled", "title", "role", "tabindex", "for",
  "name", "rows", "cols", "min", "max", "readonly", "autocomplete", "spellcheck", "autocapitalize",
]);

/** `aria-*` and `data-*`, lowercase. */
const PREFIXED = /^(aria|data)-[a-z0-9]+(-[a-z0-9]+)*$/;

/** A conservative shape for `id` and `name` values. */
const IDENTIFIER = /^[A-Za-z][A-Za-z0-9_-]{0,63}$/;

/** Names that would shadow document or window properties if used as an id or name. */
const CLOBBERING = new Set(["location", "document", "window", "cookie", "body", "forms", "attributes"]);

/** No value may look like a script URL, even on an attribute that never loads one. */
const SCRIPT_URL = /^[\s\x00-\x1f]*javascript:/i;

function checkAttribute(name: string, value: string): void {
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

/** Sets one attribute on `el` after the same checks as h(): for state that changes, such as which pane shows. */
export function setAttr(el: HTMLElement, name: string, value: string): void {
  checkAttribute(name, value);
  el.setAttribute(name.toLowerCase(), value);
}

/** An element `tag` with `props` as attributes and `children` appended in order. */
export function h(tag: string, props: Props | null = null, ...children: Child[]): HTMLElement {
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
