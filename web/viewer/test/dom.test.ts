import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { h, setAttr } from "../src/dom";
import { FakeElement, FakeText, fakeDocument } from "./fake-dom";

beforeEach(() => {
  vi.stubGlobal("document", fakeDocument());
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("h", () => {
  it("makes text nodes from strings and never parses HTML", () => {
    const el = h("p", null, "<b>bold</b>") as unknown as FakeElement;
    expect(el.childNodes).toHaveLength(1);
    expect(el.childNodes[0]).toBeInstanceOf(FakeText);
    expect(el.textContent).toBe("<b>bold</b>");
  });

  it("sets allowed attributes with setAttribute, names in lowercase", () => {
    expect((h("p", { "DATA-Seq": "1" }) as unknown as FakeElement).getAttribute("data-seq")).toBe("1");
    const el = h("p", {
      class: "note",
      "aria-live": "polite",
      "data-seq": "7",
      id: "status-1",
      title: "hello",
    }) as unknown as FakeElement;
    expect(el.getAttribute("class")).toBe("note");
    expect(el.getAttribute("aria-live")).toBe("polite");
    expect(el.getAttribute("data-seq")).toBe("7");
    expect(el.getAttribute("id")).toBe("status-1");
  });

  it("allows the form attributes the sign-in screens use", () => {
    const el = h("input", { readonly: "", autocomplete: "off", spellcheck: "false", autocapitalize: "off" }) as unknown as FakeElement;
    expect(el.getAttribute("readonly")).toBe("");
    expect(el.getAttribute("autocomplete")).toBe("off");
    expect(el.getAttribute("spellcheck")).toBe("false");
    expect(el.getAttribute("autocapitalize")).toBe("off");
  });

  it("allows every listed tag, in any case", () => {
    for (const tag of ["div", "span", "h1", "h4", "button", "textarea", "aside", "DIV", "Section"]) {
      expect(() => h(tag), tag).not.toThrow();
    }
  });

  it("refuses every tag not on the list, in any case", () => {
    for (const tag of [
      "script", "SCRIPT", "iframe", "frame", "object", "embed", "style", "link", "base", "meta",
      "META", "svg", "Svg", "math", "template", "form", "a", "img", "video", "audio", "h5", "custom-el",
    ]) {
      expect(() => h(tag), tag).toThrow(/not allowed/);
    }
  });

  it("refuses every attribute not on the list, in any case", () => {
    for (const name of [
      "href", "HREF", "src", "srcset", "srcdoc", "poster", "ping", "style", "STYLE", "action",
      "formaction", "xlink:href", "onclick", "ONLOAD", "onError", "on", "aria", "data-",
      "aria-x y", "autofocus", "contenteditable",
    ]) {
      expect(() => h("p", { [name]: "x" }), name).toThrow(/not allowed/);
    }
  });

  it("refuses script URL values on any attribute", () => {
    for (const value of ["javascript:alert(1)", "JavaScript:x", "  javascript:x", "\tjavascript:x"]) {
      expect(() => h("p", { title: value }), value).toThrow(/not allowed/);
      expect(() => h("p", { "data-x": value }), value).toThrow(/not allowed/);
    }
    expect(() => h("p", { href: "javascript:alert(1)" })).toThrow(/not allowed/);
  });

  it("allows only conservative id and name values", () => {
    for (const ok of ["a", "main-pane", "x_1", "A".repeat(64)]) {
      expect(() => h("div", { id: ok }), ok).not.toThrow();
      expect(() => h("input", { name: ok }), ok).not.toThrow();
    }
    for (const bad of ["", "1a", "-a", "a b", "a.b", "a:b", "A".repeat(65)]) {
      expect(() => h("div", { id: bad }), bad).toThrow(/not allowed/);
      expect(() => h("input", { name: bad }), bad).toThrow(/not allowed/);
    }
  });

  it("setAttr applies the same checks as h", () => {
    const el = h("div") as unknown as FakeElement;
    setAttr(el as unknown as HTMLElement, "data-view", "threads");
    expect(el.getAttribute("data-view")).toBe("threads");
    expect(() => setAttr(el as unknown as HTMLElement, "onclick", "x")).toThrow(/not allowed/);
    expect(() => setAttr(el as unknown as HTMLElement, "href", "x")).toThrow(/not allowed/);
    expect(() => setAttr(el as unknown as HTMLElement, "title", "javascript:x")).toThrow(/not allowed/);
  });

  it("refuses ids and names that would clobber document or window properties", () => {
    for (const name of ["location", "document", "window", "cookie", "body", "forms", "attributes", "Location"]) {
      expect(() => h("div", { id: name }), name).toThrow(/not allowed/);
      expect(() => h("input", { name }), name).toThrow(/not allowed/);
    }
  });
});
