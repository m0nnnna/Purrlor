# The packages are for Ubuntu 22.04 and everything newer, Debian 12 included, so the program is built against
# 22.04's libraries. LiveKit's libwebrtc needs clang 21, which 22.04 doesn't have: the compiler runs on a newer
# Ubuntu, with 22.04 copied in as the system it builds for.
FROM rust:1-slim-bookworm AS rust

# Also where the packages are put together, so that dpkg names 22.04's libraries.
FROM ubuntu:22.04 AS system
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      libc6-dev libstdc++-11-dev libgcc-11-dev dpkg-dev binutils \
      libwebkit2gtk-4.1-dev libsoup-3.0-dev libgtk-3-dev libxdo-dev libssl-dev \
      libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
      libva-dev libdrm-dev libgbm-dev libx11-dev libxext-dev libxfixes-dev libxdamage-dev libxrandr-dev libxcomposite-dev \
    && rm -rf /var/lib/apt/lists/*

FROM ubuntu:26.04 AS build
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates clang-21 binutils make pkgconf \
    && rm -rf /var/lib/apt/lists/*
COPY --from=system /usr /sysroot/usr
# Its links to whole paths must lead into it, not into the system around it.
RUN ln -s usr/lib /sysroot/lib && ln -s usr/lib64 /sysroot/lib64 && ln -s usr/bin /sysroot/bin \
    && find /sysroot/usr -type l -lname '/*' -exec sh -c 'for link; do ln -sfn "/sysroot$(readlink "$link")" "$link"; done' sh {} + \
    && printf '#!/bin/sh\nexec clang-21 --sysroot=/sysroot "$@"\n' > /usr/local/bin/cc-old \
    && printf '#!/bin/sh\nexec clang++-21 --sysroot=/sysroot "$@"\n' > /usr/local/bin/c++-old \
    && chmod +x /usr/local/bin/cc-old /usr/local/bin/c++-old
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=rust /usr/local/rustup /usr/local/rustup
ENV PATH=/usr/local/cargo/bin:$PATH RUSTUP_HOME=/usr/local/rustup \
    CC=cc-old CXX=c++-old CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=cc-old \
    PKG_CONFIG_SYSROOT_DIR=/sysroot PKG_CONFIG_LIBDIR=/sysroot/usr/lib/x86_64-linux-gnu/pkgconfig:/sysroot/usr/share/pkgconfig
