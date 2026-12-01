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
    expect(status).toEqual({ kind: "signed-in", name: "alice", board: "main" });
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
    expect(status).toEqual({ kind: "signed-in", name: "root", board: null });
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

  it("renders a hostile name as plain text", async () => {
    const name = '<img src=x onerror="alert(1)">';
    const el = rendered({ kind: "signed-in", name, board: "main" });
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

  it("sets attributes with setAttribute", () => {
    const el = h("p", { class: "note", "aria-live": "polite" }) as unknown as FakeElement;
    expect(el.getAttribute("class")).toBe("note");
    expect(el.getAttribute("aria-live")).toBe("polite");
  });

  it("refuses attributes that load or run something", () => {
    for (const name of ["href", "src", "srcdoc", "onclick", "ONLOAD", "Href", "xlink:href"]) {
      expect(() => h("p", { [name]: "x" }), name).toThrow(/not allowed/);
    }
  });

  it("refuses elements that load or run something", () => {
    for (const tag of ["script", "iframe", "object", "embed", "style", "link", "base", "SCRIPT"]) {
      expect(() => h(tag), tag).toThrow(/not allowed/);
    }
  });
});
