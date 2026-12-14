#!/bin/sh
# Install gif-to-contribution from the latest GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/RohanFredriksson/GIF-to-Contribution/master/install.sh | sh
#
# Environment variables:
#   G2C_VERSION      release tag to install, e.g. v2.0.0 (default: latest)
#   G2C_INSTALL_DIR  where to put the binary (default: ~/.local/bin)
set -eu

repo="RohanFredriksson/GIF-to-Contribution"
bin="gif-to-contribution"
version="${G2C_VERSION:-latest}"
install_dir="${G2C_INSTALL_DIR:-$HOME/.local/bin}"
# For testing against a local copy of the release files.
base_url="${G2C_BASE_URL:-}"

say() { printf '%s\n' "$*" >&2; }
fail() { say "error: $*"; exit 1; }

case "$(uname -s)" in
  Linux) os="unknown-linux-musl" ;;
  Darwin) os="apple-darwin" ;;
  MINGW* | MSYS* | CYGWIN*) fail "on Windows, run install.ps1 in PowerShell instead (see the README)" ;;
  *) fail "unsupported OS '$(uname -s)'; build from source with: cargo install --git https://github.com/$repo" ;;
esac

case "$(uname -m)" in
  x86_64 | amd64) arch="x86_64" ;;
  arm64 | aarch64) arch="aarch64" ;;
  *) fail "unsupported CPU '$(uname -m)'; build from source with: cargo install --git https://github.com/$repo" ;;
esac

# An x86_64 shell on Apple Silicon (Rosetta) should still get the native build.
if [ "$os" = "apple-darwin" ] && [ "$arch" = "x86_64" ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = "1" ]; then
  arch="aarch64"
fi

target="$arch-$os"
archive="$bin-$target.tar.gz"
if [ -z "$base_url" ]; then
  if [ "$version" = "latest" ]; then
    base_url="https://github.com/$repo/releases/latest/download"
  else
    base_url="https://github.com/$repo/releases/download/$version"
  fi
fi

download() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -q "$1" -O "$2"
  else
    fail "curl or wget is needed to download"
  fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

say "Downloading $archive ($version)..."
download "$base_url/$archive" "$tmp/$archive" || fail "download failed: $base_url/$archive"

if download "$base_url/$archive.sha256" "$tmp/$archive.sha256" 2>/dev/null; then
  expected="$(cut -d ' ' -f 1 < "$tmp/$archive.sha256")"
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$tmp/$archive" | cut -d ' ' -f 1)"
  else
    actual="$(shasum -a 256 "$tmp/$archive" | cut -d ' ' -f 1)"
  fi
  [ "$expected" = "$actual" ] || fail "checksum mismatch for $archive"
else
  say "warning: no checksum file found; skipping verification"
fi

tar -xzf "$tmp/$archive" -C "$tmp"
mkdir -p "$install_dir"
cp "$tmp/$bin-$target/$bin" "$install_dir/$bin"
chmod 755 "$install_dir/$bin"
# Downloaded with curl, so macOS does not quarantine it, but clear it just in case.
if [ "$os" = "apple-darwin" ]; then
  xattr -d com.apple.quarantine "$install_dir/$bin" 2>/dev/null || true
fi

say "Installed $("$install_dir/$bin" --version) to $install_dir/$bin"
case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) say "
$install_dir is not on your PATH. Add this line to your shell profile (~/.bashrc, ~/.zshrc, ...):
  export PATH=\"$install_dir:\$PATH\"" ;;
esac
say "
Also install ffmpeg to convert MP4 and other video files (GIF, PNG and WebP work without it)."
