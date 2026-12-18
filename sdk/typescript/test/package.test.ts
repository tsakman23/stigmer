import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

// Compiled tests live in dist/test, sources in test; both are two levels below the sdk dir.
const SDK_DIR = resolve(fileURLToPath(new URL("../..", import.meta.url)));
const MAX_TARBALL_BYTES = 150 * 1024;

interface PackEntry {
  size: number;
  files: { path: string }[];
}

// --ignore-scripts: prepack would delete dist/ under the running tests; npm test has just rebuilt it.
function dryRunPack(): PackEntry {
  const out = execFileSync("npm", ["pack", "--dry-run", "--json", "--ignore-scripts"], {
    cwd: SDK_DIR,
    encoding: "utf8",
  });
  const [entry] = JSON.parse(out) as PackEntry[];
  assert.ok(entry, "npm pack printed no entry");
  return entry;
}

test("packed_tarball_holds_only_built_files_readme_license_and_manifest", () => {
  const entry = dryRunPack();
  const paths = entry.files.map((f) => f.path).sort();
  const outside = paths.filter(
    (p) =>
      !["package.json", "README.md", "LICENSE"].includes(p) &&
      !/^dist\/src\/[a-z-]+\.(js|d\.ts)$/.test(p),
  );
  assert.deepEqual(outside, [], "files outside the whitelist would be published");
  for (const name of ["package.json", "README.md", "LICENSE", "dist/src/index.js", "dist/src/index.d.ts"]) {
    assert.ok(paths.includes(name), `${name} is missing from the tarball`);
  }
  // Every module ships with its types.
  for (const js of paths.filter((p) => p.endsWith(".js"))) {
    assert.ok(paths.includes(js.replace(/\.js$/, ".d.ts")), `${js} has no .d.ts`);
  }
  assert.ok(entry.size < MAX_TARBALL_BYTES, `tarball is ${entry.size} bytes`);
});

test("package_has_no_runtime_dependencies_and_one_entry_point", () => {
  const pkg = JSON.parse(readFileSync(resolve(SDK_DIR, "package.json"), "utf8")) as Record<string, unknown>;
  for (const field of ["dependencies", "peerDependencies", "optionalDependencies", "bundleDependencies"]) {
    assert.equal(pkg[field], undefined, `${field} must stay empty: the SDK has zero runtime dependencies`);
  }
  assert.equal(pkg["main"], undefined, "exports is the entry point; a main field could drift from it");
  assert.deepEqual(pkg["exports"], {
    ".": { types: "./dist/src/index.d.ts", default: "./dist/src/index.js" },
  });
  assert.equal(pkg["types"], "./dist/src/index.d.ts");
  // ESM only (the README says so): adding a "require" condition means changing the README with it.
  assert.ok(!JSON.stringify(pkg["exports"]).includes('"require"'), "exports has a require condition");
});

test("packaged_license_is_the_repository_license", () => {
  assert.equal(
    readFileSync(resolve(SDK_DIR, "LICENSE"), "utf8"),
    readFileSync(resolve(SDK_DIR, "../../LICENSE"), "utf8"),
    "sdk/typescript/LICENSE must be a copy of the root LICENSE",
  );
});
