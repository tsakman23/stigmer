// A minimal stand-in for the few DOM calls the viewer makes, so the tests need no DOM library.

export class FakeText {
  constructor(readonly data: string) {}

  get textContent(): string {
    return this.data;
  }
}

export class FakeElement {
  readonly attributes = new Map<string, string>();
  childNodes: (FakeElement | FakeText)[] = [];

  constructor(readonly tagName: string) {}

  setAttribute(name: string, value: string): void {
    this.attributes.set(name, value);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  append(...nodes: (FakeElement | FakeText)[]): void {
    for (const node of nodes) {
      if (!(node instanceof FakeElement || node instanceof FakeText)) {
        throw new Error("append takes nodes only");
      }
      this.childNodes.push(node);
    }
  }

  replaceChildren(...nodes: (FakeElement | FakeText)[]): void {
    this.childNodes = [];
    this.append(...nodes);
  }

  get textContent(): string {
    return this.childNodes.map((n) => n.textContent).join("");
  }

  /** Every descendant element, depth first. */
  descendants(): FakeElement[] {
    return this.childNodes.flatMap((n) =>
      n instanceof FakeElement ? [n, ...n.descendants()] : [],
    );
  }
}

export const fakeDocument = {
  createElement: (tag: string) => new FakeElement(tag),
  createTextNode: (data: string) => new FakeText(data),
};
