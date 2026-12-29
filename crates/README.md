# The Rust rebuild

For now only the proofs from milestone 0 (task R2): the same chat screen in Dioxus and in Slint, with
made-up data (`proof-data`) and a call through LiveKit's Rust SDK (`proof-voice`). They decide the
screen toolkit and are then deleted.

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
