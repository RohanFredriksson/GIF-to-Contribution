#!/usr/bin/env bash
# Build the web page into web/dist: the engine compiled to WebAssembly, its
# JavaScript bindings, the page itself and an example clip.
# Needs: rustup target add wasm32-unknown-unknown, and the wasm-bindgen CLI
# at the version pinned in web/Cargo.toml.
set -euo pipefail
cd "$(dirname "$0")"

want=$(sed -n 's/^wasm-bindgen = "=\(.*\)"/\1/p' Cargo.toml)
have=$(wasm-bindgen --version | awk '{print $2}')
if [ "$want" != "$have" ]; then
  echo "wasm-bindgen CLI is $have but web/Cargo.toml pins $want" >&2
  exit 1
fi

cargo build --release --locked --target wasm32-unknown-unknown
rm -rf dist
mkdir -p dist
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir dist/pkg \
  target/wasm32-unknown-unknown/release/gif_to_contribution_web.wasm
cp www/* dist/
cp ../tests/fixtures/spiral.gif dist/example.gif
echo "Built web/dist ($(du -sh dist | cut -f1))"
