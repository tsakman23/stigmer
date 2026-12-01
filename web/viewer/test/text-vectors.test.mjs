// Plain JavaScript so it can read a file without Node's type definitions as a dependency.
//
// The shared test vectors: the same file the CLI's neutraliser test loads
// (crates/stigmer-cli/src/render.rs), so the viewer and the CLI agree on every rule they share
// (ADR 0020).
import { readFile } from "node:fs/promises";

import { describe, expect, it } from "vitest";

import { displayText } from "../src/text.ts";

const VECTORS = new URL("../../../crates/stigmer-cli/tests/data/neutralise-vectors.json", import.meta.url);

describe("shared neutraliser vectors", () => {
  it("gives the CLI's expected text for every shared vector", async () => {
    const { vectors } = JSON.parse(await readFile(VECTORS, "utf8"));
    expect(vectors.length).toBeGreaterThan(10);
    for (const { name, input, expected } of vectors) {
      expect(displayText(input), name).toBe(expected);
    }
  });
});
