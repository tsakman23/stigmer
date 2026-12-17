#!/usr/bin/env bash
# Checks that every npm project in the repository (each tracked package-lock.json) gets
# Dependabot update PRs (.github/dependabot.yml) and a weekly npm audit against the public
# registry (.github/workflows/audit.yml), so a new or forgotten lockfile cannot go unwatched.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
dependabot="$root/.github/dependabot.yml"
audit="$root/.github/workflows/audit.yml"
failed=0
fail() {
  echo "test-npm-watch: $*" >&2
  failed=1
}

# Directories of the npm entries in dependabot.yml, one per line, as "/sdk/typescript".
watched=$(awk '
  /package-ecosystem:/ { npm = ($NF == "npm") }
  npm && /^ *directory:/ { print $NF }
' "$dependabot")
# Working directories of the steps whose run line is an npm audit on the public registry only.
audited=$(awk '
  /^ *(- )?run:/ { audit = /npm audit/ && /--registry=https:\/\/registry\.npmjs\.org\// && /--userconfig/ && /--globalconfig/ }
  audit && /^ *working-directory:/ { print $NF }
' "$audit")

lockfiles=$(git -C "$root" ls-files -- '*package-lock.json')
[ -n "$lockfiles" ] || fail "found no tracked package-lock.json"
for lock in $lockfiles; do
  dir=$(dirname "$lock")
  grep -qxF "/$dir" <<<"$watched" || fail "$lock has no npm entry with directory /$dir in .github/dependabot.yml"
  grep -qxF "$dir" <<<"$audited" || fail "$lock has no npm audit step with working-directory $dir in .github/workflows/audit.yml"
done
exit "$failed"
