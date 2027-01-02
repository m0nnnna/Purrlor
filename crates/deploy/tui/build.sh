#!/bin/sh
# Builds the terminal app for this machine's kind of processor, as one file that runs on any Linux.
# It needs Docker: deploy/tui/build.sh [where to put it]
set -eu
crates=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-$crates/target/tui}
mkdir -p "$out"
out=$(cd "$out" && pwd)
case $(uname -m) in x86_64) arch=amd64 ;; aarch64 | arm64) arch=arm64 ;; *) arch=$(uname -m) ;; esac
# Alpine's Rust makes programs that need nothing of the system they run on.
docker run --rm -v "$crates:/src:ro" -v "$out:/out" -w /src -e OWNER="$(id -u):$(id -g)" -e NAME="purrlor-tui-linux-$arch" \
  ${JOBS:+-e CARGO_BUILD_JOBS="$JOBS"} rust:1-alpine sh -euc '
  apk add --quiet --no-progress build-base cmake perl linux-headers
  cargo build --release --locked -p purrlor-tui --target-dir /tmp/target
  strip -o "/out/$NAME" /tmp/target/release/purrlor-tui
  chown "$OWNER" "/out/$NAME"
'
"$out/purrlor-tui-linux-$arch" --version
