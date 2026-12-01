// The drift check itself: on a copy of the viewer and its committed bundle, an untouched copy
// passes and a source change without a rebuild fails with the instruction to rebuild. No network.
import { appendFile, cp, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { checkBundle } from "../build.mjs";

const VIEWER = fileURLToPath(new URL("..", import.meta.url));
const ASSETS = fileURLToPath(new URL("../../../crates/stigmer-api/assets/viewer", import.meta.url));

let root;
let viewer;
let assets;

beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "stigmer-drift-"));
  viewer = join(root, "web", "viewer");
  assets = join(root, "crates", "stigmer-api", "assets", "viewer");
  await cp(VIEWER, viewer, {
    recursive: true,
    filter: (src) => !src.split(/[\\/]/).includes("node_modules"),
  });
  await cp(ASSETS, assets, { recursive: true });
});

afterEach(async () => {
  await rm(root, { recursive: true, force: true });
});

describe("npm run check", () => {
  it("passes on an untouched copy", async () => {
    const result = await checkBundle(viewer, assets);
    expect(result).toEqual({ ok: true, report: "viewer bundle matches its source" });
  });

  it("fails when a source file changes without a rebuild", async () => {
    await appendFile(join(viewer, "src", "main.ts"), "\nconsole.log(1);\n");
    const result = await checkBundle(viewer, assets);
    expect(result.ok).toBe(false);
    expect(result.report).toContain("app.js differs from a fresh build");
    expect(result.report).toContain('Run "npm run build" in web/viewer');
  });

  it("fails when the stylesheet changes without a rebuild", async () => {
    await appendFile(join(viewer, "src", "app.css"), "\np { color: red; }\n");
    const result = await checkBundle(viewer, assets);
    expect(result.ok).toBe(false);
    expect(result.report).toContain("app.css differs from a fresh build");
  });

  it("fails on a file the build does not produce", async () => {
    await appendFile(join(assets, "stray.js"), "x");
    const result = await checkBundle(viewer, assets);
    expect(result.ok).toBe(false);
    expect(result.report).toContain("stray.js is not produced by the build");
  });
});
