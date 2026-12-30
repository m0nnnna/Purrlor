# Purrlor

## Roadmap and model split

The newest plan is the Claude Docs doc "Purrlor: the Rust rebuild" (2026-12-29): one Rust server, one shared Rust core and one set of screens replace the Matrix homeserver, the web client and the native apps. Read it first; its task table has models and statuses. Milestone 0 is on the branch `rust-milestone-0`: R1 to R3 are done (2026-12-29). R2 picked Dioxus, which passed in the browser, on Linux and on a real Android phone; Windows is untested and is to be checked before R20. It holds speed tests of today's app in `apps/web/perf/` and `docs/protocol.md`, the contract the server and core are built from. Milestone 1 (R4 to R6: `crates/protocol`, `crates/server`, `crates/core`) is on `rust-milestone-1` (2026-12-29) and passes its gate; `crates/README.md` says what is where. Milestone 2 (R7 to R12) is on `rust-milestone-2`: R7 (roles, channels, invites, moderation on the server) is done (2026-12-29). R8 (the chat screens in `crates/app`, for the browser and the desktop, with the browser's connection and saved copy) is done (2026-12-29), and the screen proofs are gone. R9 (uploads, thumbnails, custom emotes, link embeds and search) is done (2026-12-29). R10 (mentions, notification levels, Web Push from the server itself, desktop notifications and security notices) is done (2026-12-29); real push services, Windows and the Android side (R21) are untested. R11 (voice, camera and screen share over LiveKit, in the browser and in the Linux app) is done (2026-12-29); real cameras and microphones, sharing a screen on Wayland, and calls in the Windows app are untested. R12 (encrypted DMs and group DMs, the recovery key and the history archive) is done (2026-12-29); nobody outside the project has reviewed its security. Milestone 2's gate, a small group using it every day for two weeks on a test server, is still open. Milestone 3 (R13 to R19) is on `rust-milestone-3`: R13 (posts, comments, likes, follows, feeds and profiles on the server and in the core) is done (2026-12-29); `docs/protocol.md`, "Posts and feeds", is the contract for them. R14 (the feed, post, comment, profile and activity screens in `crates/app`, for the browser and the desktop) is done (2026-12-29); feeds, posts and profiles can't be read offline, and what others do to a post shows after a reload. R15 (stories and WATCH: videos as posts with a title, on the server and in `crates/app`) is done (2026-12-29); `docs/protocol.md`, "Videos, stories and streams", is the contract. Its speed targets were not confirmed with `dev/speed.mjs`, since the PC was busy: run that when it is idle. MP4 in the Linux app needs `gstreamer1.0-libav` and is untested. Reactions, pins, reports, word filters, blocking people and searching DMs are in no task yet.
https://claude.ai/artifact/CUQ9SYTZqqTtvroUWSFqHe

The plan before it is the Claude Docs doc "Purrlor: WATCH and AUDIO" (2026-10-19). A YouTube-style WATCH and a Spotify-style AUDIO on the rail, built from profile pages. WATCH is done and merged into `master` (2026-10-27): the contract `docs/watch.md` (videos as `xyz.nekous.video` state events, the token server's catalogue, signed play addresses with range requests, view counts), everyone's videos, stories and live streams on this server and its peers, the Videos tab and the video page; `apps/web/e2e/watch.spec.ts` covers it. AUDIO is still ON HOLD (start it only when asked); it is to reuse WATCH's catalogue. Live streaming has its own plan in the doc's last sections (2026-10-27): public 720p30 streams from the browser, tasks S1 to S8. Opus's S1, S2 and S8 are done and merged into `master` (`opus-streaming`, 2026-10-27; tested locally against LiveKit, Redis and Egress in Docker): the contract `docs/streaming.md`, which the Sonnet client tasks S3 to S6 build on, the token server's streams and replays, and Redis and Egress in `deploy/`. The Sonnet client tasks S3 to S6 are done and merged into `master` (`sonnet-streaming`, 2026-10-27; `apps/web/e2e/streaming.spec.ts` covers them). S7 (HLS overflow) is ON HOLD (2026-10-27) until a stream gets near the viewer cap; start it only when asked. The doc builds on the `rail-sections` branch (Home, Feed and Chat on the rail), merged into `master` 2026-10-19:
https://claude.ai/code/artifact/e757fa66-41eb-42c7-964e-037b3ca376df

The previous plan is the Claude Docs doc "Purrlor: link embeds for messages and posts" (2026-10-04):
https://claude.ai/code/artifact/be32ec17-9535-4319-a37b-3904b785d48c

Its "Work split" table assigns each task a model and has a Status column. "start sonnet work" / "start opus work" means: read that doc first (the Model dropdowns, checks, open questions and Verify first results may have changed), then do every task assigned to that model, on a new branch off `master`. Opus's tasks write `docs/embeds.md`, the contract the Sonnet client tasks build on: read it (and `docs/posts.md`, `docs/federation.md`, `docs/public-web.md`) first. All eight tasks are done and merged into `master` (2026-10-04); what's left are its "Verify first" checks against real sites from the live server.

The previous plan, "Purrlor: federated social features", is done (2026-10-04): tasks 2 to 9 merged 2026-10-03, and task 10, a run between purr.meowops.net and a real second server, works:
https://claude.ai/code/artifact/9f3b850d-5c06-452f-b318-70d72b63b9c4

"Purrlor: gaps and missing features" (2026-10-03) is paused; its operations gaps are done:
https://claude.ai/code/artifact/3ec0d888-2a76-4969-86fc-58e87fe84b26

Earlier plans, done apart from their open questions: "Purrlor: profile pages and what comes after"
(https://claude.ai/code/artifact/160c8b88-75c8-47c1-a433-1151d29bbfda), "Purrlor: what's next"
(https://claude.ai/code/artifact/277fec85-bdab-431f-bcf6-cbdf368db48b), and "Purrlor review & roadmap",
the record of everything built before them (https://claude.ai/code/artifact/8f290dcd-d140-46e7-9ab5-994d822de800).

Branches as of 2026-10-03:
- `master`: everything. The profile pages plan's branches (`profile-pages`, `sonnet-work-2`, `opus-work-2`, `sonnet-work-3`), the later feature branches and `opus-federation` (federation, 2026-10-03) are fully merged into it. The live server is small and treated as a beta, so `master` deploys straight to it: it follows the edge channel (`purrlor update --edge`).

Releases (from 2026-10-23, v1.0.0): servers follow `stable` (`vX.Y.Z` tags, the default) or `edge` (`master`). To cut one, set `VERSION`, add `docs/releases/vX.Y.Z.md`, push, then push the tag; CI builds the images and the GitHub release. See `docs/releases.md`. The desktop and Android apps keep their own `desktop-v*` / `android-v*` tags.
- `sonnet/gif`: GIF search via Klipy. On hold, do not merge. Klipy's terms forbid the server proxy, re-hosting and caching this branch does unless Klipy approves it in writing.

## Checks

The rebuild's are in `crates/README.md` (`crates/`: clippy, `cargo test`, the wasm check, `node dev/passkeys.mjs`, `node dev/web.mjs` then `node dev/screens.mjs`). For today's app:

In `apps/web`: `npm run typecheck`, `npm run lint`, `npx vitest run`, `npx vite build`, and the end-to-end tests: `npm run e2e:homeserver` (Docker), then `npm run e2e` (see `apps/web/e2e/README.md`). The services (`services/token-server`, `services/push-gateway`) each have their own lint, typecheck and test scripts.

If the repo is on a network share (Windows), git may need `-c safe.directory='*'`, and vitest and vite may fail on native rollup binaries. Run them from a local copy of `apps/web` instead (see README).
