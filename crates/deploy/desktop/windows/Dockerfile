# The Windows app is built on Linux, with MinGW, and packed with NSIS.
FROM rust:1-slim-trixie
RUN rustup target add x86_64-pc-windows-gnu \
    && apt-get update && apt-get install -y --no-install-recommends ca-certificates gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64 binutils-mingw-w64-x86-64 nsis \
    && rm -rf /var/lib/apt/lists/*
