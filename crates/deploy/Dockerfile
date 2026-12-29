# Built from crates/: docker build -f deploy/Dockerfile .
FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p purrlor-server

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends libssl3t64 && rm -rf /var/lib/apt/lists/* \
    && useradd --system purrlor && install -d -o purrlor /data
COPY --from=build /src/target/release/purrlor-server /usr/local/bin/
USER purrlor
ENV PURRLOR_LISTEN=0.0.0.0:8080 PURRLOR_SECRET_FILE=/data/secret.key
VOLUME /data
EXPOSE 8080
CMD ["purrlor-server"]
