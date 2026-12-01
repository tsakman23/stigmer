// Plain JavaScript so it can read files without Node's type definitions as a dependency.
//
// A text scan of web/viewer/src for the ways a string becomes markup or code, a page navigates,
// or something is stored. It is a tripwire, not a parser: it does not try to catch obfuscation
// such as building a property name from pieces (`el["inner" + "HTML"]`); review covers that.
import { readdir, readFile } from "node:fs/promises";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const SRC = fileURLToPath(new URL("../src", import.meta.url));

/** Forbidden in every source file, dom.ts included. */
const EVERYWHERE = [
  ["innerHTML", /innerHTML/],
  ["outerHTML", /outerHTML/],
  ["insertAdjacentHTML", /insertAdjacentHTML/],
  ["document.write", /document\.write/],
  ["DOMParser", /DOMParser/],
  ["createContextualFragment", /createContextualFragment/],
  ["setHTML", /setHTML/],
  ["Function(", /Function\s*\(/],
  ["eval(", /\beval\s*\(/],
  ["setTimeout/setInterval with a string", /\bset(Timeout|Interval)\s*\(\s*["'`]/],
  ["location assignment", /\blocation\s*(\.\s*href\s*)?=(?!=)|\blocation\s*\.\s*(assign|replace)\s*\(/],
  ["document.cookie", /document\s*\.\s*cookie/],
  [".href =", /\.\s*href\s*=(?!=)/],
  [".src =", /\.\s*src\s*=(?!=)/],
  [".srcdoc =", /\.\s*srcdoc\s*=(?!=)/],
];

/** Forbidden outside src/dom.ts, the one place that makes elements. */
const OUTSIDE_DOM = [
  ["createElement", /createElement/],
  ["setAttribute", /setAttribute/],
];

/**
 * Forbidden outside the modules named here: the page never stores a credential. Task V2's
 * local-mode name is the one thing it may keep, through this module.
 */
const STORAGE = [
  ["localStorage", /localStorage/],
  ["sessionStorage", /sessionStorage/],
];
const STORAGE_ALLOWED = new Set(["local-name.ts"]);

async function sourceFiles(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const nested = await Promise.all(
    entries.map((e) => (e.isDirectory() ? sourceFiles(join(dir, e.name)) : [join(dir, e.name)])),
  );
  return nested.flat();
}

/** Every rule `text` breaks, for the file at `path` relative to src. */
function violations(path, text) {
  const rules = [
    ...EVERYWHERE,
    ...(path === "dom.ts" ? [] : OUTSIDE_DOM),
    ...(STORAGE_ALLOWED.has(path) ? [] : STORAGE),
  ];
  return rules.filter(([, pattern]) => pattern.test(text)).map(([name]) => `${path}: ${name}`);
}

describe("viewer source", () => {
  it("never turns strings into markup or code, navigates, or stores anything", async () => {
    const files = await sourceFiles(SRC);
    expect(files.length).toBeGreaterThan(0);
    const hits = [];
    for (const file of files) {
      const path = relative(SRC, file).split(sep).join("/");
      hits.push(...violations(path, await readFile(file, "utf8")));
    }
    expect(hits).toEqual([]);
  });

  it("catches each forbidden pattern", () => {
    const planted = {
      "a.ts": [
        "el.innerHTML = x", "el.outerHTML", "el.insertAdjacentHTML('x', y)", "document.write(x)",
        "new DOMParser()", "range.createContextualFragment(x)", "el.setHTML(x)", "Function('x')",
        "new Function('x')", "eval (x)", "setTimeout('x()', 1)", "setInterval(`x`, 1)",
        "location = x", "window.location.href = x", "location.assign(x)", "document.cookie",
        "a.href = x", "img.src = x", "f.srcdoc = x", "document.createElement('p')",
        "el.setAttribute('x', y)", "localStorage.setItem(k, v)", "sessionStorage.getItem(k)",
      ],
    };
    for (const line of planted["a.ts"]) {
      expect(violations("a.ts", line), line).not.toEqual([]);
    }
    for (const fine of ["setTimeout(() => x(), 1)", "if (a.href === b) {}", "const evaluation = 1"]) {
      expect(violations("a.ts", fine), fine).toEqual([]);
    }
    expect(violations("dom.ts", "document.createElement(x); el.setAttribute(a, b)")).toEqual([]);
    expect(violations("dom.ts", "el.innerHTML = x")).not.toEqual([]);
    expect(violations("local-name.ts", "localStorage.getItem(k)")).toEqual([]);
  });

  it("has a page with no inline script, style or handler", async () => {
    const html = await readFile(join(SRC, "index.html"), "utf8");
    const scripts = html.match(/<script\b[^>]*>/gi) ?? [];
    expect(scripts.length).toBeGreaterThan(0);
    for (const tag of scripts) expect(tag).toMatch(/\bsrc="\/viewer\/app\.js"/);
    expect(html).not.toMatch(/<script\b[^>]*>[^<]+<\/script>/i);
    expect(html).not.toMatch(/<style\b/i);
    expect(html).not.toMatch(/\sstyle\s*=/i);
    expect(html).not.toMatch(/\son[a-z]+\s*=/i);
    expect(html).toContain('<link rel="stylesheet" href="/viewer/app.css">');
  });
});
