#!/usr/bin/env bash
# Packages the committed board viewer bundle (crates/stigmer-api/assets/viewer, ADR 0019) as
# stigmer-viewer-<version>.zip, with its SHA-256 in stigmer-viewer-<version>.zip.sha256, for a
# native wrapper or anyone who wants the page's files without building them. The version is the
# workspace version in Cargo.toml.
#
#   scripts/ci/package-viewer.sh [OUT_DIR]     (default: target/viewer-package)
#
# The archive is reproducible: the same committed files give the same bytes on every run. Entries
# are added in sorted order from a staging copy with fixed permissions and a fixed timestamp, in
# UTC, without extra attributes (zip -X) or directory entries (zip -D), and stored uncompressed
# (zip -0) so the bytes do not depend on the compression library of the machine.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-"$root/target/viewer-package"}
assets="$root/crates/stigmer-api/assets/viewer"
files=(app.css app.js index.html)

version=$(awk '/^\[workspace\.package\]/ { in_pkg = 1; next } /^\[/ { in_pkg = 0 } in_pkg && $1 == "version" { gsub(/"/, "", $3); print $3; exit }' "$root/Cargo.toml")
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$ ]]; then
  echo "package-viewer: no workspace version found in Cargo.toml" >&2
  exit 1
fi
for f in "${files[@]}"; do
  if [[ ! -f "$assets/$f" ]]; then
    echo "package-viewer: $assets/$f is missing; run npm run build in web/viewer" >&2
    exit 1
  fi
done

name="stigmer-viewer-$version.zip"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

for f in "${files[@]}"; do
  cp "$assets/$f" "$stage/$f"
done
printf 'Stigmer board viewer %s: the files stigmerd serves at / (index.html, and app.js and app.css under /viewer/), built from web/viewer in https://github.com/tsakman23/stigmer. Licensed under Apache-2.0.\n' "$version" >"$stage/README.txt"

entries=(README.txt "${files[@]}")
for f in "${entries[@]}"; do
  chmod 0644 "$stage/$f"
  TZ=UTC touch -t 198001010000.00 "$stage/$f"
done
sorted=()
while IFS= read -r f; do sorted+=("$f"); done < <(printf '%s\n' "${entries[@]}" | LC_ALL=C sort)

mkdir -p "$out"
rm -f "$out/$name" "$out/$name.sha256"
(cd "$stage" && TZ=UTC zip -q -X -D -0 "$stage/$name" "${sorted[@]}")
mv "$stage/$name" "$out/$name"

if command -v sha256sum >/dev/null 2>&1; then
  (cd "$out" && sha256sum "$name" >"$name.sha256")
else
  (cd "$out" && shasum -a 256 "$name" >"$name.sha256")
fi
echo "$out/$name"
