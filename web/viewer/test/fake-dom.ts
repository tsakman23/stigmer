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
  /** The element this one was appended to, if any: events bubble through it. */
  parent: FakeElement | null = null;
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
      } else if (node instanceof FakeElement) {
        if (node.parent !== null) node.parent.#detach(node);
        node.parent = this;
        this.childNodes.push(node);
      } else if (node instanceof FakeText) {
        this.childNodes.push(node);
      } else {
        throw new Error("append takes nodes or strings only");
      }
    }
  }

  #detach(node: FakeElement): void {
    this.childNodes = this.childNodes.filter((n) => n !== node);
    node.parent = null;
  }

  #orphanChildren(): void {
    for (const n of this.childNodes) if (n instanceof FakeElement) n.parent = null;
    this.childNodes = [];
  }

  prepend(...nodes: (FakeElement | FakeText | string)[]): void {
    const rest = this.childNodes;
    this.childNodes = [];
    this.append(...nodes);
    this.childNodes.push(...rest.filter((n) => !this.childNodes.includes(n)));
  }

  /** True when `node` is this element or below it. */
  contains(node: unknown): boolean {
    return node === this || this.descendants().includes(node as FakeElement);
  }

  replaceChildren(...nodes: (FakeElement | FakeText | string)[]): void {
    this.#orphanChildren();
    this.append(...nodes);
  }

  get textContent(): string {
    return this.childNodes.map((n) => n.textContent).join("");
  }

  set textContent(text: string) {
    this.#orphanChildren();
    if (text !== "") this.childNodes = [new FakeText(text)];
  }

  addEventListener(type: string, fn: Listener): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn]);
  }

  /**
   * Fires `type` at this element, then bubbles it through its ancestors and on to the document,
   * as a browser does, until a listener stops its propagation.
   */
  dispatch(type: string, init: KeyInit = {}): FakeEvent {
    const e = event(type, this, init);
    for (let at: FakeElement | null = this; at !== null && !e.propagationStopped; at = at.parent) {
      for (const fn of [...(at.listeners.get(type) ?? [])]) fn(e);
    }
    if (!e.propagationStopped) this.owner.deliver(e);
    return e;
  }

  /** A mouse click as a browser gives it: pointerdown, then click (unless disabled), both bubbling. */
  press(): void {
    this.dispatch("pointerdown");
    this.click();
  }

  click(): void {
    if (!this.disabled) this.dispatch("click");
  }

  /** Whether select() was called (a text field's text selected for copying). */
  selected = false;

  select(): void {
    this.selected = true;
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
    this.deliver(event(type, target));
  }

  /** Runs the document's listeners for an event bubbling up from an element. */
  deliver(e: FakeEvent): void {
    for (const fn of this.listeners.get(e.type) ?? []) fn(e);
  }
}

/** A fresh fake document. */
export function fakeDocument(): FakeDocument {
  return new FakeDocument();
}
