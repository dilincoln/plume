#!/usr/bin/env bash
# Build Plume's browser client: the same program compiled for the browser, which the desktop
# app serves from Settings › Web (see src/client.rs and src/backend.rs).
#
#   ./build-web.sh
#
# Writes web-dist/plume.js and web-dist/plume_bg.wasm.gz. The desktop build picks them up
# (build.rs), so run this first and then build Plume; ./build-and-install.sh does both.
#
# Needs: rustup target wasm32-unknown-unknown, and wasm-bindgen-cli of the same version as the
# wasm-bindgen crate in Cargo.lock. The script says how to get whatever is missing and installs
# nothing by itself. wasm-opt is used when it is installed (a smaller download).
#
# Nothing here deletes files: every output is written over in place.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

step() { printf '\n\033[1;35m==> %s\033[0m\n' "$*"; }
fail() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

WANT="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/[^0-9.]/, ""); print; exit }' Cargo.lock)"
[[ -n "$WANT" ]] || fail "couldn't read wasm-bindgen's version from Cargo.lock"

rustup target list --installed 2>/dev/null | grep -qx wasm32-unknown-unknown \
  || fail "the browser target is missing: rustup target add wasm32-unknown-unknown"
command -v wasm-bindgen >/dev/null \
  || fail "wasm-bindgen is missing: cargo install wasm-bindgen-cli --version $WANT --locked"
HAVE="$(wasm-bindgen --version | awk '{print $2}')"
[[ "$HAVE" == "$WANT" ]] \
  || fail "wasm-bindgen is $HAVE but Cargo.lock uses $WANT: cargo install wasm-bindgen-cli --version $WANT --locked"

step "Browser client: cargo build --profile web --target wasm32-unknown-unknown"
cargo build --profile web --target wasm32-unknown-unknown

step "Browser client: wasm-bindgen"
mkdir -p web-dist
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
  --out-dir web-dist --out-name plume \
  target/wasm32-unknown-unknown/web/plume.wasm

if command -v wasm-opt >/dev/null; then
  step "Browser client: wasm-opt"
  wasm-opt -Os web-dist/plume_bg.wasm -o web-dist/plume_bg.wasm
fi

step "Browser client: gzip"
gzip -9 -c web-dist/plume_bg.wasm > web-dist/plume_bg.wasm.gz

printf '\n  %s\n  %s\n' "$(du -h web-dist/plume.js | awk '{print $1 "  " $2}')" "$(du -h web-dist/plume_bg.wasm.gz | awk '{print $1 "  " $2}')"
