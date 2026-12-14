#!/usr/bin/env bash
# Put gif-to-contribution (and ffmpeg, if the input needs it) on PATH.
# Called by action.yml with inputs passed in environment variables.
set -euo pipefail

version="${G2C_VERSION_INPUT:-}"
if [ -z "$version" ]; then
  # Using the action at a release tag (@v2.0.0) gets the binary of that release.
  if [[ "${ACTION_REF:-}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    version="$ACTION_REF"
  else
    version="latest"
  fi
fi

root="$RUNNER_TEMP/gif-to-contribution"
bin_dir="$root/bin"
if [ "$version" = "source" ]; then
  echo "Building gif-to-contribution from source..."
  cargo install --locked --quiet --path "$ACTION_PATH" --root "$root"
elif [ "$RUNNER_OS" = "Windows" ]; then
  if ! G2C_VERSION="$version" G2C_INSTALL_DIR="$bin_dir" pwsh -NoProfile -File "$ACTION_PATH/install.ps1"; then
    echo "::error::Could not download gif-to-contribution $version. Check that the release exists, or set 'version: source' to build it."
    exit 1
  fi
else
  if ! G2C_VERSION="$version" G2C_INSTALL_DIR="$bin_dir" sh "$ACTION_PATH/install.sh"; then
    echo "::error::Could not download gif-to-contribution $version. Check that the release exists, or set 'version: source' to build it."
    exit 1
  fi
fi
echo "$bin_dir" >> "$GITHUB_PATH"

# GIF, PNG, WebP and JPEG are decoded without ffmpeg; anything else needs it.
lower="$(printf '%s' "$INPUT_FILE" | tr '[:upper:]' '[:lower:]')"
case "$lower" in
  *.gif | *.png | *.apng | *.webp | *.jpg | *.jpeg) exit 0 ;;
esac
if command -v ffmpeg >/dev/null 2>&1; then
  exit 0
fi
echo "Installing ffmpeg to decode $INPUT_FILE..."
case "$RUNNER_OS" in
  Linux) sudo apt-get update -qq && sudo apt-get install -y -qq ffmpeg >/dev/null ;;
  macOS) brew install --quiet ffmpeg ;;
  Windows) choco install ffmpeg -y --no-progress >/dev/null ;;
esac
