# X timeline through a Chrome extension Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user sign in to X in their normal Chrome (passkeys, password manager) and have a small Chrome extension hand their timeline to the Purrlor desktop app, as a second source beside the built-in window.

**Architecture:** The desktop app runs a tiny HTTP server on `127.0.0.1` (Node's `http`, no new dependency) that a paired MV3 extension talks to: the extension POSTs what its content script read from the user's own x.com tab, and long-polls for commands (start, stop, refresh, open a small window). `XTimeline` gains an "extension" source that reuses the existing merge, grace and status logic but creates no reader window. The existing built-in window source stays as a setting.

**Tech Stack:** Electron main (`apps/desktop`, vitest), a new `apps/extension` (MV3, TypeScript, esbuild, vitest + jsdom, `@types/chrome`), React (`apps/web`).

**Spec:** `docs/superpowers/specs/2026-12-10-x-timeline-extension-design.md` (builds on `docs/superpowers/specs/2026-12-10-x-timeline-design.md` and the code on this branch).

## Global Constraints

- The extension never clicks, types, dispatches events, calls X's API, or intercepts or edits X's requests or responses. It reads the DOM (shared `readTimeline`) and calls `window.scrollBy`, at most 3 times per page load.
- No cookies or sessions are read from the browser. The desktop app only ever receives posts.
- Extension permissions: `storage`, `alarms`, `tabs`; host permissions exactly `https://x.com/*`, `https://twitter.com/*`, `http://127.0.0.1/*`. Nothing else.
- Server binds `127.0.0.1` only. Every request needs `Authorization: Bearer <token>` (64 hex chars), `Host` equal to `127.0.0.1:<port>`, and an `Origin` matching `^chrome-extension://[a-p]{32}$` that equals the pinned origin once pinned. No CORS headers are ever sent. Bodies are capped at 1,000,000 bytes.
- Pairing code format: `purrlor-pair:<port>:<token>`.
- Online means the extension polled within the last 60 seconds. Long-poll wait is 25 seconds. Default port 47819, falling back through the next 9 ports; the chosen port is saved.
- Allowed X hosts for any window the extension opens: `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com`, `https:` only; ids match `^\d{1,25}$`.
- Everything the extension sends goes through `parseXPosts`; text stays plain text and images `https:` only (`docs/embeds.md` rule 4).
- Statuses are `off | loading | ok | signedOut | unreadable | extensionOffline` (one new value, `extensionOffline`).
- Settings: `xSource: 'extension' | 'window'`; a settings file with no `xSource` reads as `'window'` when `xTimeline` is already true and `'extension'` otherwise. The `xTimeline` switch is still the master switch.
- Copy: "The Chrome extension isn't connected" and "Log in to X in Chrome".
- Real Chrome and real X are never part of automated tests. Desktop checks: `npm run typecheck`, `npm test`, `npm run build` in `apps/desktop`. Web checks: `npm run typecheck`, `npm run lint`, `npx vitest run`, `npx vite build` in `apps/web`. Extension checks: `npm run typecheck`, `npm test`, `npm run build` in `apps/extension`.
- Commit messages end with the Co-Authored-By line from the session's attribution reminder (Claude Sonnet 5.5).

## Review Focus

1. A web page or another local program calling the server: no token, wrong token, wrong `Host` (DNS rebinding), wrong or missing `Origin`, a different extension's origin after pinning, a body over 1 MB, invalid JSON, wrong method. All rejected, no CORS headers, nothing queued or shown. (Tasks 1, 2)
2. The extension never connects, or goes away mid-session: within 60 s the tab says "The Chrome extension isn't connected", actions fall back to the default browser, and the feed is never blank. (Tasks 3, 7)
3. A command URL outside the allowed hosts or not `https:` (`javascript:`, `http://x.com`, `https://x.com.evil.com`): the desktop never sends it and the extension refuses to open it. (Tasks 1, 3, 6)
4. Source switched, switch turned off, or pairing reset while a long-poll is pending: the pending poll is answered or closed, the old token stops working at once, no `onChange` arrives after disable. (Tasks 2, 3, 4)
5. A paired-but-hostile or buggy client sending oversized, forged or malformed posts: `parseXPosts` bounds them (at most 50 posts, caps as before); the server never throws. (Tasks 2, 3)
6. Existing users of the built-in window source are unaffected (setting default, behavior and tests unchanged). (Tasks 3, 4)

---

### Task 1: Protocol, pairing and command queue (desktop, pure)

**Files:**
- Create: `apps/desktop/src/shared/xExtension.ts`
- Test: `apps/desktop/test/xExtension.test.ts`
- Modify: `apps/desktop/src/shared/x.ts` (`XStatus` gains `'extensionOffline'`)

**Interfaces:**
- Produces (in `xExtension.ts`):
  - `EXT_DEFAULT_PORT = 47819`, `EXT_ONLINE_MS = 60_000`, `EXT_MAX_BODY = 1_000_000`.
  - `type ExtCommand = { type: 'start' } | { type: 'stop' } | { type: 'refresh' } | { type: 'openWindow'; url: string; kind: XActionKind }`.
  - `makeToken(): string` (32 random bytes as 64 lowercase hex).
  - `formatPairing(port: number, token: string): string`; `parsePairing(text: string): { port: number; token: string } | null` (trims; port 1024 to 65535; token `^[0-9a-f]{64}$`).
  - `type AuthInput = { authorization: string | undefined; host: string | undefined; origin: string | undefined }`.
  - `authorize(input: AuthInput, state: { token: string; port: number; pinnedOrigin: string | null }): { ok: true; origin: string } | { ok: false; status: 401 | 403 }`. Check order: host (403), bearer token via `timingSafeEqual` (401), origin pattern and pin (403).
  - `class CommandQueue` with constructor `(now?: () => number)`, `markPoll(): void`, `online(): boolean`, `push(cmd: ExtCommand): boolean` (returns false and queues nothing when offline; keeps at most 20, dropping the oldest; an `openWindow` whose `url` fails `isXUrl` is refused with false), `take(): ExtCommand[]` (drains), `clear(): void`, `onPush(cb: () => void): void`.

- [ ] **Step 1: Write failing tests.** `parsePairing(formatPairing(47819, makeToken()))` round-trips; rejects `purrlor-pair:80:<token>`, a 63-char token, uppercase hex, extra fields, no prefix. `makeToken()` is 64 hex and two calls differ. `authorize`: valid input gives `{ok:true, origin}`; wrong host `localhost:47819` is 403; `127.0.0.1:47820` is 403; missing and wrong bearer are 401; `Origin: https://evil.com` and a 31-char extension id are 403; a second valid-looking extension id after `pinnedOrigin` is set is 403; host is checked before the token (bad host with bad token gives 403). `CommandQueue`: `push` returns false before any `markPoll`; true within 60 s of it; `online()` flips false at 60 001 ms (fake clock); `take()` drains in order and empties; 21 pushes keep the newest 20; `openWindow` with `javascript:alert(1)`, `http://x.com/home`, `https://x.com.evil.com/` returns false and is not queued; `onPush` fires on a successful push.
- [ ] **Step 2:** Run `cd apps/desktop && npx vitest run test/xExtension.test.ts`. Expected: FAIL, module not found.
- [ ] **Step 3: Implement** `xExtension.ts` per Interfaces and add `'extensionOffline'` to `XStatus`; fix any exhaustive switch or list the typecheck flags in `apps/desktop`.
- [ ] **Step 4:** Run the test, then `npm test && npm run typecheck`. Expected: PASS.
- [ ] **Step 5:** Commit `desktop: X extension protocol, pairing and command queue`.

### Task 2: The local server (desktop main)

**Files:**
- Create: `apps/desktop/src/main/xExtensionServer.ts`
- Test: `apps/desktop/test/xExtensionServer.test.ts`

**Interfaces:**
- Consumes: Task 1 (`authorize`, `CommandQueue`, `EXT_MAX_BODY`, `EXT_DEFAULT_PORT`).
- Produces: `class ExtensionServer` with constructor `(deps: { state(): { token: string; port: number; pinnedOrigin: string | null }; pin(origin: string): void; onRead(payload: unknown): void; onHello(info: { version: string }): void; queue: CommandQueue; pollMs?: number })`, `start(port: number): Promise<number>` (binds `127.0.0.1`, tries `port` to `port + 9`, resolves with the bound port, rejects if none is free), `stop(): Promise<void>` (answers every pending long-poll with an empty command list, closes connections, resolves when closed), `readonly listening: boolean`.
- Routes (all JSON, each response `Content-Type: application/json`, never any `Access-Control-*` header): `POST /v1/hello` body `{ version: string }` answers `{ ok: true }` and counts as a poll (`queue.markPoll()`); `POST /v1/read` body `{ status, posts }` calls `onRead(body)` and answers `{ ok: true }`; `GET /v1/commands` marks a poll, answers `{ commands: queue.take() }` at once if any, otherwise waits up to `pollMs` (default 25 000) or until `queue.onPush` fires, then answers. Other paths 404, other methods 405, invalid JSON 400, a body over `EXT_MAX_BODY` 413 (the connection is destroyed after the response), failed `authorize` its status with `{ error: 'unauthorized' | 'forbidden' }`. After the first successful `authorize` with no pin, call `pin(origin)`.

- [ ] **Step 1: Write failing tests** against a real server on an ephemeral port (start on port 0 is not allowed by the port rule, so use a high random free port per test and `deps.state` with that port): a valid `POST /v1/read` calls `onRead` once with the parsed body; no bearer is 401 and `onRead` is not called; wrong host header (set `Host: localhost:<port>`) is 403; wrong origin is 403; after the first good call `pin` was called with that origin and a request from another extension origin is 403; no response ever carries an `access-control-allow-origin` header, and an `OPTIONS` request gets 405; a 1,000,001-byte body gets 413 and `onRead` is not called; `{not json` gets 400; `GET /v1/commands` returns a pushed command immediately and an empty list after `pollMs` (use 50 ms); a pending long-poll returns promptly when a command is pushed; `stop()` answers a pending long-poll with `{ commands: [] }` and the port is free afterwards; `start` on a busy port falls through to the next one and resolves with it.
- [ ] **Step 2:** Run `npx vitest run test/xExtensionServer.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** `ExtensionServer` with `node:http`; read the body with a running byte count; compare `Host` through `authorize` only (no other host logic).
- [ ] **Step 4:** Run the test, then `npm test && npm run typecheck`. Expected: PASS.
- [ ] **Step 5:** Commit `desktop: local server for the X extension`.

### Task 3: The extension source in `XTimeline` (desktop main)

**Files:**
- Modify: `apps/desktop/src/main/xTimeline.ts`
- Test: `apps/desktop/test/xTimeline.test.ts`

**Interfaces:**
- Consumes: Task 1 (`ExtCommand`, `XStatus` with `'extensionOffline'`).
- Produces: `XTimelineDeps` gains `source(): 'window' | 'extension'` (read live on every call) and `extension: { online(): boolean; send(cmd: ExtCommand): boolean; openExternal(url: string): void }`. `XTimeline` gains `receiveExtension(payload: unknown): void` and `restart(): void` (if started, `stop()` then `start()` again, so a source change takes effect).
- Behavior with `source() === 'extension'`:
  - `start()` creates no reader and opens no window; it sends `{type:'start'}`, begins a 10-second timer that re-evaluates offline status, and sets `'extensionOffline'` when `extension.online()` is false, otherwise `'loading'`. The existing 12 s unreadable grace applies from `start()`.
  - `receiveExtension(payload)` is ignored unless started in extension mode; otherwise it handles `{status, posts}` exactly like `receive` after the sender checks (same merge by id, cap 50, `signedOut` keeps posts, early `unreadable` shown as `loading`). `'ok'` reads while the extension is considered offline still count (they prove it is there).
  - Each 10 s tick: offline and not `ok`-fresh gives `'extensionOffline'` with posts kept; coming back online with no read yet gives `'loading'`.
  - `refresh()` sends `{type:'refresh'}`; `stop()` sends `{type:'stop'}` and clears the timer.
  - `openAction(kind, id)`: `actionUrl` null returns false; otherwise `extension.send({type:'openWindow', url, kind})`, and when that returns false `extension.openExternal(url)`; always returns true.
  - `openLogin()`: same path with `X_HOME` and kind `'open'`; no cookie lookup, no login window.
  - `enable()` does nothing (no sign-in prompt). `disable()` also sends `{type:'stop'}` and still wipes the `persist:x` session.
- With `source() === 'window'` behavior and all existing tests are unchanged (the test file's `deps` helper gets `source: () => 'window'` and an inert `extension`).

- [ ] **Step 1: Write failing tests** (fake timers and fake deps): extension-mode `start()` creates no reader and sends `start`; offline at start gives `extensionOffline`, online gives `loading`; a read `{status:'ok', posts}` gives `ok` with parsed posts and merges by id across two reads (A,B,C,D then C,D,E,F gives A..F); a forged post with `id: '12/3'` and one with a 5000-char text are dropped or truncated by `parseXPosts`; `receiveExtension` before `start()` or after `stop()` changes nothing; going offline for a tick turns `ok` into `extensionOffline` with the posts kept, and a later read returns to `ok`; `signedOut` read keeps posts; `unreadable` shows `loading` until 12 s then `unreadable`; `openAction('like','123')` sends `openWindow` with `https://x.com/i/web/status/123` when send returns true, and calls `openExternal` with the same URL when it returns false; `openAction('like','1/../x')` returns false and sends nothing; `openLogin()` sends `openWindow` for `https://x.com/home` and opens no window; `disable()` sends `stop` and no `onChange` follows later ticks; `restart()` after the source flips from `window` to `extension` destroys the reader and sends `start`.
- [ ] **Step 2:** Run `npx vitest run test/xTimeline.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement.** Factor the status-handling block of `receive` into a private `applyRead(payload)` that both `receive` and `receiveExtension` call.
- [ ] **Step 4:** Run the test, then `npm test && npm run typecheck && npm run build`. Expected: PASS (`app.ts` gets inert placeholders for the two new deps until Task 4).
- [ ] **Step 5:** Commit `desktop: the extension as a source for the X timeline`.

### Task 4: Settings, bridge and app wiring (desktop)

**Files:**
- Modify: `apps/desktop/src/main/settings.ts`, `apps/desktop/src/main/bridge.ts`, `apps/desktop/src/main/app.ts`
- Test: `apps/desktop/test/main.test.ts`

**Interfaces:**
- Consumes: Tasks 1 to 3.
- Produces:
  - `Settings` gains `xSource: 'extension' | 'window'`, `xExtensionToken: string` (default `''`), `xExtensionPort: number` (default `EXT_DEFAULT_PORT`), `xExtensionOrigin: string | null` (default null). `parseSettings`: invalid values fall back to defaults; missing `xSource` reads as `'window'` when `xTimeline` is true, else `'extension'`.
  - `BridgeHost` gains `xPairing(): { source: 'extension' | 'window'; code: string | null; connected: boolean }` (`code` is null for the window source or while the server isn't listening), `xSetSource(source: 'extension' | 'window'): void`, `xResetPairing(): void`.
  - Bridge cases: `xGetPairing` returns `host.xPairing()`; `xSetSource` takes `{ source }` (anything else is `BridgeError('xSetSource takes "extension" or "window".')`) and returns `host.xPairing()`; `xResetPairing` returns `host.xPairing()`. These do nothing harmful with the switch off: `xSetSource` saves the setting, `xResetPairing` still regenerates.
  - `app.ts`: owns one `CommandQueue` and one `ExtensionServer`. The server runs exactly while `xTimeline` is on and `xSource` is `'extension'`; starting it generates `xExtensionToken` if empty, saves the bound port in `xExtensionPort`, and `pin` saves `xExtensionOrigin`. `onRead` calls `xTimeline.receiveExtension`. `xSetSource` saves, restarts or stops the server accordingly and calls `xTimeline.restart()`. `xResetPairing` stops the server, clears the queue, generates a new token, clears `xExtensionOrigin`, and restarts the server if it should be running. `setXTimeline(false)` stops the server. `dispose()` stops it. `xTimeline` deps get `source: () => settings.xSource` and `extension: { online: () => queue.online(), send: (c) => queue.push(c), openExternal }` using the existing `openExternal(url)` method. `xPairing().connected` is `queue.online()`; `code` is `formatPairing(port, token)` while listening.

- [ ] **Step 1: Write failing tests** in `main.test.ts`: defaults (`xSource 'window'` for a missing key with `xTimeline: true`, `'extension'` with `xTimeline: false` or an empty file), bad `xSource`/`xExtensionPort` values fall back, round trip of the new fields; with the fake host: `xGetPairing` returns the host value; `xSetSource {source:'chrome'}` rejects, `{source:'window'}` accepted and passes through; `xResetPairing` calls the host.
- [ ] **Step 2:** Run `npx vitest run test/main.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** settings, bridge cases and the `app.ts` wiring per Interfaces.
- [ ] **Step 4:** Run `npm test && npm run typecheck && npm run build`. Expected: PASS.
- [ ] **Step 5:** Commit `desktop: X source setting, pairing bridge and server wiring`.

### Task 5: Extension package and content script

**Files:**
- Create: `apps/extension/package.json`, `apps/extension/tsconfig.json`, `apps/extension/scripts/build.mjs`, `apps/extension/manifest.json`, `apps/extension/src/lib.ts`, `apps/extension/src/content.ts`, `apps/extension/test/lib.test.ts`, `apps/extension/test/content.test.ts`
- Modify: `.gitignore` entries only if `apps/extension/dist` isn't already ignored

**Interfaces:**
- Produces:
  - `package.json`: private, `"type": "module"`, scripts `build` (`node scripts/build.mjs`), `typecheck` (`tsc --noEmit -p tsconfig.json`), `test` (`vitest run`); devDependencies `esbuild`, `typescript`, `vitest`, `jsdom` at the same exact versions as `apps/desktop`, and `@types/chrome` pinned to the current exact version. Install with `npm install`.
  - `manifest.json` (MV3): name "Purrlor X timeline", version `0.1.0`, `permissions: ["storage", "alarms", "tabs"]`, `host_permissions: ["https://x.com/*", "https://twitter.com/*", "http://127.0.0.1/*"]`, `background: { service_worker: "worker.js", type: "module" }`, `options_ui: { page: "options.html", open_in_tab: true }`, one content script `{ matches: ["https://x.com/*", "https://twitter.com/*"], js: ["content.js"], run_at: "document_idle" }`. No other keys that grant access.
  - `lib.ts` (no `chrome` usage, fully testable): `EXT_VERSION`, `parsePairing(text)` (same rules as desktop Task 1), `isAllowedXUrl(url: string): boolean` (the allowed-hosts rule), `type Command` (same union as desktop `ExtCommand`), `readCommands(json: unknown): Command[]` (keeps only well-formed commands; an `openWindow` with a disallowed URL is dropped), `CONTENT_WINDOW_MS = 15_000`, `CONTENT_INTERVAL_MS = 2_000`, `CONTENT_MAX_SCROLLS = 3`, `RECHECK_MS = 60_000`.
  - `content.ts`: imports `readTimeline` from `../../desktop/src/shared/xDom` (one selector table; the build bundles it). Exports `createReader(deps: { doc: Document; loc: { pathname: string }; scrollBy(y: number): void; innerHeight: number; send(msg: { type: 'read'; status: string; posts: unknown[] }): void; isActive(): boolean })` returning `{ tick(): void }`; `tick` calls `readTimeline`, sends only when the result changed, scrolls one viewport while status is `ok` and fewer than 3 scrolls were done in this load, and does nothing when `isActive()` is false. The bottom of the file wires it to the real page: active flag from `chrome.storage.local` key `active` (not `storage.session`, which content scripts can't read by default; the worker sets it false at startup so a crash can't leave it on); ticks every 2 s for the first 15 s after load, then once every 60 s; sends with `chrome.runtime.sendMessage`. It never clicks, types or dispatches events.
  - `scripts/build.mjs`: esbuild bundles `src/worker.ts` to `dist/worker.js` (ESM), `src/content.ts` to `dist/content.js` (IIFE), `src/options.ts` to `dist/options.js` (IIFE), and copies `manifest.json` and `src/options.html` into `dist/`. (Worker and options files arrive in Task 6; the build tolerates their absence until then by skipping missing entries.)

- [ ] **Step 1: Write failing tests.** `lib.test.ts`: `parsePairing` accepts a valid code and rejects the same bad inputs as desktop (short token, uppercase, port 80, no prefix); `isAllowedXUrl` accepts `https://x.com/home`, `https://twitter.com/x`, rejects `http://x.com/`, `https://x.com.evil.com/`, `javascript:1`, `//x.com`; `readCommands` keeps `{type:'start'}` and a valid `openWindow`, drops `{type:'nuke'}`, an `openWindow` with `https://evil.com/`, a non-object entry, and returns `[]` for non-array input. `content.test.ts` (`// @vitest-environment jsdom`, using the desktop fixtures `apps/desktop/test/fixtures/x-home.html` and `x-login.html` read from disk): with the home fixture the first `tick` sends one `ok` read with 3 posts and scrolls once; a second identical tick sends nothing; after 3 scrolls it stops scrolling; the login fixture on `/i/flow/login` sends `signedOut` and never scrolls; `isActive()` false sends nothing; a thrown error inside `readTimeline` is swallowed and the next tick works; the module never calls `click` or `dispatchEvent` (spy on `Element.prototype.click` and `EventTarget.prototype.dispatchEvent`).
- [ ] **Step 2:** `cd apps/extension && npm install`, then `npx vitest run`. Expected: FAIL, modules missing.
- [ ] **Step 3: Implement** the files per Interfaces.
- [ ] **Step 4:** Run `npm test && npm run typecheck && npm run build`. Expected: PASS and `dist/content.js` plus `dist/manifest.json` exist (`dist` is git-ignored; confirm with `git status`).
- [ ] **Step 5:** Commit `extension: package, manifest and content script`.

### Task 6: Service worker and options page

**Files:**
- Create: `apps/extension/src/worker.ts`, `apps/extension/src/workerCore.ts`, `apps/extension/src/options.ts`, `apps/extension/src/options.html`, `apps/extension/test/workerCore.test.ts`

**Interfaces:**
- Consumes: Task 5 (`lib.ts`, the content script's messages and the `active` session flag).
- Produces:
  - `workerCore.ts` (no `chrome` global; everything through an injected `env`): `createWorker(env: { fetch: typeof fetch; getPairing(): Promise<{ port: number; token: string } | null>; setActive(on: boolean): Promise<void>; ensureTab(): Promise<void>; closeOwnedTab(): Promise<void>; reloadTab(): Promise<void>; openPopup(url: string): Promise<void>; now(): number })` returning `{ pollOnce(): Promise<void>; forwardRead(msg: { status: string; posts: unknown[] }): Promise<void>; hello(): Promise<void> }`. `pollOnce` does `GET http://127.0.0.1:<port>/v1/commands` with `Authorization: Bearer <token>` and runs each command from `readCommands`: `start` (`setActive(true)` then `ensureTab()`), `stop` (`setActive(false)` then `closeOwnedTab()`), `refresh` (`reloadTab()` only for a tab the extension opened itself, never the user's own), `openWindow` (re-checks `isAllowedXUrl`, then `openPopup`). With no pairing it does nothing. A network error or non-200 is swallowed (the caller retries). `forwardRead` POSTs `{status, posts}` to `/v1/read`; `hello` POSTs `{version: EXT_VERSION}` to `/v1/hello`. A 401 or 403 answer clears the stored pairing flag in `env` so the options page can show "paste a new code" (add `clearPairing(): Promise<void>` to `env` and call it).
  - `worker.ts`: wires the real `chrome` APIs. `ensureTab`: reuse an existing tab whose URL starts `https://x.com/home`, else `chrome.windows.create({ url, state: 'minimized', focused: false })` and remember its window and tab id in `chrome.storage.session` (worker only); at startup the worker sets `chrome.storage.local` key `active` to false; `closeOwnedTab` closes only that remembered window; `openPopup` is `chrome.windows.create({ url, type: 'popup', width: 520, height: 700 })`. A loop long-polls `pollOnce` forever with a 2 s pause after errors; `chrome.alarms` (every minute) restarts the loop and calls `hello`; `chrome.runtime.onMessage` accepts `{type:'read'}` only when `sender.tab?.url` passes `isAllowedXUrl`, then `forwardRead`.
  - `options.html` + `options.ts`: one text field and Save button for the pairing code (validated with `parsePairing`, stored in `chrome.storage.local` as `{ port, token }`), a line showing "Paired with Purrlor on port <port>" or "Not paired", and a short instruction ("In Purrlor: Settings → Desktop → Show my X timeline → Chrome extension, copy the code"). Text set with `textContent`, never `innerHTML`.

- [ ] **Step 1: Write failing tests** in `workerCore.test.ts` with a fake `env` and a fake `fetch`: a `start` command calls `setActive(true)` then `ensureTab()`; `stop` calls `setActive(false)` then `closeOwnedTab()`; `refresh` calls `reloadTab`; `openWindow` for `https://x.com/i/web/status/1` calls `openPopup` with it, while `javascript:alert(1)` and `https://evil.com/` never reach `openPopup` even if `fetch` returned them; requests carry the bearer header and the right URL; no pairing means `fetch` is never called; a 401 calls `clearPairing`; a thrown `fetch` is swallowed; `forwardRead` POSTs the JSON body to `/v1/read`; a malformed JSON body in the commands answer is ignored.
- [ ] **Step 2:** Run `npx vitest run test/workerCore.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the four files per Interfaces.
- [ ] **Step 4:** Run `npm test && npm run typecheck && npm run build`. Expected: PASS; `dist/` holds `worker.js`, `content.js`, `options.js`, `options.html`, `manifest.json`.
- [ ] **Step 5:** Commit `extension: service worker and pairing page`.

### Task 7: Web: statuses, source setting and pairing UI

**Files:**
- Modify: `apps/web/src/desktop/xTimeline.ts`, `apps/web/src/desktop/desktopBridge.ts`, `apps/web/src/features/feed/XTimelineView.tsx`, `apps/web/src/app/DesktopSettings.tsx`
- Test: `apps/web/src/desktop/xTimeline.test.ts`, `apps/web/src/features/feed/XTimelineView.test.tsx`, `apps/web/src/app/DesktopSettings.test.tsx`

**Interfaces:**
- Consumes: Task 4 bridge methods `xGetPairing`, `xSetSource`, `xResetPairing`.
- Produces:
  - `XStatus` gains `'extensionOffline'` in `desktop/xTimeline.ts` (and `STATUSES`).
  - `desktopBridge.ts`: `export type XSource = 'extension' | 'window'`; `export type XPairing = { source: XSource; code: string | null; connected: boolean }`.
  - `XTimelineView`: for `extensionOffline` shows `data-nu-role="x-extension-offline"` with "The Chrome extension isn't connected" and a hint "Open Settings → Desktop to pair it, or switch to the built-in window."; posts already cached still draw below it. For `signedOut` in the extension source the copy is "Log in to X in Chrome" (the view reads the source from `xGetPairing` once via a small `useXSource()` hook exported from `desktop/xTimeline.ts`, `XSource | null`, null while unknown); in the window source the existing copy stays.
  - `DesktopSettings`: under the X timeline checkbox, when it is ticked, a radio pair "Chrome extension (use your normal browser, works with passkeys)" and "Built-in window (username and password only)" (`data-nu-role="desktop-x-source-extension"` / `desktop-x-source-window`); choosing sends `xSetSource`. With the extension source: the pairing code in a read-only field with a Copy button (`desktop-x-pairing-code`), a "Reset pairing" button (`desktop-x-reset-pairing`, sends `xResetPairing`), a status line "Connected" or "Not connected" (`desktop-x-connected`), and 4 short numbered steps (install from `apps/extension/dist` via chrome://extensions, "Load unpacked"; open its options page; paste the code; open the Feed's X tab). `xGetPairing` is read when the panel opens and every 3 s while it is open (cleared on unmount).

- [ ] **Step 1: Write failing tests:** `readXPosts`/status handling accepts `extensionOffline` and still maps unknown values to `unreadable`; `XTimelineView` shows the extension-offline notice, keeps cached cards below it, and shows "Log in to X in Chrome" only for the extension source; `DesktopSettings` hides the source radios and pairing block while the checkbox is off, shows them when on, selecting "Built-in window" sends `xSetSource {source:'window'}` and hides the code, the code field shows the host's `code`, Copy writes it to the clipboard, Reset sends `xResetPairing`, the connected line follows the polled `connected` value (fake timers), and the poll stops after unmount.
- [ ] **Step 2:** Run `cd apps/web && npx vitest run src/desktop/xTimeline.test.ts src/features/feed/XTimelineView.test.tsx src/app/DesktopSettings.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4:** Run `npm run typecheck && npm run lint && npx vitest run && npx vite build`. Expected: PASS.
- [ ] **Step 5:** Commit `web: extension source, pairing and status in the X tab`.

### Task 8: Docs and the hands-on check

**Files:**
- Create: `apps/extension/README.md`
- Modify: `docs/x-timeline.md`, `apps/desktop/README.md` (bridge table: `xGetPairing`, `xSetSource`, `xResetPairing`, the `xSource` setting)

- [ ] **Step 1:** Write `apps/extension/README.md` (what it is, build with `npm run build`, install with Load unpacked from `apps/extension/dist`, pairing, permissions and why each is there, that it only reads and never clicks) and extend `docs/x-timeline.md` with an "Extension source" section: the protocol (routes, auth rules, commands, 60 s online rule), pairing code format, the two sources and the default rule, what the extension never does, the limits stated plainly (not verified in a real Chrome; hidden-tab throttling may stop X loading more posts; any local program holding the token can inject posts, bounded by `parseXPosts`; the token is stored in the desktop settings file in plain text; the extension is installed unpacked, no Web Store listing; Chrome, Edge and Brave only; reading x.com may be against X's terms) and an updated hands-on checklist (install, pair, sign in with a passkey in Chrome, open the X tab, minimized window keeps loading posts, Like opens a Chrome popup, kill the extension and see "isn't connected" within a minute and the default-browser fallback, Reset pairing invalidates the old code, switch to the built-in window and back).
- [ ] **Step 2:** Run all checks: desktop `npm run typecheck && npm test && npm run build`; web `npm run typecheck && npm run lint && npx vitest run && npx vite build`; extension `npm run typecheck && npm test && npm run build`. Expected: all PASS (e2e needs Docker and is not run).
- [ ] **Step 3:** Commit `docs: X timeline through the Chrome extension`.
