#!/usr/bin/env bash
# Runs in the image of Dockerfile: Purrlor-Setup.exe.
set -euo pipefail

here=/src/deploy/desktop
version=$(sed -n 's/^version = "\(.*\)"/\1/p' /src/app/Cargo.toml | head -1)
target=x86_64-pc-windows-gnu
cargo build --manifest-path /src/Cargo.toml --release --locked -p purrlor-app --features desktop --target $target

work=$(mktemp -d)
app=$work/app
mkdir -p "$app"
cp "$CARGO_TARGET_DIR/$target/release/purrlor-app.exe" "$app/Purrlor.exe"
x86_64-w64-mingw32-strip "$app/Purrlor.exe"
# The newest, should an older build of the kit still lie about.
loader=$(find "$CARGO_TARGET_DIR/$target/release/build" -path '*webview2-com-sys*/out/x64/WebView2Loader.dll' -printf '%T@ %p\n' | sort -rn | head -1 | cut -d' ' -f2-)
cp "$loader" "$app/"
makensis -V2 -DAPPVERSION="$version" -DSOURCE="$app" -DICON="$here/icons/purrlor.ico" -DOUTFILE=/out/Purrlor-Setup.exe "$here/windows/Purrlor.nsi"
rm -rf "$work"
