// Every package in the lockfile must come from the public npm registry, so a developer whose own
// npm configuration names another registry cannot commit its addresses (web/viewer/.npmrc pins
// the public one for installs made here).
import { readFile } from "node:fs/promises";

import { describe, expect, it } from "vitest";

const LOCK = new URL("../package-lock.json", import.meta.url);
const PUBLIC = "https://registry.npmjs.org/";

/** Every `resolved` URL in a parsed lockfile, with the package path it belongs to. */
function resolvedUrls(lock) {
  return Object.entries(lock.packages ?? {})
    .filter(([, entry]) => entry.resolved !== undefined)
    .map(([path, entry]) => ({ path, resolved: entry.resolved }));
}

describe("package-lock.json", () => {
  it("resolves every package from the public npm registry", async () => {
    const lock = JSON.parse(await readFile(LOCK, "utf8"));
    const urls = resolvedUrls(lock);
    expect(urls.length).toBeGreaterThan(0);
    const foreign = urls.filter((u) => typeof u.resolved !== "string" || !u.resolved.startsWith(PUBLIC));
    expect(foreign).toEqual([]);
  });
});
