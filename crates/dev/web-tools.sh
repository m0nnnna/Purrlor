#!/bin/sh
# Installs what dev/web.mjs puts the web app together with, in the versions of the libraries it goes with:
#   sh dev/web-tools.sh [Cargo.lock] [more for `cargo install`]
set -eu
lock=${1:-$(dirname "$0")/../Cargo.lock}
[ $# -eq 0 ] || shift
version() { grep -A1 "^name = \"$1\"$" "$lock" | sed -n 's/^version = "\(.*\)"/\1/p'; }
cargo install --locked "$@" wasm-bindgen-cli --version "$(version wasm-bindgen)"
cargo install --locked "$@" wasm-split-cli --version "$(version wasm-splitter)"
