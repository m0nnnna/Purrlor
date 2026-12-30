# Built from crates/: docker build -f deploy/Dockerfile .
FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev clang nodejs && rustup target add wasm32-unknown-unknown
WORKDIR /src
COPY . .
# How much of the machine the build may take, as `cargo -j`.
ARG JOBS=default
ENV CARGO_BUILD_JOBS=$JOBS
# The web app is put together by the version of wasm-bindgen that it was written against.
RUN cargo install --locked --root /tools wasm-bindgen-cli --version "$(grep -A1 'name = "wasm-bindgen"' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')"
RUN PATH="/tools/bin:$PATH" node dev/web.mjs /web
RUN cargo build --release --locked -p purrlor-server

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3t64 && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 999 --user-group purrlor && install -d -o purrlor /data /media /recordings
COPY --from=build /src/target/release/purrlor-server /usr/local/bin/
COPY --from=build /web /usr/share/purrlor/web
USER purrlor
ENV PURRLOR_LISTEN=0.0.0.0:8080 PURRLOR_SECRET_FILE=/data/secret.key PURRLOR_WEB=/usr/share/purrlor/web PURRLOR_MEDIA=/media PURRLOR_STREAMS_FOLDER=/recordings
VOLUME /data /media /recordings
EXPOSE 8080
CMD ["purrlor-server"]
