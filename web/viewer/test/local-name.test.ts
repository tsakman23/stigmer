import { describe, expect, it } from "vitest";

import { isValidName, loadLocalName, saveLocalName } from "../src/local-name";

const ZERO_WIDTH = String.fromCodePoint(0x200b);

describe("local-name", () => {
  it("accepts what the server's Principal accepts", () => {
    for (const ok of ["a", "alice", "a.b_c-d", "0", "a".repeat(64)]) expect(isValidName(ok), ok).toBe(true);
    for (const bad of ["", "A", "a b", "a".repeat(65), "é", "a" + ZERO_WIDTH, "a/b", "a:b"]) {
      expect(isValidName(bad), bad).toBe(false);
    }
  });

  it("refuses to save an invalid name and survives storage that throws", () => {
    const writes: string[] = [];
    const storage = { getItem: () => null, setItem: (_k: string, v: string) => void writes.push(v) };
    expect(() => saveLocalName("Bad", storage)).toThrow();
    expect(writes).toEqual([]);
    const broken = {
      getItem: () => {
        throw new Error("off");
      },
      setItem: () => {
        throw new Error("off");
      },
    };
    expect(loadLocalName(broken)).toBeNull();
    expect(() => saveLocalName("ok", broken)).not.toThrow();
    expect(loadLocalName(null)).toBeNull();
  });
});
