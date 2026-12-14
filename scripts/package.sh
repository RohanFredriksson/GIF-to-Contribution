#!/usr/bin/env bash
# Package a release build into dist/: an archive holding the binary, README
# and LICENSE in a gif-to-contribution-<target>/ folder, plus a .sha256 file.
#
# Usage: scripts/package.sh <target>    (after cargo build --release --target <target>)
set -euo pipefail

target="$1"
name="gif-to-contribution"
root="$(cd "$(dirname "$0")/.." && pwd)"
dist="$root/dist"
stage="$name-$target"

case "$target" in
  *windows*) exe="$name.exe" ;;
  *) exe="$name" ;;
esac

rm -rf "${dist:?}/$stage"
mkdir -p "$dist/$stage"
cp "$root/target/$target/release/$exe" "$root/README.md" "$root/LICENSE" "$dist/$stage/"

cd "$dist"
case "$target" in
  *windows*)
    archive="$stage.zip"
    rm -f "$archive"
    if command -v 7z >/dev/null; then 7z a -bd -tzip "$archive" "$stage" >/dev/null; else zip -qr "$archive" "$stage"; fi
    ;;
  *)
    archive="$stage.tar.gz"
    tar -czf "$archive" "$stage"
    ;;
esac
rm -rf "$stage"

if command -v sha256sum >/dev/null; then
  sha256sum "$archive" > "$archive.sha256"
else
  shasum -a 256 "$archive" > "$archive.sha256"
fi
echo "$dist/$archive"
