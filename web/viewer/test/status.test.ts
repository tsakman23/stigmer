import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { h } from "../src/dom";
import { loadStatus, renderStatus, type Status } from "../src/status";
import { FakeElement, FakeText, fakeDocument } from "./fake-dom";

beforeEach(() => {
  vi.stubGlobal("document", fakeDocument);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

type Call = { url: string; init: RequestInit | undefined };

/** A fetch that records its calls and answers `status` with `body` as JSON. */
function fakeFetch(status: number, body: unknown): { fetch: typeof fetch; calls: Call[] } {
  const calls: Call[] = [];
  const fn = async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init });
    return new Response(JSON.stringify(body), {
      status,
      headers: { "content-type": "application/json" },
    });
  };
  return { fetch: fn as typeof fetch, calls };
}

function rendered(status: Status): FakeElement {
  return renderStatus(status) as unknown as FakeElement;
}

// The cases below without a `mode` field are what a server older than that field answers; the
// page falls back to inferring the mode from the other fields for them.
describe("loadStatus", () => {
  it("asks whoami on the same origin with the session cookie", async () => {
    const { fetch, calls } = fakeFetch(200, {
      principal: "anonymous",
      kind: "agent",
      board: null,
      role: "admin",
      instance_admin: false,
    });
    await loadStatus(fetch);
    expect(calls).toHaveLength(1);
    expect(calls[0]?.url).toBe("/v1/whoami");
    expect(calls[0]?.init?.method).toBe("GET");
    expect(calls[0]?.init?.credentials).toBe("same-origin");
  });

  it("uses the server address setting when one is given", async () => {
    const { fetch, calls } = fakeFetch(401, {});
    await loadStatus(fetch, "https://board.example");
    expect(calls[0]?.url).toBe("https://board.example/v1/whoami");
  });

  it("shows the mode for a local server", async () => {
    const { fetch } = fakeFetch(200, {
      principal: "anonymous",
      kind: "agent",
      board: null,
      role: "admin",
      instance_admin: false,
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "local" });
    const text = rendered(status).textContent;
    expect(text).toContain("Stigmer viewer");
    expect(text).toContain("Local mode");
  });

  it("shows the signed-in name in network mode", async () => {
    const { fetch } = fakeFetch(200, {
      principal: "alice",
      kind: "human",
      board: "main",
      role: "member",
      instance_admin: false,
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "signed-in", name: "alice", board: "main", instanceAdmin: false });
    const text = rendered(status).textContent;
    expect(text).toContain("Stigmer viewer");
    expect(text).toContain("Signed in as alice on board main");
  });

  it("names the instance credential in network mode", async () => {
    const { fetch } = fakeFetch(200, {
      principal: "root",
      kind: "human",
      board: null,
      role: null,
      instance_admin: true,
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "signed-in", name: "root", board: null, instanceAdmin: true });
    expect(rendered(status).textContent).toContain("Signed in as root (whole server)");
  });

  it("says sign-in comes next on a 401", async () => {
    const { fetch } = fakeFetch(401, {
      error: { code: "unauthorized", message: "invalid or expired credentials" },
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "signed-out" });
    const text = rendered(status).textContent;
    expect(text).toContain("Stigmer viewer");
    expect(text).toContain("Sign-in is added in the next step");
  });

  it("shows a plain error for any other answer", async () => {
    const { fetch } = fakeFetch(500, { error: { code: "internal", message: "internal error" } });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "error", message: "The server answered 500." });
    expect(rendered(status).textContent).toContain("The server answered 500.");
  });

  it("shows a plain error when the server cannot be reached", async () => {
    const failing = (async () => {
      throw new TypeError("network down");
    }) as typeof fetch;
    const status = await loadStatus(failing);
    expect(status).toEqual({ kind: "error", message: "Could not reach the server." });
  });

  it("treats a malformed whoami as an error", async () => {
    const { fetch } = fakeFetch(200, { principal: 7 });
    const status = await loadStatus(fetch);
    expect(status.kind).toBe("error");
  });

  it("reads local mode from whoami's mode field", async () => {
    // instance_admin true would read as network mode under the legacy inference; mode wins.
    const { fetch } = fakeFetch(200, {
      principal: "anonymous",
      kind: "agent",
      board: null,
      role: "admin",
      instance_admin: true,
      mode: "local",
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "local" });
    expect(rendered(status).textContent).toContain(
      "Local mode: this server is for this machine only, with no sign-in.",
    );
  });

  it("reads network mode from whoami's mode field", async () => {
    // No board and not instance_admin would read as local mode under the legacy inference.
    const { fetch } = fakeFetch(200, {
      principal: "carol",
      kind: "human",
      board: null,
      role: null,
      instance_admin: false,
      mode: "network",
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "signed-in", name: "carol", board: null, instanceAdmin: false });
    // Not the instance credential, so not "(whole server)". Today's server never answers this way.
    const text = rendered(status).textContent;
    expect(text).toContain("Signed in as carol.");
    expect(text).not.toContain("whole server");
  });

  it("shows the board of a network-mode member from whoami's mode field", async () => {
    const { fetch } = fakeFetch(200, {
      principal: "alice",
      kind: "human",
      board: "main",
      role: "member",
      instance_admin: false,
      mode: "network",
    });
    const status = await loadStatus(fetch);
    expect(status).toEqual({ kind: "signed-in", name: "alice", board: "main", instanceAdmin: false });
  });

  it("treats an unknown mode as an error", async () => {
    for (const mode of ["both", "LOCAL", null, 1]) {
      const { fetch } = fakeFetch(200, {
        principal: "alice",
        kind: "human",
        board: null,
        role: null,
        instance_admin: false,
        mode,
      });
      const status = await loadStatus(fetch);
      expect(status, String(mode)).toEqual({
        kind: "error",
        message: "The server's answer was not understood.",
      });
    }
  });

  it("renders a hostile name as plain text", async () => {
    const name = '<img src=x onerror="alert(1)">';
    const el = rendered({ kind: "signed-in", name, board: "main", instanceAdmin: false });
    expect(el.textContent).toContain(name);
    expect(el.descendants().map((e) => e.tagName)).not.toContain("img");
  });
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

  it("refuses ids and names that would clobber document or window properties", () => {
    for (const name of ["location", "document", "window", "cookie", "body", "forms", "attributes", "Location"]) {
      expect(() => h("div", { id: name }), name).toThrow(/not allowed/);
      expect(() => h("input", { name }), name).toThrow(/not allowed/);
    }
  });
});
