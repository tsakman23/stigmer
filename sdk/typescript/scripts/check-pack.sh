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
npm_flags=(--userconfig "$work/userconfig" --globalconfig "$work/globalconfig" --registry https://registry.npmjs.org/)

cmp "$sdk_dir/LICENSE" "$sdk_dir/../../LICENSE" || { echo "sdk/typescript/LICENSE differs from the root LICENSE" >&2; exit 1; }

# prepack rebuilds dist/ from scratch, so no stale file is packed.
(cd "$sdk_dir" && npm pack "${npm_flags[@]}" --pack-destination "$work")
tarball=$(cd "$work" && ls -- *.tgz)

app="$work/app"
mkdir "$app"
printf '{ "name": "pack-check", "private": true, "type": "module" }\n' >"$app/package.json"
(cd "$app" && npm install "${npm_flags[@]}" --no-audit --no-fund --ignore-scripts "$work/$tarball")

if grep -rqF "$sdk_dir" "$app/node_modules/stigmer"; then
  echo "the packed files contain the build machine's path $sdk_dir" >&2
  exit 1
fi

(cd "$app" && node --input-type=module -e '
import * as sdk from "stigmer";
const want = ["Stigmer", "StigmerError", "Tasks", "runTask", "isStaleClaim", "isTaskClaimed", "isWrongState", "isNeedsHuman"];
const missing = want.filter((name) => !(name in sdk));
if (missing.length > 0) {
  console.error("missing exports: " + missing.join(", "));
  process.exit(1);
}
console.log("exports: " + Object.keys(sdk).sort().join(", "));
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
cat >"$app/tsconfig.json" <<EOF
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "NodeNext",
    "moduleResolution": "NodeNext",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": false,
    "typeRoots": ["$sdk_dir/node_modules/@types"],
    "types": ["node"]
  },
  "files": ["check.ts"]
}
EOF
"$sdk_dir/node_modules/.bin/tsc" -p "$app"
echo "the packed SDK installs, imports and type-checks in a clean project"
