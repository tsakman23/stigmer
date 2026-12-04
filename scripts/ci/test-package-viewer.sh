#!/usr/bin/env bash
# Checks scripts/ci/package-viewer.sh: two runs give identical bytes even when the staged files'
# times and the umask differ; the archive holds exactly README.txt and the committed bundle, in
# sorted order, each byte for byte; and the checksum file verifies.
set -euo pipefail

for tool in zip unzip cmp; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "test-package-viewer: $tool is not installed; it is needed to build and inspect the archive" >&2
    exit 1
  }
done
if ! command -v sha256sum >/dev/null 2>&1 && ! command -v shasum >/dev/null 2>&1; then
  echo "test-package-viewer: neither sha256sum nor shasum is installed; one is needed to check the checksum" >&2
  exit 1
fi

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() {
  echo "test-package-viewer: $*" >&2
  exit 1
}

first=$("$root/scripts/ci/package-viewer.sh" "$work/a")
# A second run a moment later, with another umask: neither may change the bytes.
second=$(umask 0077 && "$root/scripts/ci/package-viewer.sh" "$work/b")
cmp "$first" "$second" || fail "two runs gave different archives"
cmp "$first.sha256" "$second.sha256" || fail "two runs gave different checksums"

(cd "$work/a" && if command -v sha256sum >/dev/null 2>&1; then sha256sum -c --quiet "$(basename "$first").sha256"; else shasum -a 256 -c --quiet "$(basename "$first").sha256"; fi) ||
  fail "the checksum file does not verify"

listed=$(unzip -Z1 "$first")
expected=$(printf '%s\n' README.txt app.css app.js index.html)
[[ "$listed" == "$expected" ]] || fail "unexpected entries: $listed"
for f in app.css app.js index.html; do
  unzip -p "$first" "$f" | cmp - "$root/crates/stigmer-api/assets/viewer/$f" || fail "$f differs from the committed file"
done
# What makes the bytes repeatable, checked directly rather than hoping time passes between runs:
# every entry has the fixed time, mode 0644, no extra field and no compression.
details=$(unzip -Zv "$first")
[[ $(grep -c 'file last modified on (DOS date/time): *1980 Jan 1 00:00:00' <<<"$details") == 4 ]] || fail "an entry lacks the fixed timestamp"
[[ $(grep -c 'length of extra field: *0 bytes' <<<"$details") == 4 ]] || fail "an entry has an extra field"
[[ $(grep -c 'compression method: *none (stored)' <<<"$details") == 4 ]] || fail "an entry is compressed"
[[ $(grep -c 'Unix file attributes (100644 octal): *-rw-r--r--' <<<"$details") == 4 ]] || fail "an entry's mode is not 0644"
case "$(basename "$first")" in
  stigmer-viewer-[0-9]*.zip) ;;
  *) fail "unexpected archive name $(basename "$first")" ;;
esac
echo "package-viewer: reproducible, $(basename "$first") holds the committed bundle"
