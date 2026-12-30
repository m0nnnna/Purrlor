#!/usr/bin/env bash
# Builds the Android app: the Rust library for each processor with the NDK, then the package with Gradle.
#
#   build.sh [debug|release] [arm64-v8a|x86_64 ...]
#
# Needs ANDROID_HOME, ANDROID_NDK_HOME, a JDK (JAVA_HOME) and Gradle (`gradle` on the PATH, or GRADLE).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
crates=$(cd "$here/../.." && pwd)
kind=${1:-debug}
shift || true
abis=("$@")
if [ ${#abis[@]} -eq 0 ]; then abis=(arm64-v8a x86_64); fi
case "$kind" in debug | release) ;; *) echo "debug or release, not $kind" >&2; exit 2 ;; esac

ndk=${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}
tools=$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin
target=${CARGO_TARGET_DIR:-$crates/target}
# What is set up for a build for this computer has no place in one for a phone.
unset RUSTFLAGS LIBRARY_PATH PKG_CONFIG_PATH
export ANDROID_NDK_ROOT=$ndk ANDROID_NDK_HOME=$ndk

# The web view's Kotlin (wry) goes with the library, so it is written by the same build.
kotlin=$here/app/src/main/java/dev/dioxus/main
export WRY_ANDROID_PACKAGE=dev.dioxus.main WRY_ANDROID_LIBRARY=main WRY_ANDROID_KOTLIN_FILES_OUT_DIR=$kotlin

# Only what is asked for goes into the package.
rm -rf "$here/app/src/main/jniLibs"
for abi in "${abis[@]}"; do
    case "$abi" in
        arm64-v8a) triple=aarch64-linux-android ;;
        x86_64) triple=x86_64-linux-android ;;
        *) echo "arm64-v8a or x86_64, not $abi" >&2; exit 2 ;;
    esac
    upper=$(echo "$triple" | tr 'a-z-' 'A-Z_')
    under=${triple//-/_}
    export "CARGO_TARGET_${upper}_LINKER=$tools/${triple}24-clang"
    export "CC_${under}=$tools/${triple}24-clang" "CXX_${under}=$tools/${triple}24-clang++" "AR_${under}=$tools/llvm-ar"
    release=()
    profile=debug
    if [ "$kind" = release ]; then release=(--release); profile=release; fi
    # The program as a library that the activity loads: what Dioxus's own tool passes to the linker. 16 KB pages
    # are what new phones use.
    (cd "$crates" && cargo rustc -p purrlor-app --bin purrlor-app --target "$triple" --no-default-features --features android "${release[@]}" -- \
        -Clink-arg=-shared -Clink-arg=-landroid -Clink-arg=-llog -Clink-arg=-lOpenSLES -Clink-arg=-Wl,--export-dynamic -Clink-arg=-Wl,-z,max-page-size=16384)
    mkdir -p "$here/app/src/main/jniLibs/$abi"
    "$tools/llvm-strip" --strip-unneeded -o "$here/app/src/main/jniLibs/$abi/libmain.so" "$target/$triple/$profile/purrlor-app"
done

gradle=${GRADLE:-gradle}
if [ "$kind" = release ]; then
    "$gradle" -p "$here" :app:assembleRelease :app:bundleRelease
else
    "$gradle" -p "$here" :app:assembleDebug :distributor:assembleDebug
fi
