#!/usr/bin/env bash
# Packs the SDK as `npm publish` would, installs the tarball into a new project outside the
# repository, and checks that it imports under Node and type-checks under tsc there.
# Reads from the public registry only; never publishes. Run from anywhere: scripts/check-pack.sh
set -euo pipefail

sdk_dir=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Empty user and global npm configs, so a machine's own registry or token settings play no part.
: >"$work/userconfig"
: >"$work/globalconfig"
tsc="$sdk_dir/node_modules/.bin/tsc"
[ -x "$tsc" ] || { echo "$tsc is missing: run npm ci in sdk/typescript first" >&2; exit 1; }

npm_flags=(--userconfig "$work/userconfig" --globalconfig "$work/globalconfig" --registry https://registry.npmjs.org/)

cmp "$sdk_dir/LICENSE" "$sdk_dir/../../LICENSE" || { echo "sdk/typescript/LICENSE differs from the root LICENSE" >&2; exit 1; }

# prepack rebuilds dist/ from scratch, so no stale file is packed.
(cd "$sdk_dir" && npm pack "${npm_flags[@]}" --pack-destination "$work")
tarball=$(cd "$work" && ls -- *.tgz)

app="$work/app"
mkdir "$app"
printf '{ "name": "pack-check", "private": true, "type": "module" }\n' >"$app/package.json"
(cd "$app" && npm install "${npm_flags[@]}" --no-audit --no-fund --ignore-scripts "$work/$tarball")

# No packed file may name a path of the build machine: the SDK, the repository, home or temp dirs.
repo_root=$(cd "$sdk_dir/../.." && pwd)
for path in "$sdk_dir" "$repo_root" "$HOME" "$work" /private/var /var/folders /tmp; do
  if grep -rqF -- "$path" "$app/node_modules/stigmer"; then
    echo "the packed files contain the build machine's path $path:" >&2
    grep -rlF -- "$path" "$app/node_modules/stigmer" >&2
    exit 1
  fi
done

# The full export list: a missing name fails, and so does a new one, so it is added here on purpose.
(cd "$app" && node --input-type=module -e '
import * as sdk from "stigmer";
const want = [
  "DEFAULT_CHANNEL_LIST_LIMIT", "DEFAULT_RUN_LEASE_SECONDS", "HEARTBEAT_DIVISOR", "MAX_CHANNEL_LIST_LIMIT",
  "MAX_CLAIM_WAIT_SECONDS", "MAX_LEASE_SECONDS", "MIN_LEASE_SECONDS", "Stigmer", "StigmerError", "Tasks",
  "isNeedsHuman", "isStaleClaim", "isTaskClaimed", "isWrongState", "runTask",
];
const have = Object.keys(sdk);
const missing = want.filter((name) => !have.includes(name));
const extra = have.filter((name) => !want.includes(name));
if (missing.length > 0 || extra.length > 0) {
  console.error("exports differ: missing [" + missing.join(", ") + "], not in the list [" + extra.join(", ") + "]");
  process.exit(1);
}
console.log("exports: " + have.sort().join(", "));
')

cat >"$app/check.ts" <<'EOF'
import { Stigmer, StigmerError, runTask, type Task, type WaitResult } from "stigmer";

export async function check(): Promise<string> {
  const board = new Stigmer({ url: "http://127.0.0.1:7878", as: "pack-check" });
  const waited: WaitResult = await board.wait({ fromNow: true, timeoutMs: 1_000 });
  const task: Task | null = await board.tasks.claimNext({ filter: { channel: "eng" } });
  const run = await runTask(board, { channel: "eng" }, async () => {});
  const error = new StigmerError("network", 0, "x");
  return `${waited.cursor} ${task?.state ?? "none"} ${run.outcome} ${error.code}`;
}
EOF
# Written by node so the SDK path is a JSON string, whatever characters it holds.
node -e '
const [file, types] = process.argv.slice(1);
const compilerOptions = {
  target: "ES2022", module: "NodeNext", moduleResolution: "NodeNext", strict: true, noEmit: true,
  skipLibCheck: false, typeRoots: [types], types: ["node"],
};
require("node:fs").writeFileSync(file, JSON.stringify({ compilerOptions, files: ["check.ts"] }, null, 2));
' "$app/tsconfig.json" "$sdk_dir/node_modules/@types"
"$tsc" -p "$app"
echo "the packed SDK installs, imports and type-checks in a clean project"
