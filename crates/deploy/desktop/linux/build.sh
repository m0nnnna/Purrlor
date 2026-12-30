#!/usr/bin/env bash
# Runs in the image of Dockerfile: compiles. pack.sh makes the packages of it.
set -euo pipefail

cargo build --manifest-path /src/Cargo.toml --release --locked -p purrlor-app --features desktop
