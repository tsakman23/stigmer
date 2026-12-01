// Plain JavaScript so it can read files without Node's type definitions as a dependency.
import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const SRC = fileURLToPath(new URL("../src", import.meta.url));

/** Ways to turn a string into markup or code. None may appear anywhere in the viewer source. */
const FORBIDDEN = [
  "innerHTML",
  "outerHTML",
  "insertAdjacentHTML",
  "document.write",
  "eval(",
  "new Function(",
];

async function sourceFiles(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const nested = await Promise.all(
    entries.map((e) => (e.isDirectory() ? sourceFiles(join(dir, e.name)) : [join(dir, e.name)])),
  );
  return nested.flat();
}

describe("viewer source", () => {
  it("never turns strings into markup or code", async () => {
    const files = await sourceFiles(SRC);
    expect(files.length).toBeGreaterThan(0);
    const hits = [];
    for (const file of files) {
      const text = await readFile(file, "utf8");
      for (const word of FORBIDDEN) {
        if (text.includes(word)) hits.push(`${file}: ${word}`);
      }
    }
    expect(hits).toEqual([]);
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
