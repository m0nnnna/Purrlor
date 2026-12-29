# Built from crates/: docker build -f deploy/Dockerfile .
FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev clang nodejs && rustup target add wasm32-unknown-unknown
WORKDIR /src
COPY . .
# The web app is put together by the version of wasm-bindgen that it was written against.
RUN cargo install --locked --root /tools wasm-bindgen-cli --version "$(grep -A1 'name = "wasm-bindgen"' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')"
RUN PATH="/tools/bin:$PATH" node dev/web.mjs /web
RUN cargo build --release --locked -p purrlor-server

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends libssl3t64 && rm -rf /var/lib/apt/lists/* \
    && useradd --system purrlor && install -d -o purrlor /data
COPY --from=build /src/target/release/purrlor-server /usr/local/bin/
COPY --from=build /web /usr/share/purrlor/web
USER purrlor
ENV PURRLOR_LISTEN=0.0.0.0:8080 PURRLOR_SECRET_FILE=/data/secret.key PURRLOR_WEB=/usr/share/purrlor/web
VOLUME /data
EXPOSE 8080
CMD ["purrlor-server"]
