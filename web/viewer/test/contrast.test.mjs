// Plain JavaScript so it can read the stylesheet without Node's type definitions.
//
// The borders that mark a control (inputs, plain buttons) and the accent (focus ring, primary
// buttons, links, the selected item's bar) must keep 3:1 against every surface they sit on,
// light and dark (WCAG 1.4.11), and text on the selected item's tint 4.5:1 (WCAG 1.4.3).
import { readFile } from "node:fs/promises";

import { describe, expect, it } from "vitest";

/** WCAG contrast of two #rrggbb colours. */
function contrast(a, b) {
  const lum = (hex) => {
    const [r, g, bl] = [1, 3, 5]
      .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
      .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
  };
  const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/** The stylesheet as the build bundles it: src/app.css's @import parts, in order. */
async function stylesheet() {
  const entry = await readFile(new URL("../src/app.css", import.meta.url), "utf8");
  const parts = [...entry.matchAll(/@import "\.\/(css\/[a-z-]+\.css)";/g)].map((m) => m[1]);
  expect(parts.length).toBeGreaterThan(0);
  const texts = await Promise.all(parts.map((p) => readFile(new URL("../src/" + p, import.meta.url), "utf8")));
  return texts.join("\n");
}

describe("stylesheet contrast", () => {
  it("keeps control borders and the accent at 3:1 or more on every surface", async () => {
    const css = await stylesheet();
    const split = css.indexOf("@media (prefers-color-scheme: dark)");
    expect(split).toBeGreaterThan(0);
    for (const [theme, block] of [["light", css.slice(0, split)], ["dark", css.slice(split)]]) {
      const colour = (name) => {
        const m = new RegExp("--" + name + ":\\s*(#[0-9a-f]{6})").exec(block);
        if (m === null) throw new Error("no --" + name + " in " + theme);
        return m[1];
      };
      for (const [part, surfaces] of [["control", ["paper", "mist"]], ["accent", ["paper", "mist", "selected"]]]) {
        for (const surface of surfaces) {
          expect(contrast(colour(part), colour(surface)), theme + " " + part + " on " + surface).toBeGreaterThanOrEqual(3);
        }
      }
      // The destructive button's label: paper on the error colour.
      expect(contrast(colour("paper"), colour("error")), theme + " paper on error").toBeGreaterThanOrEqual(4.5);
      // Text on the selected item's tint: body text contrast.
      expect(contrast(colour("ink"), colour("selected")), theme + " ink on selected").toBeGreaterThanOrEqual(4.5);
    }
  });

  it("turns off the browser's scroll anchoring in the panes, which keep the place themselves", async () => {
    // ui/conversation.ts moves the scroll position by what it adds above; Chrome's own anchoring
    // would add the same offset again (seen in a real browser), Safari has none.
    const css = await stylesheet();
    const pane = /\n\.pane \{([^}]*)\}/.exec(css);
    expect(pane?.[1]).toMatch(/overflow-anchor:\s*none;/);
  });

  it("keeps the page itself from scrolling: the board's row is the window's, and panes contain their hidden status lines", async () => {
    // A visually hidden status line is position: absolute; without a positioned pane it sits at
    // its place in the scrolled content and makes the whole page scroll (seen in a real browser).
    const css = await stylesheet();
    const pane = /\n\.pane \{([^}]*)\}/.exec(css);
    expect(pane?.[1]).toMatch(/position:\s*relative;/);
    const panes = /\n\.panes \{([^}]*)\}/.exec(css);
    expect(panes?.[1]).toMatch(/grid-template-rows:\s*minmax\(0, 1fr\);/);
  });

  it("keeps the composer's Send reachable: fields scroll, the footer stays, shorter on short windows", async () => {
    const css = await stylesheet();
    const rule = (sel) => new RegExp("\\n" + sel.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + " \\{([^}]*)\\}").exec(css)?.[1] ?? "";
    expect(rule(".composer")).toMatch(/display:\s*flex;/);
    expect(rule(".composer")).toMatch(/max-height:\s*45%;/);
    expect(rule(".composer-fields")).toMatch(/overflow-y:\s*auto;/);
    expect(rule(".composer-foot")).toMatch(/flex:\s*none;/);
    expect(css).toMatch(/@media \(max-height: 600px\) \{\s*\.composer \{\s*max-height:\s*35%;/);
    // The keyboard hint shows only while the text field has focus.
    expect(rule(".send-hint")).toMatch(/display:\s*none;/);
    expect(css).toContain(".composer:has(#compose-text:focus) .send-hint {");
  });

  it("measures contrast correctly", () => {
    expect(contrast("#000000", "#ffffff")).toBeCloseTo(21, 5);
    expect(contrast("#d7dde4", "#ffffff")).toBeLessThan(3);
  });
});
