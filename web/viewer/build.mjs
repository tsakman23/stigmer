// Builds the viewer into crates/stigmer-api/assets/viewer, where stigmerd embeds it (ADR 0019).
//
//   node build.mjs           rebuild the committed assets
//   node build.mjs --check   rebuild into a temporary directory and fail if anything differs
//
// The output must be byte-for-byte reproducible from the source and the locked dependencies: no
// timestamps, no source maps, no absolute paths.

import { copyFile, mkdir, mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { build } from "esbuild";

const VIEWER = fileURLToPath(new URL(".", import.meta.url));
const ASSETS = fileURLToPath(new URL("../../crates/stigmer-api/assets/viewer/", import.meta.url));

/** The files the build produces, and the only files allowed in the assets directory. */
export const FILES = ["app.css", "app.js", "index.html"];

/** Builds the viewer whose package root is `viewerDir` into `outDir`. */
export async function buildInto(viewerDir, outDir) {
  await mkdir(outDir, { recursive: true });
  await build({
    absWorkingDir: viewerDir,
    entryPoints: ["src/main.ts"],
    outfile: join(outDir, "app.js"),
    bundle: true,
    format: "esm",
    platform: "browser",
    target: "es2022",
    charset: "utf8",
    legalComments: "none",
    minify: false,
    sourcemap: false,
    logLevel: "warning",
  });
  await copyFile(join(viewerDir, "src", "index.html"), join(outDir, "index.html"));
  // The stylesheet's parts (src/css) are bundled into one file: the page loads one stylesheet.
  await build({
    absWorkingDir: viewerDir,
    entryPoints: ["src/app.css"],
    outfile: join(outDir, "app.css"),
    bundle: true,
    charset: "utf8",
    legalComments: "none",
    minify: false,
    sourcemap: false,
    logLevel: "warning",
  });
}

/**
 * Rebuilds `viewerDir` into a temporary directory and compares it with `assetsDir` byte for
 * byte. `ok` is false on any difference, missing or extra file; `report` says what to do.
 */
export async function checkBundle(viewerDir, assetsDir) {
  const fresh = await mkdtemp(join(tmpdir(), "stigmer-viewer-"));
  try {
    await buildInto(viewerDir, fresh);
    const problems = [];
    const committed = (await readdir(assetsDir).catch(() => [])).sort();
    for (const extra of committed.filter((f) => !FILES.includes(f))) {
      problems.push(`${extra} is not produced by the build`);
    }
    for (const name of FILES) {
      const want = await readFile(join(fresh, name));
      const have = await readFile(join(assetsDir, name)).catch(() => null);
      if (have === null) problems.push(`${name} is missing`);
      else if (!want.equals(have)) problems.push(`${name} differs from a fresh build`);
    }
    if (problems.length === 0) return { ok: true, report: "viewer bundle matches its source" };
    return {
      ok: false,
      report: [
        "The committed viewer bundle (crates/stigmer-api/assets/viewer) does not match web/viewer/src:",
        ...problems.map((p) => `  - ${p}`),
        'Run "npm run build" in web/viewer and commit the regenerated files.',
      ].join("\n"),
    };
  } finally {
    await rm(fresh, { recursive: true, force: true });
  }
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.includes("--check")) {
    const { ok, report } = await checkBundle(VIEWER, ASSETS);
    if (ok) {
      console.log(report);
    } else {
      console.error(report);
      process.exitCode = 1;
    }
  } else {
    await buildInto(VIEWER, ASSETS);
    console.log(`built ${FILES.join(", ")} into crates/stigmer-api/assets/viewer`);
  }
}
