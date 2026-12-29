# The Rust rebuild

| Folder | What it is |
|---|---|
| `protocol` | What apps and servers say to each other, as types. [docs/protocol.md](../docs/protocol.md) explains it |
| `server` | `purrlor-server`: accounts, Spaces and their logs, files, link embeds, search, mentions and notifications (with Web Push), on PostgreSQL |
| `core` | `purrlor-core`: the app's own database, catching up, and the queue of unsent messages |
| `app` | `purrlor-app`: the screens, in Dioxus, for the browser and the desktop. `app/web` is what only a page can do |
| `deploy` | An image and a compose file for a test server, web app included |
| `dev` | The tests' database, the web build, and the tests in a real browser |

## Checks

```bash
docker compose -f dev/compose.yml up -d --wait
cargo clippy --all-targets -- -D warnings
cargo test
cargo clippy -p purrlor-app --features web --target wasm32-unknown-unknown -- -D warnings
cargo build -p purrlor-server
cargo build -p purrlor-server --features test-sites --example test-server
node dev/web.mjs
node dev/passkeys.mjs
node dev/screens.mjs
```

`cargo test` includes `core/tests/network.rs`, which cuts the network 1,000 times and takes about 40 seconds,
and `core/tests/roles.rs`, which changes roles and channels at random and takes about 20. Who may do what is
decided by `protocol/src/can.rs` alone, and `server/tests/roles.rs` tries to get around it.
The last two need `npm ci` in `apps/web`, for Playwright. `dev/screens.mjs` plays fourteen stories with the real
screens (one of them needs Playwright's whole Chromium, since the headless shell shows no notifications); give it one's name to run only that, and `SHOTS=folder` for pictures. `dev/speed.mjs` measures the app
against the plan's targets: run it on the full build, with nothing else going on.

Link previews and push are tested against servers of the tests' own, so no real site or push service is ever contacted. Only a server built with the feature `test-sites`
(`server/examples/test-server.rs`) can be told to reach one; no setting of the real server can.

To run a server by hand, with the same database:

```bash
DATABASE_URL=postgres://postgres:purrlor@127.0.0.1:55432/postgres PURRLOR_DOMAIN=localhost \
  PURRLOR_ORIGIN=http://localhost:8080 PURRLOR_SIGN_UP=on PURRLOR_SECRET_FILE=target/dev.key \
  PURRLOR_WEB=target/web PURRLOR_MEDIA=target/dev-media cargo run -p purrlor-server
```

## Push and its key

The server sends Web Push itself (`server/src/push.rs`), so there is no gateway to run. The VAPID key that browsers
and UnifiedPush subscriptions are tied to is **derived from the server's secret** (`PURRLOR_SECRET_FILE`) with HKDF
under its own label, rather than kept in a second file: there is one thing to back up, a restored server keeps its
subscriptions, and the key can't get lost apart from the rest. Changing the secret changes the key, and apps make
new subscriptions when they next start. The server's own origin is the VAPID subject.

`server/src/notify.rs` decides who is told of a message, apart from sending it, and holds what waits to be pushed.
`server/src/guard.rs` is what keeps both link previews and push away from addresses that aren't public.

## The app

**Web:** `node dev/web.mjs` puts it in `target/web`, and the server gives it out when `PURRLOR_WEB` says where it
is. `--quick` builds sooner and larger. It needs clang, and the `wasm-bindgen`
program in the version `Cargo.lock` has.

**Desktop:** `cargo run --release -p purrlor-app --features desktop`. Linux needs the WebKitGTK 4.1, libsoup 3 and
libxdo development packages, and GStreamer's libav plugin (`gstreamer1.0-libav`) to play MP4 videos. It signs in through the system's browser, and keeps its files in
`~/.local/share/purrlor` (`PURRLOR_DATA` changes that). For Windows, add `--target x86_64-pc-windows-gnu` and
put the `WebView2Loader.dll` from `target/` beside the program.

How it hangs together:

- Screens read the core's store and never wait for the network. `app/src/state.rs` is what they all reach.
- What only a page can do is in `app/web/page.js`: holding the message list still, windows, passkeys and the
  saved copy, and taking and sending files. `app/src/page.rs` calls it. The page allows no `eval`, so on the web it goes through wasm-bindgen.
- **The message list** draws 14 messages, then adds 4 at a time while an end is near, and keeps 160 at most.
  Engines without scroll anchoring (WebKit: Linux, iPhone) have `page.js` hold it still. `?ownanchor` in the
  address does the same in Chromium, for tests.
- **The saved copy:** in a browser the database is in memory, and the 32 KB pieces of it that changed go to
  IndexedDB in one step. One tab does that. The others start from the copy, and warn before they are closed with
  something unsent. When the first tab goes, the next one takes over.
- A field's own text counts while someone types. Don't bind `value` to a signal: in the desktop app an answer to
  one letter can come after the next letter.
- What a component spawns ends with it, so close a window last.
- **Notifications:** `app/src/notify.rs` says how the app is used and shows what the server sends; `system.rs` is
  what differs: in a browser `page.js` and the service worker `app/web/sw.js` (which does nothing else, and caches
  nothing), and in the desktop app `desktop.rs` (the freedesktop service over D-Bus, or Windows toasts). On Windows
  a notification can be clicked but not taken away again.

The proofs that decided for Dioxus (the same screen in Dioxus and Slint, a call through LiveKit's Rust SDK with
its picture passed to the Linux web view, and the Android build) are in the history: `git show a6b665d`.
