# The Rust rebuild

| Folder | What it is |
|---|---|
| `protocol` | What apps and servers say to each other, as types. [docs/protocol.md](../docs/protocol.md) explains it |
| `server` | `purrlor-server`: accounts, Spaces and their logs, files, link embeds, search, posts with their feeds and profiles, videos and stories, mentions and notifications (with Web Push), who may be in which call, DMs it can't read, live streams with their replays and chats, and what it shares with other servers, on PostgreSQL. LiveKit carries the calls and MediaMTX the streams |
| `core` | `purrlor-core`: the app's own database, catching up, the queue of unsent messages, and the encryption of DMs |
| `app` | `purrlor-app`: the screens, in Dioxus, for the browser and the desktop. `app/web` is what only a page can do |
| `tui` | `purrlor-tui`: Purrlor in a terminal. See [its README](tui/README.md) |
| `deploy` | What runs a server: the image, `compose.yml`, the installer (`setup.sh`) and `purrlor`. See [docs/server.md](../docs/server.md). `old` is what the switch from today's Purrlor needs ([switching](../docs/switching.md)) |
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
node dev/calls.mjs
node dev/streams.mjs
node dev/live.mjs
node dev/peers.mjs
node dev/relays.mjs
node dev/import.mjs
node dev/switch.mjs           # needs `npm run build && npm run build:old` in apps/web
node dev/outages.mjs
node dev/mixed.mjs
```

`cargo test` includes `core/tests/network.rs`, which cuts the network 1,000 times and takes about 40 seconds,
and `core/tests/roles.rs`, which changes roles and channels at random and takes about 20. Who may do what is
decided by `protocol/src/can.rs` alone, and `server/tests/roles.rs` tries to get around it.
`dev/passkeys.mjs`, `screens`, `calls`, `streams`, `live`, `peers`, `import` and `switch` need `npm ci` in `apps/web`, for Playwright. `dev/screens.mjs` plays over seventy stories with the real
screens (one of them needs Playwright's whole Chromium, since the headless shell shows no notifications); give it one's name to run only that, and `SHOTS=folder` for pictures. `dev/speed.mjs` measures the app
against the plan's targets: run it on the full build, with nothing else going on.

The browser gets the program in two parts. What nobody needs in the first moment (windows, settings, server admin, the
sign-in and visitors' pages, a Space's calendar, news and reports, and what came from the old Purrlor) is reached through
`app/src/later.rs` only, and `dev/web.mjs` cuts it out into `later.wasm`, a fifth of the download, which is fetched a second
after the first screen is there. Anything that is also named elsewhere stays in the first part, so a new window or a page
that few begin with belongs in `later.rs`. The cut needs a program linked in one particular way; `dev/web.mjs` stops if it isn't.

Three more things keep it there. `App::look` runs again whenever anything at all changed, so nothing that is drawn many
times, such as a message or a post, may use it: `App::account` and `App::place` only look again when those changed. A plain
answer from the server changes nothing, so it wakes nobody but who asked. And the large enums of the protocol are read by
`protocol/src/tagged.rs`, since what serde makes for them was a tenth of the download. In `app.css`, no `:has()` near the
root that says something about what is deep inside it (`.shell:has(> .members) .rail …`): the browser then looks at all of it
again whenever a row is drawn, which cost up to 15 % of the frames when scrolling fast. An attribute does the same. And no `* + *`: with it the
whole list of messages is looked at again for each one that comes into it, which cost three times the time for styles. `:where(:not(:first-child))`
says the same. Nor does anything that moves all the time move a background: `transform` and `opacity` cost the page nothing.

`dev/calls.mjs` makes real calls between browsers with made-up cameras and microphones, through the LiveKit of
`dev/compose.yml`, which tells whatever server listens on port 57883: one run at a time.

`dev/locked.mjs` is a call in Chrome on an Android emulator that gets locked (it wipes that Chrome). It isn't part of CI.
On phones `web/call.js` plays silence during a call, or Android puts the browser to sleep when the microphone isn't in use.

`dev/streams.mjs` streams for real, in about a minute: ffmpeg sends what OBS sends to a MediaMTX of its own with
`deploy/mediamtx.yml`, and browsers watch, stream themselves and play the replays. It measures the delay with a clock
drawn into the picture. It needs ffmpeg and Docker, and several can run at once.

`dev/live.mjs` (its part `manage` is the admin pages) does the same through the real screens, with the full or `--quick` web build: going live with "OBS" and
from a browser with Chromium's made-up camera and microphone, watching, chatting, replays, and what is left running
afterwards. Its parts run three at a time, in about two minutes; give it one's name to run only that, and
`SHOTS=folder` for pictures. It shares `dev/mediamtx.mjs` with `dev/streams.mjs`. One of its parts uses the port of
`dev/calls.mjs`.

`dev/peers.mjs` runs two servers that know each other, in about 20 seconds, with the web build and someone on each:
joining over an invite link, chat, pictures, an encrypted DM, following, one server going down and coming back, and
parting. `SHOTS=folder` keeps pictures.

`dev/relays.mjs` runs three that find each other through a relay, by what their admins type, in about half a minute.
`server/tests/relays.rs` has relays and servers that lie. Without https (`http://localhost:…`) a server also takes peers
at private addresses from a relay; with it, it never does.

`dev/import.mjs` fills a real Matrix server (Continuwuity, in Docker) with some of everything that today's Purrlor
keeps there, brings it over twice, compares, and signs in with an old password, in about 20 seconds.
`docs/importing.md` says what comes along; `deploy/import.sh` does it on a server. `dev/switch.mjs` is the day of the switch
(`docs/switching.md`) on one machine, with the real `setup.sh`, `import.sh`, `purrlor` and `old/nginx.sh`, behind a real nginx
with the file that today's `deploy/setup.sh` writes, in about three minutes. `ALPINE=1` runs those scripts in Alpine. It needs Docker, and no other may run beside it.

`server/tests/outages.rs` (part of `cargo test`, about half a minute) runs three servers that know each other, with
people on all of them doing things while the lines between them are cut at any byte, stall, lose answers, and the
servers restart. Then every copy has to be as the original and everyone has to have been told the truth.
`OUTAGES_SECONDS=300` makes it go on longer (20), and it prints the seed of its dice, which `OUTAGES_SEED` sets.
The same seed makes the same choices, not at the same moments, so a failure may take a few runs to come back.

`dev/outages.mjs` kills two real servers outright in the middle of traffic, in about half a minute. `dev/mixed.mjs`
runs the server of an older commit against the one built here, both ways round, and upgrades the older one where it
stands: give it a git ref (the first commit with federation unless you do). It builds that one once, in
`target/mixed`, which takes a few minutes. Neither needs a browser.

Link previews and push are tested against servers of the tests' own, so no real site or push service is ever contacted. Only a server built with the feature `test-sites`
(`server/examples/test-server.rs`) can be told to reach one; no setting of the real server can.

To run a server by hand, with the same database:

```bash
DATABASE_URL=postgres://postgres:purrlor@127.0.0.1:55432/postgres PURRLOR_DOMAIN=localhost \
  PURRLOR_ORIGIN=http://localhost:8080 PURRLOR_SIGN_UP=on PURRLOR_SECRET_FILE=target/dev.key \
  PURRLOR_WEB=target/web PURRLOR_MEDIA=target/dev-media cargo run -p purrlor-server
```

## Signed out and admins

`server/src/public.rs` is all that answers someone who isn't signed in ([docs/protocol.md](../docs/protocol.md),
"Signed out"): the one rule about which post and whose page are macros at its top. `app/src/visitor.rs` is its
screens, in the browser only; a stream's page is `stream.rs` for everyone, and asks over HTTP when nobody is signed in.
A link to one picture, song or offer on a page is `themed::Pointed`. `server/src/admin.rs` is the admin's command line: what has to happen in the running
server is left in the `orders` table, which it reads every second. `server/tests/public.rs` tries to get what it
shouldn't.

`deploy/purrlor` and `deploy/setup.sh` are tested by `bash dev/deploy.test.sh`, with stand-ins for Docker, and by
`node dev/backup.mjs`, which installs, backs up, wipes and restores for real, in Docker, on ports of its own.

## The tour

"Take a look around without one" on the sign-in page, or `?tour` in the address, is the whole app with a made-up server inside the
page: `app/web/tour.js`, fetched only then. It speaks the protocol with the app in place of the WebSocket, answers what it knows
and refuses the rest. So whoever adds something the app asks for at its start or on a page that the tour has adds it there too;
the story `tour` in `dev/screens.mjs` walks through it. Nothing is saved, and the tab's session storage says that it is on.

## Signing up

`server/src/auth/joining.rs` holds sign-up codes and addresses to confirm, and `server/src/mail.rs` sends the mail (an admin
sets the mail server in the app). `app/src/welcome.rs` is the guide for a new account. `server/tests/joining.rs` has a mail
server of its own.

## Push and its key

The server sends Web Push itself (`server/src/push.rs`), so there is no gateway to run. The VAPID key that browsers
and UnifiedPush subscriptions are tied to is **derived from the server's secret** (`PURRLOR_SECRET_FILE`) with HKDF
under its own label, rather than kept in a second file: there is one thing to back up, a restored server keeps its
subscriptions, and the key can't get lost apart from the rest. Changing the secret changes the key, and apps make
new subscriptions when they next start. The server's own origin is the VAPID subject.

`server/src/notify.rs` decides who is told of a message or of what happened to their post, apart from sending it, and holds what waits to be pushed.
`server/src/here.rs` knows who is there, who writes and how far people have read, tells it once a second, and keeps none of
it in a log ([docs/protocol.md](../docs/protocol.md), "Who is there"). In the core it is `core/src/around.rs`, which has a signal
of its own so that it doesn't have everything drawn again, and on the screen `app/src/around.rs`. `here` of `dev/screens.mjs` covers it.
Voice messages are recorded by `record` in `app/web/page.js`; `app/src/voice.rs` shows the recorder and the player, and
`app/src/forward.rs` sends a message on, and `app/src/saved.rs` lists the ones somebody saved.
Hashtags are found by `text::tagged` in the protocol crate for the screen and by `post_tags` in the database for searching; the two have to agree (`posts`, `found`).
What programs write through webhooks comes in at `server/src/hooks.rs`; `app/src/hooks.rs` has their settings (`webhooks`). `spoken` covers both, with a microphone that Chromium makes up.
`server/src/mine.rs` packs someone's own data and closes accounts; `yours` covers it.
`server/src/guard.rs` is what keeps both link previews and push away from addresses that aren't public. With a
proxy (`PURRLOR_PROXY`) `server/src/outgoing.rs` makes the same check on the way to it.

## Posts

`server/src/posts.rs` reads them and `server/src/actions/posts.rs` changes them. Who sees one is a single piece of SQL,
`seen!`, that every query about posts uses: never write that condition out again. A post takes its number from
`feed_clock` after every other lock, so numbers turn up in order. Each part of the home feed is read from an
index that is in order, only as far as a page goes. `server/tests/posts.rs` tries that with 100,000 posts, and with
everyone changing the same few posts at once.

## Live streams

`server/src/streams/mod.rs` runs them and `server/src/actions/streams.rs` is what people do about them.

- **OBS decides when one is live.** MediaMTX asks `door` whether a key may stream, and one task looks every two seconds
  which streams it has (every thirty when nobody is live). What it finds is what counts, so nothing depends on news
  that could get lost, and either of the two can be restarted.
- **The key** is made from the server's secret and an ID in the database, so the database alone lets nobody stream.
- **Viewers** get the pieces through `watch`, which is what counts them and says when the server's line is full. It also
  makes the playlist promise the same longest piece all along: MediaMTX's changes, which iPhones are said not to take.
- **Replays:** MediaMTX records in pieces of a second, so a crash costs a second. `streams/whole.rs` turns that into an
  ordinary MP4 in place, by adding one index at the end. It can be broken off anywhere and done again.
  `server/tests/data/recording.mp4` is five seconds of a test picture as MediaMTX records it.
- What was recorded belongs to a stream by when it began (the file's name says), so the next stream of the same person
  can only begin ten seconds after the last, and the two have to run on clocks that agree: on one machine.
- **In the core**, `room.rs` holds the stream on the screen, in memory alone. `Client::act_now` sends a line now or not at
  all, past the queue of unsent things.

`server/tests/streams.rs` has a made-up MediaMTX.

In the app: `app/src/live.rs` (the Live tab of WATCH, cards, the part of a profile), `stream.rs` (a stream's page, its
player and replay), `stream_chat.rs` and `golive.rs` (the Go live window and a stream from this browser). What only a
page can do is in `app/web/live.js`: playing with hls.js (`app/web/hls`) and streaming with WHIP. A browser fetches
both when they are first needed; the desktop page has them from the start. A stream's place is `/live/<stream>`.

- **Who is live isn't pushed.** It is asked for when WATCH opens, on coming back, and once a minute while WATCH is
  looked at, and what is new waits behind a button.
- **Rust decides about retries**, with a growing pause; `live.js` only says what happened. hls.js has no worker, since
  the page's policy allows none from a blob.
- **The chat draws a stretch of its lines**, 60 while someone follows and 240 at most, and uses the message list's
  `keep` to hold the page still.
- **A stream from the browser** lives in `live.js`, above every screen. Every way of ending it goes through its `stop`,
  which stops every track; a new way of ending has to as well. A browser is in a call or live, not both.
- The server takes a line a second from someone in a chat, and five at once. Tests that write have to wait.
- Muting someone also deletes what they wrote in that chat, and nothing tells them until they next try to write.
- The web view of Linux can't send (no WebRTC), so there it is OBS only.

## Other servers

`server/src/peers` does all of it. `purrlor-server peers` lists them, `peers add <address>` shows a server's
fingerprint and approves it with that behind it, `peers everyone <server> on` shares everyone's public posts, and
`peers remove <server>` ends it. The running server sees such changes within three seconds.

| File | What it does |
|---|---|
| `sign.rs` | Signs requests and reads who signed one |
| `give.rs` | The side that is followed: what a server may know of a Space, and answers to what it asks |
| `copy.rs` | The side that follows: writes a Space of another server into the same tables, and fetches older messages |
| `news.rs` | Posts, stories, how people are shown and their keys, both ways |
| `send.rs` | Where a thing lives (`route`), and passing on what is done to it |
| `files.rs`, `people.rs` | Files and accounts of other servers |

- **Tables are shared.** `accounts.server`, `spaces.home` and `posts.home` are null for what is this server's own. A new query
  about people, Spaces or posts has to say which it means: signing in, admin rights and counts are for `server is null`.
- **Triggers note what changed** (`touched`), and one task numbers it (`news`), so nothing that changes a post or profile can forget to.
- **What comes from a peer is checked as if from a stranger**: lengths, kinds, whose name it carries, and that it doesn't touch what
  isn't its own. Say `malformed` and go on without it.
- **A new action or query** is passed on by `Action::space`, `post` and `media` in the protocol, and by `may_come` and `may_ask`.
- **Things cross.** Events, news and answers come on different connections, late or twice. What is heard of someone
  going may be from before they asked to come back (`joins.since`), an answer may be older than the news that
  overtook it (`Peer::changed_since`), and the copy of a post may be gone while it is still someone's to delete
  (`posts_away`). A copy may arrive while something is being done, so `act` looks once more before it commits.
- `server/tests/peers.rs` runs two servers and a forger in one process. `server/tests/hostile.rs` is an approved server that lies:
  whatever a peer may newly say gets a lie of its own there.
  `server/tests/versions.rs` is a server from the future and one of no version spoken here, `server/tests/common/proxy.rs`
  the line that `tests/outages.rs` and `tests/peers.rs` break.

To try it by hand, run two servers with different databases, ports, `PURRLOR_DOMAIN`s and secrets, both with `http://localhost:…` as origin.

## Videos and stories

A video is a post with a `title`: there is no second way to say who sees one. Its lists are indexes on posts that
have a title (`migrations/0008_watch.sql`). Stories have their own table, and `live!` in `server/src/stories.rs`
is the one place that says one is still there: lists, files and seen marks all use it, so nothing waits for the
tidying. `server/tests/watch.rs` tries to get round both.

- **A list must ask `seen!` itself**, although the page it fills asks again: otherwise hidden posts take up places.
- Only the file of a video may be larger than an upload. Whatever else takes a file goes through `Doing::files`,
  which holds it to the upload limit, since the file may be someone's video seen elsewhere.

In the app: `app/src/video.rs` (the card, the player, uploading and editing) and `stories.rs` (the rows, the viewer
and adding one). The player and the viewer are run by `page.js` (`player`, `story`).

- **The player's address runs out** while a video is watched or paused. The page asks for a new one a minute
  early, or when the element says it failed, and goes on at the same second.
- The page keeps a chosen video's `File` after it is uploaded (`videos`), to take its thumbnail from it.
- A recording may say its length is endless. `measure` seeks to the end to find it.
- Headless Chromium doesn't seek with the arrow keys by itself, WebKitGTK does nothing with space but scroll, and a
  control with the focus would do either twice, so the player does both for all of them.
- A browser may refuse to start a video with sound. It starts without, under a button that turns it on.
- In a Dioxus component's prop, `if x { "a" } else { "b" }` makes a `String`: bind a `&'static str` first.

## The app

**Web:** `node dev/web.mjs` puts it in `target/web`, and the server gives it out when `PURRLOR_WEB` says where it
is. `--quick` builds sooner and larger. It needs clang, and two programs in the versions `Cargo.lock` has, which
`sh dev/web-tools.sh` installs.

**Desktop:** `cargo run --release -p purrlor-app --features desktop`. Linux needs the WebKitGTK 4.1, libsoup 3 and
libxdo development packages, and for calls clang and those of GStreamer (`libgstreamer1.0-dev`,
`libgstreamer-plugins-base1.0-dev`). To run it, GStreamer's libav plugin (`gstreamer1.0-libav`) plays MP4 videos. It signs in through the system's browser, and keeps its files in
`~/.local/share/purrlor` (`PURRLOR_DATA` changes that). For Windows, add `--target x86_64-pc-windows-gnu` and
put the `WebView2Loader.dll` from `target/` beside the program.

How it hangs together:

- Screens read the core's store and never wait for the network. `app/src/state.rs` is what they all reach.
- What only a page can do is in `app/web/page.js`: holding the message list still, windows, passkeys and the
  saved copy, and taking and sending files. `app/src/page.rs` calls it. The page allows no `eval`, so on the web it goes through wasm-bindgen.
- In a browser the saved copy is written a moment after a change, at once for a choice (`App::set_note`), and when the page is
  left. Signing out ends that in every tab first (`host::sign_out`), so that nothing is written back.
- **The desktop app's own** (`app/src/installed/`): `menu.rs` is the menu on right click and the dictionary, `away.rs` asks the
  computer whether anyone is at it, `tray.rs`, `autostart.rs`, `update.rs`. Media keys go through the page's `mediaSession`, which
  the web view hands to the system.
- **The message list** draws 14 messages, then adds 4 at a time while an end is near, and keeps 160 at most.
  Engines without scroll anchoring (WebKit: Linux, iPhone) have `page.js` hold it still. `?ownanchor` in the
  address does the same in Chromium, for tests.
- **The saved copy:** in a browser the database is in memory, and the 32 KB pieces of it that changed go to
  IndexedDB in one step. One tab does that. The others start from the copy, and warn before they are closed with
  something unsent. When the first tab goes, the next one takes over.
- **Messages from the old Purrlor:** `app/src/old.rs` brings the file (`bring` in `page.js` reads it) and shows what came; `core/src/old.rs` seals it. The bar in
  `shell.rs` does the work, so it goes on while someone looks at something else.
- **DMs:** `core/src/keys.rs` keeps the keys and MLS groups, in the store, and `secret.rs` is what a message is locked in.
  The app works with opened messages like any others. `app/web/secret.js` (fetched when someone first needs it) encrypts
  and opens files in the page; the desktop app saves one with `host::save_secret`. `core/tests/dms.rs` and the stories
  `dms` and `keys` cover them.
- **Bursts:** each change makes the screens look things up again, so many at once are drawn every 50 ms (`state.rs`).
- What the page has to know of a component, such as what a button picks files for, is told when it is first drawn. So
  don't leave out what it is for with an early `return`: make it a component of its own.
- A field's own text counts while someone types. Don't bind `value` to a signal: in the desktop app an answer to
  one letter can come after the next letter.
- What a component spawns ends with it, so close a window last. So do its uploads, which is why the profile editor's
  tabs stay, hidden, once they were opened (`Panel` in `builder.rs`).
- **Feeds** are shown as this device kept them until the server answers, which may be when someone is well into one. What is
  drawn then stays drawn, and the server is asked as far down as they are.
- **Notifications:** `app/src/notify.rs` says how the app is used and shows what the server sends; `system.rs` is
  what differs: in a browser `page.js` and the service worker `app/web/sw.js` (which does nothing else, and caches
  nothing), and in the desktop app `desktop.rs` (the freedesktop service over D-Bus, or Windows toasts). On Windows
  a notification can be clicked but not taken away again.

- **Calls:** `app/src/call.rs` decides everything (what is on, holding a key, joining again) and draws the call.
  What carries it does as it is told and answers with news, in the same words everywhere: `app/web/call.js` with
  LiveKit's kit for browsers (`app/web/livekit`, fetched with the first call) in a browser and on Windows, and
  `app/src/call_linux.rs` with its Rust kit on Linux, whose web view has no calls. There, sound goes through
  GStreamer (`sound.rs`, which mixes everyone and takes the echo out), and pictures reach the page as JPEGs that it
  asks for (`pictures.rs`), no larger than they are shown. The feature `made-up-camera` puts a drawn picture in
  place of the camera, for tests.
- **How it looks:** `app/src/look.rs`, and "How it looks" in `app/web/page.js`, which puts it on before anything is drawn.
  `app/web/themes.js` has the ready looks, leaves out rules of someone's own CSS that could tell what is on the page, and gives
  the names of the old app's themes (`--nu-…`) their meaning here. All of it stays on the device. `data-drawing="safe"` is for
  what has no graphics card. A rule in `app.css` that sets colours on `:root` has to stay in `:where`, or a look can't change it.
- **Watching and listening together:** `app/src/together.rs` decides what is on and tells the other apps through the call;
  `app/web/together.js` plays it, and is fetched when a call first has something. YouTube's player is driven by the messages its own
  script would send: that script may not run here.

- **What others do to a message:** `app/src/marks.rs` (reactions and pins), `polls.rs` and `threads.rs` draw them, and
  `chat.rs` asks for them from the row's tools (on a phone most are behind "More"). What a person may do is looked up
  once per channel (`Rights`), not by every row. A thread is a panel beside the chat, and the whole screen on a phone.
- **Moderation:** `app/src/reports.rs` is the window that reports, the lists at `/s/{space}/reports` and `/reports`,
  and a Space's blocked words. `people.rs` is nicknames and blocking: what someone blocked wrote is closed and not in
  the page until it is asked for, and a DM with them isn't listed. The stories `marks`, `threads`, `polls`,
  `moderation` and `blocking` of `dev/screens.mjs` cover them.

The proofs that decided for Dioxus (the same screen in Dioxus and Slint, a call through LiveKit's Rust SDK with
its picture passed to the Linux web view, and the Android build) are in the history: `git show a6b665d`.

### The desktop app

**Install:** `Purrlor-Setup.exe` (per person, in `%LOCALAPPDATA%\Programs\Purrlor`; it fetches Microsoft's WebView2
where that is missing) or `purrlor_amd64.deb` (`/opt/Purrlor`, Ubuntu 22.04, Debian 12 and newer). The `.tar.gz` is
for other Linux systems and doesn't update itself. There is no AppImage: it would have to carry WebKitGTK and
GStreamer with their helper programs, and didn't promise to work. `deploy/desktop/package.sh [linux|windows]` builds
them all in Docker into `target/desktop-dist`.

**Files:** `settings.json`, the sign-in, the saved copy and downloaded updates are in `%LOCALAPPDATA%\Purrlor` or
`~/.local/share/purrlor` (`PURRLOR_DATA`). Start at sign-in is the `Run` value `Purrlor` or
`~/.config/autostart/purrlor.desktop`. An update or uninstall leaves the data alone.

**As a program** (`app/src/installed.rs`): one copy at a time (a second one tells the first, and `--quit` ends it),
`--tray` starts hidden, and closing hides unless that is turned off. On Linux the tray is spoken over D-Bus
(`tray.rs`); where nothing shows one (GNOME without the extension), opening Purrlor again brings it back, and it
quits by Ctrl+Q, the menu entry's Quit or the button in Settings. The window is always made hidden and then shown:
a window that starts visible is drawn by Dioxus only on the page's frames, and a hidden one has none, so that
nothing in the app would run.

**Under Wayland** the app is a Wayland window: the compositor places it (only its size is remembered), and opening
Purrlor again may flash it in the taskbar rather than raise it. Screen sharing goes through the desktop's portal
(LiveKit's library does that); this hasn't been tried on a real Wayland desktop.

**Keys and privacy** (`hotkeys.rs`, `keys.rs`): keys are watched only in a call and only while some are bound. Each
press is compared where it is read and forgotten, none is swallowed, nothing is logged. Windows uses low-level
hooks (which see nothing typed into a program run as administrator), X11 XInput's raw events, Wayland the desktop's
GlobalShortcuts portal. Without that portal they work only while Purrlor is in front, and Settings says so.

**Updates** (`installed/update.rs`) are those of the app before this one (`apps/desktop/README.md`): releases tagged
`desktop-vX.Y.Z` of `m0nnnna/Purrlor`, the same file names, signatures and public key, checked two minutes after the
start and every six hours, verified after download and again before installing. So installed `desktop-v2` apps
update themselves onto this one, as long as these stay: the two file names, the Windows install folder, uninstall
key and `/S /RELAUNCH /TRAY`, and the Debian package name `purrlor`. The feature `test-updates` lets a test name
another server and key in `PURRLOR_TEST_*`; a release build with it doesn't compile.

**Releasing:** set `version` in `app/Cargo.toml` (the one place), add `deploy/desktop/release-notes/vX.Y.Z.md` if
there is something to say, push, then push the tag `desktop-vX.Y.Z` (`.github/workflows/rust-desktop.yml` builds,
signs with `DESKTOP_UPDATE_SIGNING_KEY` and publishes). **The first such release is the switch:** every installed
app takes it. AppImage users of `desktop-v2` are only told to download from the release page. The `.deb`'s
maintainer is `MeowOps` without an address unless the repository variable `PURRLOR_MAINTAINER` gives one.

### The Android app

The same screens in a phone's web view, run by the Rust library in the app, with a little Kotlin of our own for
what only Android can do. It is `net.meowops.purrlor`, the name of the app before it (`apps/android`), so it
updates that one in place. Android 7 and newer (`minSdk` 24), built for Android 16 (`targetSdk` 36), for
`arm64-v8a` and `x86_64`.

**Install:** the APK from the release. Signing in opens the phone's browser and comes back to the app.

**Updating from the app before:** the server's address is filled in from what was chosen there, but the person
signs in again: the old sign-in and keys were the old web client's and mean nothing to the new server. What the
old web view kept stays on the phone, unused, until the app's storage is cleared or it is uninstalled. The
notification settings in Android stay, since the channel names are the same.

**Build:** `deploy/android/build.sh [debug|release] [arm64-v8a|x86_64 ...]` builds the Rust library with the NDK
and the package with Gradle (the project is checked in; `dx` isn't needed). It wants `ANDROID_HOME`,
`ANDROID_NDK_HOME` (r28), a JDK 17 or newer, Gradle 8.14 or newer (`GRADLE`, or `gradle` on the PATH), SDK platform
36 and build-tools 36.0.0, and the Rust targets `aarch64-linux-android` and `x86_64-linux-android`. It doesn't
download SDK packages. The APK is in `deploy/android/app/build/outputs/apk/`, the Play bundle in
`app/build/outputs/bundle/release/`. The web view's Kotlin in `app/src/main/java/dev/dioxus/main` is written by
the build (all but `MainActivity.kt`).

**Another server's own build:** `purrlor.host`, `purrlor.applicationId` and `purrlor.appName` in
`deploy/android/gradle.properties`, as before (`apps/android/README.md`, "Your own build"). The sign-in link
stays `net.meowops.purrlor://`. For links to open in the app, set `PURRLOR_ANDROID_PACKAGE` and
`PURRLOR_ANDROID_CERT_SHA256` on the server.

**How it hangs together:**

- `app/src/android.rs` and `phone.rs` are the Rust side; `app/web/android.js` is the page's. Page and app talk
  in JSON over a `WebViewCompat` message listener that only the app's own page gets. There is no JNI or
  `unsafe` of ours.
- `PurrlorActivity.kt`: insets and the keyboard, the back button (a popover, then a dialog, then the members
  panel, then the page's history, then out of the app, which keeps running), links, permissions, what is shared
  into the app, downloads.
- **Push** (`Push.kt`, `PushReceiver.kt`, `Notifier.kt`) is all Kotlin: a closed app reads and shows a push
  without loading the Rust library. It needs a UnifiedPush app on the phone, such as ntfy.
- **Calls** run in the page, as in a browser. `CallService.kt` is the foreground service that keeps them going,
  with Mute and Leave on its notification.
- The window is told to be invisible, so that changes are applied without waiting for a frame, which never
  comes in the background (the desktop app has the same trap).
- Only a debug build can be looked into from a computer. No build speaks `http` to anything but the phone itself.

**Testing:** `node dev/android.mjs` with an emulator or a test phone running and the debug build made
(`build.sh debug x86_64`), after `cargo build -p purrlor-server --features test-sites --example test-server`,
`cargo build -p purrlor-server` and `node dev/web.mjs`. It clears the app's and Chrome's data on that device,
so don't point it at a phone in use. `SHOTS=folder` keeps screenshots. It starts a LiveKit container of its own.

**Releasing:** set `version` in `app/Cargo.toml` (the desktop app's too; `versionCode` is made from it), add
`deploy/android/release-notes/vX.Y.Z.md` if there is something to say, push, then push the tag `android-vX.Y.Z`
(`.github/workflows/rust-android.yml`). It signs with the same secrets as before: `ANDROID_KEYSTORE_BASE64`,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`. It has to be the same key, or
installed apps can't be updated.

**Not as on the desktop:** no sharing of one's screen, no going live from the phone's screen, no keys held for
talking, no tray or own updater (the store or the release page does that). A file picker offers what is on the
phone, not the camera directly. A notification of something read elsewhere stays until the app runs.

## Feeds and profiles

The screens for posts are `app/src/feed.rs` (their frame and a feed), `card.rs` (a post), `thread.rs` (a post with its
comments), `write.rs` (the boxes), `profile.rs`, `themed.rs` (the look and the parts
of someone's page, and the player for its music), `builder.rs` (its editor) and `activity.rs`, and `social.rs` is what they share. Their places are
`/` (the home page), `/following`, `/everyone`, `/s/<space>/posts`, `/p/<post>`, `/u/<name>` and `/activity`, and for videos `/watch`,
`/watch/following` and `/watch/search/<words>` (and for streams `/watch/live`).

- **Posts aren't in the store.** A screen asks for a page, and `Social` keeps the last eight feeds, one post with its
  comments and the profiles seen while the app runs, so that going back finds them as they were. Nothing is saved.
- **What waits lies on top.** A card shows the post as the server last said it, with what is in the outbox applied
  (`social::apply`). Do something to a post with `Social::act`, not `App::act`: it notes what was done there and then,
  so that the server is asked again about the post even if it answers before anything is drawn.
- **A feed draws only what is near the screen.** Every post has a slot that is always in the page; `page.js` (`feed`)
  says which to draw, keeps the height of one that was, and finds the place again after going elsewhere. Engines
  without scroll anchoring have it held there too (`?ownanchor`, as for messages). In a slot, what counts is elements:
  Dioxus leaves a comment of its own behind where it takes something away.
- A feed never moves by itself. Newer posts wait behind a button.
- A link inside the app is `social::To`, a real link that the app follows itself.
- The splash in `index.html` is the page's own, and Dioxus adds to `#main` without taking it away: `#first` hides it.
