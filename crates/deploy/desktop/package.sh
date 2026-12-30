#!/usr/bin/env bash
# Builds the desktop app's packages in Docker: package.sh [linux|windows|all]. They land in $OUT
# (crates/target/desktop-dist). What is built is kept in $CACHE (crates/target/desktop-cache) for the next time.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
crates=$(cd "$here/../.." && pwd)
out=${OUT:-$crates/target/desktop-dist}
cache=${CACHE:-$crates/target/desktop-cache}
what=${1:-all}

build() {
  local system=$1
  docker build -t "purrlor-desktop-$system" -f "$here/$system/Dockerfile" "$here/$system"
  mkdir -p "$out" "$cache/cargo" "$cache/$system"
  # A libwebrtc that is here already saves downloading it again.
  local webrtc=()
  if [ "$system" = linux ] && [ -n "${LK_CUSTOM_WEBRTC:-}" ]; then
    webrtc=(-v "$LK_CUSTOM_WEBRTC:/webrtc:ro" -e LK_CUSTOM_WEBRTC=/webrtc)
  fi
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/build -e PURRLOR_MAINTAINER "${webrtc[@]}" \
    -v "$crates:/src:ro" -v "$cache/cargo:/cargo" -v "$cache/$system:/build" -v "$out:/out" \
    "purrlor-desktop-$system" bash "/src/deploy/desktop/$system/build.sh"
  if [ "$system" = linux ]; then
    docker build --target system -t purrlor-desktop-system -f "$here/linux/Dockerfile" "$here/linux"
    docker run --rm --user "$(id -u):$(id -g)" -e CARGO_TARGET_DIR=/build -e PURRLOR_MAINTAINER \
      -v "$crates:/src:ro" -v "$cache/$system:/build:ro" -v "$out:/out" purrlor-desktop-system bash /src/deploy/desktop/linux/pack.sh
  fi
}

case $what in
  linux | windows) build "$what" ;;
  all) build linux && build windows ;;
  *) echo "usage: $0 [linux|windows|all]" >&2; exit 2 ;;
esac
ls -l "$out"
