// Plain JavaScript so it can read files without Node's type definitions as a dependency.
//
// A text scan of the invite screen for where the invite's secret goes: the answer's `invite`
// field is read in one place, handed to show(), and put into the box's value there, and nowhere
// else (no text, attribute, label, title or status line). A tripwire; the DOM tests in
// invites.test.ts check the page itself.
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const FILE = fileURLToPath(new URL("../src/ui/invites.ts", import.meta.url));

/** The code of `text` without its comments. */
const code = (text) => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");

/** Every line of `source` that touches the secret, other than the ones allowed. */
export function secretUses(source) {
  const allowed = [
    /^\s*const show = \(secret: string, expiresAtMs: number, forKind: PrincipalKind, forRole: Role\): void => \{$/,
    /^\s*shown\.value = secret;$/,
    /^\s*show\(made\.invite, made\.expires_at_ms, forKind, forRole\);$/,
  ];
  return code(source)
    .split("\n")
    .filter((line) => /\bsecret\b|\.invite\b/.test(line))
    .filter((line) => !allowed.some((rule) => rule.test(line)));
}

describe("the invite screen's source", () => {
  it("puts the secret only into the box's value", async () => {
    const source = await readFile(FILE, "utf8");
    expect(secretUses(source)).toEqual([]);
    expect(code(source).match(/\.invite\b/g)?.length).toBe(1);
    expect(code(source).match(/\bsecret\b/g)?.length).toBe(2);
  });

  it("catches the secret going anywhere else", () => {
    for (const planted of [
      'setAttr(shown, "aria-label", secret);',
      'h("p", null, made.invite)',
      "ctx.status.textContent = made.invite;",
      'h("input", { value: secret })',
      'shown.title = secret;',
    ]) {
      expect(secretUses(planted), planted).not.toEqual([]);
    }
  });
});
