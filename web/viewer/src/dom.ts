// The only way the viewer builds markup: elements from a tag, attributes set one by one with
// setAttribute, and children appended as nodes. A string child always becomes a text node, so text
// from the server (message bodies, names, labels) can never become markup (ADR 0006, ADR 0019).

export type Child = Node | string;
export type Props = Readonly<Record<string, string>>;

/** Elements that load or run something; the viewer never needs them. */
const FORBIDDEN_TAGS = new Set(["script", "iframe", "object", "embed", "style", "link", "base", "meta"]);

/** Attributes that load or run something: URLs, inline documents and event handlers. */
const FORBIDDEN_ATTRIBUTES = new Set(["href", "src", "srcdoc", "xlink:href", "action", "formaction"]);

function forbiddenAttribute(name: string): boolean {
  const lower = name.toLowerCase();
  return lower.startsWith("on") || FORBIDDEN_ATTRIBUTES.has(lower);
}

/** An element `tag` with `props` as attributes and `children` appended in order. */
export function h(tag: string, props: Props | null = null, ...children: Child[]): HTMLElement {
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
