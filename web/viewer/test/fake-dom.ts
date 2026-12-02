// A minimal stand-in for the few DOM calls the viewer makes, so the tests need no DOM library.
// It records every element it makes, so a test can search even nodes no longer on the page.

export class FakeText {
  constructor(readonly data: string) {}

  get textContent(): string {
    return this.data;
  }
}

type Listener = (event: FakeEvent) => void;

export type KeyInit = { key?: string; ctrlKey?: boolean; metaKey?: boolean; shiftKey?: boolean };

export type FakeEvent = {
  type: string;
  key?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  target: unknown;
  defaultPrevented: boolean;
  propagationStopped: boolean;
  preventDefault(): void;
  stopPropagation(): void;
};

function event(type: string, target: unknown, init: KeyInit = {}): FakeEvent {
  return {
    type,
    ...init,
    target,
    defaultPrevented: false,
    propagationStopped: false,
    preventDefault() {
      this.defaultPrevented = true;
    },
    stopPropagation() {
      this.propagationStopped = true;
    },
  };
}

export class FakeElement {
  readonly attributes = new Map<string, string>();
  childNodes: (FakeElement | FakeText)[] = [];
  readonly listeners = new Map<string, Listener[]>();
  disabled = false;
  #value: string | null = null;

  constructor(
    readonly tagName: string,
    private readonly owner: FakeDocument,
  ) {}

  setAttribute(name: string, value: string): void {
    this.attributes.set(name, value);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  get id(): string {
    return this.getAttribute("id") ?? "";
  }

  get type(): string {
    return this.getAttribute("type") ?? "";
  }

  set type(value: string) {
    this.setAttribute("type", value);
  }

  /** Like a form control's value property: starts as the value attribute, then lives apart. */
  get value(): string {
    return this.#value ?? this.getAttribute("value") ?? "";
  }

  set value(v: string) {
    this.#value = v;
  }

  get readOnly(): boolean {
    return this.attributes.has("readonly");
  }

  set readOnly(on: boolean) {
    if (on) this.attributes.set("readonly", "");
    else this.attributes.delete("readonly");
  }

  append(...nodes: (FakeElement | FakeText | string)[]): void {
    for (const node of nodes) {
      if (typeof node === "string") {
        this.childNodes.push(new FakeText(node));
      } else if (node instanceof FakeElement || node instanceof FakeText) {
        this.childNodes.push(node);
      } else {
        throw new Error("append takes nodes or strings only");
      }
    }
  }

  prepend(...nodes: (FakeElement | FakeText | string)[]): void {
    const rest = this.childNodes;
    this.childNodes = [];
    this.append(...nodes);
    this.childNodes.push(...rest);
  }

  /** True when `node` is this element or below it. */
  contains(node: unknown): boolean {
    return node === this || this.descendants().includes(node as FakeElement);
  }

  replaceChildren(...nodes: (FakeElement | FakeText | string)[]): void {
    this.childNodes = [];
    this.append(...nodes);
  }

  get textContent(): string {
    return this.childNodes.map((n) => n.textContent).join("");
  }

  set textContent(text: string) {
    this.childNodes = text === "" ? [] : [new FakeText(text)];
  }

  addEventListener(type: string, fn: Listener): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);
  }

  dispatch(type: string, init: KeyInit = {}): FakeEvent {
    const e = event(type, this, init);
    for (const fn of this.listeners.get(type) ?? []) fn(e);
    return e;
  }

  click(): void {
    if (!this.disabled) this.dispatch("click");
  }

  /** The options of the last focus() call, such as preventScroll. */
  focusOptions: { preventScroll?: boolean } | undefined;

  focus(options?: { preventScroll?: boolean }): void {
    this.focusOptions = options;
    this.owner.activeElement = this;
  }

  /** Every descendant element, depth first. */
  descendants(): FakeElement[] {
    return this.childNodes.flatMap((n) => (n instanceof FakeElement ? [n, ...n.descendants()] : []));
  }

  /** Every text node at or under this element. */
  texts(): FakeText[] {
    return this.childNodes.flatMap((n) => (n instanceof FakeElement ? n.texts() : [n]));
  }

  /** The descendant with `id`; throws when there is none. */
  byId(id: string): FakeElement {
    const found = this.descendants().find((e) => e.id === id);
    if (found === undefined) throw new Error(`no element #${id}`);
    return found;
  }

  /** The button whose text is `label`; throws when there is none. */
  button(label: string): FakeElement {
    const found = this.descendants().find((e) => e.tagName === "button" && e.textContent === label);
    if (found === undefined) throw new Error(`no button "${label}"`);
    return found;
  }

  /** The text of the alert line(s). */
  alerts(): string[] {
    return this.descendants()
      .filter((e) => e.getAttribute("role") === "alert")
      .map((e) => e.textContent);
  }
}

export class FakeDocument {
  /** Every element ever made, attached or not. */
  readonly created: FakeElement[] = [];
  readonly texts: FakeText[] = [];
  readonly listeners = new Map<string, Listener[]>();
  activeElement: FakeElement | null = null;
  visibilityState: "visible" | "hidden" = "visible";
  readonly titles: string[] = [];
  #title = "Stigmer";

  createElement(tag: string): FakeElement {
    const el = new FakeElement(tag, this);
    this.created.push(el);
    return el;
  }

  createTextNode(data: string): FakeText {
    const node = new FakeText(data);
    this.texts.push(node);
    return node;
  }

  get title(): string {
    return this.#title;
  }

  set title(value: string) {
    this.titles.push(value);
    this.#title = value;
  }

  addEventListener(type: string, fn: Listener): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);
  }

  removeEventListener(type: string, fn: Listener): void {
    this.listeners.set(
      type,
      (this.listeners.get(type) ?? []).filter((f) => f !== fn),
    );
  }

  /** Fires `type` at the document's listeners, as if it bubbled up from `target` (the document by default). */
  dispatch(type: string, target: unknown = this): void {
    for (const fn of this.listeners.get(type) ?? []) fn(event(type, target));
  }
}

/** A fresh fake document. */
export function fakeDocument(): FakeDocument {
  return new FakeDocument();
}
