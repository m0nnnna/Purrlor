# The Rust rebuild

| Folder | What it is |
|---|---|
| `protocol` | What apps and servers say to each other, as types. [docs/protocol.md](../docs/protocol.md) explains it |
| `server` | `purrlor-server`: accounts, Spaces and their logs, on PostgreSQL |
| `core` | `purrlor-core`: the app's own database, catching up, and the queue of unsent messages |
| `deploy` | An image and a compose file for a test server |
| `dev` | The tests' database, and the passkey test |
| `proof-*` | The screen proofs from milestone 0 |

## Checks

```bash
docker compose -f dev/compose.yml up -d --wait
cargo clippy --all-targets -- -D warnings
cargo test
cargo check -p purrlor-core --target wasm32-unknown-unknown
node dev/passkeys.mjs
```

`cargo test` includes `core/tests/network.rs`, which cuts the network 1,000 times and takes about 40 seconds,
and `core/tests/roles.rs`, which changes roles and channels at random and takes about 20. Who may do what is
decided by `protocol/src/can.rs` alone, and `server/tests/roles.rs` tries to get around it.
The passkey test needs `npm ci` in `apps/web`, for Playwright.

To run a server by hand, with the same database:

```bash
DATABASE_URL=postgres://postgres:purrlor@127.0.0.1:55432/postgres PURRLOR_DOMAIN=localhost \
  PURRLOR_ORIGIN=http://localhost:8080 PURRLOR_SIGN_UP=on PURRLOR_SECRET_FILE=target/dev.key cargo run -p purrlor-server
```

## The proofs

The same chat screen in Dioxus and in Slint, with made-up data (`proof-data`) and a call through LiveKit's Rust
SDK (`proof-voice`). They decided the screen toolkit (Dioxus) and go once the real screens exist (R8).

```bash
cargo run --release -p proof-dioxus --features call
cargo run --release -p proof-slint
```

`PROOF_BENCH=1` scrolls and switches channels by itself, then prints frame times. `PROOF_CALL=1` runs
a ten-second call with a made-up picture and tone against the end-to-end tests' LiveKit
(`npm run e2e:homeserver` in `apps/web`). Linux needs the WebKitGTK 4.1, libsoup 3 and libxdo
development packages for the Dioxus one.

`mobile` is the Android build, and `x86_64-pc-windows-gnu` a Windows one. Both run the test as soon as they
open and show the result on the screen:

```bash
dx build --platform android --release --target aarch64-linux-android --features mobile
cargo build --release --target x86_64-pc-windows-gnu -p proof-dioxus --features desktop
```

The first needs `dioxus-cli` 0.7.10, a JDK, and the Android SDK (platform 36) with NDK 28.2, found through
`JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME`. The Windows program needs the `WebView2Loader.dll` that the
build leaves in `target/` beside it.
