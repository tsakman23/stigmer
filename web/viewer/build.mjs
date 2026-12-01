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
import { fileURLToPath } from "node:url";

import { build } from "esbuild";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const SRC = join(HERE, "src");
const ASSETS = fileURLToPath(new URL("../../crates/stigmer-api/assets/viewer/", import.meta.url));
const FILES = ["app.css", "app.js", "index.html"];

async function buildInto(dir) {
  await mkdir(dir, { recursive: true });
  await build({
    absWorkingDir: HERE,
    entryPoints: ["src/main.ts"],
    outfile: join(dir, "app.js"),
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
  await copyFile(join(SRC, "index.html"), join(dir, "index.html"));
  await copyFile(join(SRC, "app.css"), join(dir, "app.css"));
}

async function check() {
  const fresh = await mkdtemp(join(tmpdir(), "stigmer-viewer-"));
  try {
    await buildInto(fresh);
    const problems = [];
    const committed = (await readdir(ASSETS).catch(() => [])).sort();
    for (const extra of committed.filter((f) => !FILES.includes(f))) {
      problems.push(`${extra} is not produced by the build`);
    }
    for (const name of FILES) {
      const want = await readFile(join(fresh, name));
      const have = await readFile(join(ASSETS, name)).catch(() => null);
      if (have === null) problems.push(`${name} is missing`);
      else if (!want.equals(have)) problems.push(`${name} differs from a fresh build`);
    }
    if (problems.length > 0) {
      console.error("The committed viewer bundle (crates/stigmer-api/assets/viewer) does not match web/viewer/src:");
      for (const p of problems) console.error(`  - ${p}`);
      console.error('Run "npm run build" in web/viewer and commit the regenerated files.');
      process.exitCode = 1;
      return;
    }
    console.log("viewer bundle matches its source");
  } finally {
    await rm(fresh, { recursive: true, force: true });
  }
}

if (process.argv.includes("--check")) {
  await check();
} else {
  await buildInto(ASSETS);
  console.log(`built ${FILES.join(", ")} into crates/stigmer-api/assets/viewer`);
}
