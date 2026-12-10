# X timeline in the desktop feed Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Show the user's own X home timeline as an "X" tab in the desktop app's Feed, read in a hidden window using their own X login, with Like, Reply, Repost, Open and New post done in a small X window.

**Architecture:** The Electron main process owns a hidden reader view (own session partition `persist:x`) whose preload script reads post `article` elements into plain data and sends it to the main process, which validates it and forwards it to the Purrlor page over the existing bridge. Actions open a compact window on the right x.com URL in the same partition; Purrlor never clicks anything on X. The web client draws the posts as Purrlor cards.

**Tech Stack:** Electron 44 (`apps/desktop`, esbuild bundles, vitest), React + jotai + vitest (`apps/web`), the bridge in `apps/desktop/src/main/bridge.ts` and `apps/web/src/desktop/desktopBridge.ts`.

**Spec:** `docs/superpowers/specs/2026-12-10-x-timeline-design.md`

## Global Constraints

- Desktop app only; off by default; no browser, Android or TUI behavior changes. In a browser the toggle and tab never render.
- Purrlor never performs an action on X: no scripted clicks, no calls to X's API, no intercepting X's requests. Action windows only load a URL; the user presses X's buttons.
- Nothing about X goes to Matrix, the homeserver, the token server or other users; no X credentials stored by Purrlor.
- X session partition is `persist:x`, never `persist:purrlor` (`PARTITION` in `apps/desktop/src/main/app.ts`).
- Cards follow `docs/embeds.md` rule 4: text as plain text (never HTML), images from `https:` URLs only.
- Allowed hosts for any X window: `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com`, `https:` only. Status ids match `^\d{1,25}$`.
- Promoted posts stay in the feed, labeled "Promoted"; they get an Open button only (no Like/Reply/Repost).
- Turning the switch off destroys the reader and any X windows, clears the `persist:x` storage and the web cache, and the tab disappears.
- Bridge method names are camelCase like the existing ones: `xGetState`, `xSetEnabled`, `xStart`, `xStop`, `xRefresh`, `xOpenLogin`, `xOpenAction`; event `xPosts`.
- Real X is never part of automated tests. Web checks per `CLAUDE.md`: `npm run typecheck`, `npm run lint`, `npx vitest run`, `npx vite build` in `apps/web`; desktop: `npm run typecheck`, `npm test`, `npm run build` in `apps/desktop`.

## Review Focus

1. Hostile or malformed post data from the reader (`javascript:` or `http:` image URL, 1 MB text, non-numeric id, `__proto__` keys): the validator drops or truncates it; a bad post never throws or reaches a card. (Tasks 1, 5)
2. X changes its markup and zero posts parse: the tab says "Couldn't read X, open it to check" with an Open X button, never a blank feed. (Tasks 3, 7)
3. Action ids and URLs that try to escape: `123/../../logout`, `https://evil.com/status/1`, `http://x.com/...`, `//x.com`. All rejected, no window opens. (Tasks 1, 4)
4. Switch turned off while the reader is mid-load or an action window is open: everything closes, the partition is cleared, no `xPosts` event arrives afterwards. (Task 4)
5. A saved "X" tab selection when the switch is off, or the page is in a browser: the feed falls back to Everyone instead of rendering nothing. (Task 7)

---

### Task 1: Shared X types, validation and URL rules (desktop)

**Files:**
- Create: `apps/desktop/src/shared/x.ts`
- Test: `apps/desktop/test/x.test.ts`

**Interfaces:**
- Produces:
  - `type XPost = { id: string; url: string; time: string | null; text: string; author: { name: string; handle: string; avatar: string | null }; images: string[]; counts: { replies: number; reposts: number; likes: number }; promoted: boolean }`
  - `type XStatus = 'off' | 'loading' | 'ok' | 'signedOut' | 'unreadable'`
  - `type XActionKind = 'like' | 'reply' | 'repost' | 'open' | 'compose'`
  - `const X_PARTITION = 'persist:x'`
  - `parseXPosts(raw: unknown): XPost[]`: keeps at most 50 posts; drops any entry that isn't an object or whose `id` fails `isStatusId`; text cut to 1000 chars; at most 4 images, each only if it parses as an `https:` URL and is ≤ 2048 chars; counts coerced to non-negative integers (else 0); `promoted` only when `=== true`; `url` is rebuilt as `https://x.com/i/web/status/<id>` (the reader's url is ignored); `time` kept only if `Date.parse` is finite, else null; author `name` ≤ 100, `handle` ≤ 50 with a leading `@` stripped.
  - `isStatusId(v: unknown): v is string`: string matching `^\d{1,25}$`.
  - `isXUrl(url: string): boolean`: parses; `https:` and host in the four allowed hosts.
  - `actionUrl(kind: XActionKind, id?: string): string | null`: `like`/`reply`/`repost`/`open` need a valid id and return `https://x.com/i/web/status/<id>`; `compose` returns `https://x.com/compose/post`; anything else null.

- [ ] **Step 1: Write the failing tests in `apps/desktop/test/x.test.ts`** (same style as `test/main.test.ts`): `parseXPosts` drops an entry with id `'12a'`; rebuilds `url` ignoring `https://evil.example/`; drops a `javascript:alert(1)` image and an `http://` image but keeps an `https://` one; truncates 5000-char text to 1000; caps 80 posts to 50; coerces `likes: -3` and `likes: '7'` to 0; `promoted: 'yes'` becomes false; non-array input returns `[]`; an object with `__proto__` key doesn't pollute. `isXUrl` accepts `https://x.com/home`, `https://twitter.com/x`, rejects `http://x.com/`, `https://x.com.evil.com/`, `https://evil.com/x.com`, `//x.com`, `javascript:1`. `actionUrl('like', '123/../../logout')` is null; `actionUrl('like', '123')` is `https://x.com/i/web/status/123`; `actionUrl('compose')` is `https://x.com/compose/post`; `actionUrl('reply')` (no id) is null.
- [ ] **Step 2:** Run `cd apps/desktop && npx vitest run test/x.test.ts`. Expected: FAIL, module not found.
- [ ] **Step 3: Implement `apps/desktop/src/shared/x.ts`** per the Interfaces block. Build each post into a fresh object (never spread the input).
- [ ] **Step 4:** Run `npx vitest run test/x.test.ts`. Expected: PASS.
- [ ] **Step 5:** `git add apps/desktop/src/shared/x.ts apps/desktop/test/x.test.ts && git commit -m "desktop: X post validation and URL rules"` (end the message with the Co-Authored-By line from the session's attribution reminder).

### Task 2: Setting and bridge methods (desktop)

**Files:**
- Modify: `apps/desktop/src/main/settings.ts`, `apps/desktop/src/main/bridge.ts`
- Test: `apps/desktop/test/main.test.ts`

**Interfaces:**
- Consumes: `XPost`, `XStatus`, `XActionKind`, `isStatusId` from Task 1.
- Produces:
  - `Settings.xTimeline: boolean`, default `false`, read as `bool(get('xTimeline', 'XTimeline'), false)`.
  - `BridgeSettings` gains `xTimeline: boolean`; `SETTINGS` set gains `'xTimeline'` (so `setSetting` can flip it, and the host does the clearing in Task 4).
  - `BridgeHost` gains: `xState(): { enabled: boolean; status: XStatus; posts: XPost[] }`, `xStart(): void`, `xStop(): void`, `xRefresh(): void`, `xOpenLogin(): void`, `xOpenAction(kind: XActionKind, id: string | null): boolean`.
  - `handleRequest` cases: `xGetState` returns `host.xState()`; `xStart`, `xStop`, `xRefresh`, `xOpenLogin` call the host and return null; `xOpenAction` takes `{ kind, id }`, throws `BridgeError('xOpenAction takes a kind and an id.')` when `kind` isn't one of the five or `id` is neither a valid status id nor (for `compose`) null/absent, returns `{ opened: host.xOpenAction(...) }`.

- [ ] **Step 1: Write failing tests** in `main.test.ts`: `defaults.xTimeline` is false and `parseSettings` round-trips `xTimeline: true`; the legacy-file expectation there gains `xTimeline: false`; with a fake `BridgeHost` (extend the existing fake in that file), `setSetting {name:'xTimeline', value:true}` is accepted; `xOpenAction {kind:'like', id:'12/3'}` rejects; `{kind:'compose'}` with no id is accepted; `{kind:'nuke', id:'1'}` rejects; `xGetState` returns the host's value.
- [ ] **Step 2:** Run `npx vitest run test/main.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the settings field and bridge cases as in Interfaces.
- [ ] **Step 4:** Run `npx vitest run test/main.test.ts && npm run typecheck`. Expected: tests PASS; typecheck fails only in `app.ts` (the host isn't implemented yet), which Task 4 fixes. To keep every commit green, add temporary no-op stubs for the six new host methods in `bridgeHost()` in `app.ts` now and replace them in Task 4.
- [ ] **Step 5:** Commit `desktop: xTimeline setting and bridge methods`.

### Task 3: The page reader (desktop preload)

**Files:**
- Create: `apps/desktop/src/shared/xDom.ts`, `apps/desktop/src/preload/xReader.ts`, `apps/desktop/test/fixtures/x-home.html`, `apps/desktop/test/fixtures/x-login.html`, `apps/desktop/test/xDom.test.ts`
- Modify: `apps/desktop/scripts/build.mjs`, `apps/desktop/package.json` (devDependency `jsdom`, same version `apps/web/package.json` uses, for the tests only)

**Interfaces:**
- Consumes: `XPost`, `XStatus`, `parseXPosts` from Task 1.
- Produces:
  - `readTimeline(doc: Document, loc: { pathname: string }): { status: 'ok' | 'signedOut' | 'unreadable'; posts: unknown[] }` in `xDom.ts`. `signedOut` when `loc.pathname` starts with `/i/flow/login`, `/login` or `/i/flow/signup`, or the page has no `[data-testid="primaryColumn"]` and a login link; `unreadable` when `primaryColumn` exists but zero `article[data-testid="tweet"]` parse; otherwise `ok`. All selectors live in one exported `SELECTORS` constant (tweet `article[data-testid="tweet"]`, text `[data-testid="tweetText"]`, name block `[data-testid="User-Name"]`, avatar `[data-testid="Tweet-User-Avatar"] img`, photos `[data-testid="tweetPhoto"] img`, counts `[data-testid="reply"]`, `[data-testid="retweet"]`, `[data-testid="like"]` (read the number from the `aria-label`), id from the `time` element's parent `a[href*="/status/"]`). A post is `promoted` when a leaf `span` inside the article has text exactly `Ad` or `Promoted`; a promoted article takes its id from any `/status/<digits>` link inside it and is dropped if it has none (ids must be digits).
  - `xReader.ts` (sandboxed preload, `ipcRenderer` only): after `DOMContentLoaded` and then every 2 s up to 15 s, runs `readTimeline` and sends `x:read` `{ status, posts }` whenever the result changes; scrolls the window by one viewport height at most 3 times per load to pull in more posts; never clicks or dispatches events on page elements.
- Build: add an esbuild entry for `src/preload/xReader.ts` to `dist/preload-x.js` (`external: ['electron']`) in `build.mjs`.

- [ ] **Step 1:** Create the two fixtures: `x-home.html` with a `primaryColumn` and three articles (a normal post with text and one photo and counts, a post with no text and two photos, a promoted one with an `Ad` span and a status link); `x-login.html` with a login form and no `primaryColumn`.
- [ ] **Step 2: Write failing tests** in `xDom.test.ts` (`// @vitest-environment jsdom`): home fixture gives `ok`, three posts, counts parsed (`"1,204 Likes"` becomes 1204 after `parseXPosts`), exactly one `promoted`; login fixture with pathname `/i/flow/login` gives `signedOut`; a document with `primaryColumn` and no articles gives `unreadable`; an article missing its text still yields a post with `text: ''`.
- [ ] **Step 3:** Run `npx vitest run test/xDom.test.ts`. Expected: FAIL.
- [ ] **Step 4: Implement** `xDom.ts` and `xReader.ts` per Interfaces and add the build entry.
- [ ] **Step 5:** Run `npx vitest run test/xDom.test.ts && npm run build`. Expected: PASS, and `dist/preload-x.js` exists.
- [ ] **Step 6:** Commit `desktop: read the X timeline from the page`.

### Task 4: Reader, login and action windows (desktop main)

**Files:**
- Create: `apps/desktop/src/main/xTimeline.ts`
- Modify: `apps/desktop/src/main/app.ts` (replace the Task 2 stubs; construct and dispose the controller; clear on off), `apps/desktop/src/main/index.ts` only if `web-contents-created` needs to allow the X contents
- Test: `apps/desktop/test/xTimeline.test.ts` for the pure parts

**Interfaces:**
- Consumes: Task 1 (`X_PARTITION`, `actionUrl`, `isXUrl`, `parseXPosts`), Task 3 (`dist/preload-x.js`, `x:read`), Task 2 (`BridgeHost` x methods).
- Produces: `class XTimeline` with constructor `(deps: { session: (partition: string) => Electron.Session; createReader: () => ReaderHandle; createWindow: (url: string, size: { width: number; height: number }) => WindowHandle; onChange: (state: { status: XStatus; posts: XPost[] }) => void })`, so the lifecycle can be tested with fakes. Methods: `start()`, `stop()`, `refresh()`, `openLogin()`, `openAction(kind, id): boolean`, `disable(): Promise<void>`, `state(): { status: XStatus; posts: XPost[] }`, `dispose()`.
- Behaviour:
  - `start()` creates the reader (a hidden `WebContentsView`/offscreen window with `preload: preload-x.js`, `partition: X_PARTITION`, `sandbox: true`, `contextIsolation: true`, muted audio) loading `https://x.com/home`, status `loading`; refreshes every 5 minutes while started. `stop()` destroys it and cancels the timer. Starting twice creates one reader.
  - Messages on `x:read` are accepted only from the reader's own webContents; `posts` pass through `parseXPosts`; `signedOut` or `unreadable` keeps the last good posts but changes status; `onChange` fires only when status or posts changed.
  - The reader and every X window: `will-navigate` and `setWindowOpenHandler` allow only `isXUrl` addresses; anything else is denied (external links open in the system browser through the existing `openExternal`).
  - `openLogin()` opens a visible 480x720 window on `https://x.com/i/flow/login`; when it navigates to a path starting `/home`, it closes and the reader refreshes. `xSetEnabled(true)` (the `setSetting` path) calls `openLogin()` only when the X partition has no `auth_token` cookie for `.x.com`.
  - `openAction(kind, id)` uses `actionUrl`; null means no window and returns false. Otherwise opens a 520x700 window with no menu in `X_PARTITION`, one per action (a second action closes the first), and refreshes the reader when it closes.
  - `disable()` stops the reader, closes login and action windows, ignores any later `x:read`, clears the partition (`clearStorageData()` and `clearCache()`), sets status `off` and posts `[]`.
  - In `app.ts`: `setSetting('xTimeline', false)` calls `disable()`; `onChange` posts the `xPosts` event `{ status, posts }` through `postEvent`; `dispose()` calls `xTimeline.dispose()`; `bridgeSettings()` includes `xTimeline`.

- [ ] **Step 1: Write failing tests** with fake deps: `start()` twice builds one reader; a read message from a different sender is ignored; posts with a bad id are dropped before `onChange`; `openAction('like', '123/../x')` returns false and opens no window; `openAction('like','123')` opens `https://x.com/i/web/status/123`; a second action closes the first; closing an action window triggers a refresh; after `disable()`, a late `x:read` produces no `onChange` and the partition's `clearStorageData` was called once; `signedOut` keeps the previous posts.
- [ ] **Step 2:** Run `npx vitest run test/xTimeline.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** `XTimeline` and wire it into `app.ts` per Interfaces.
- [ ] **Step 4:** Run `npm test && npm run typecheck && npm run build`. Expected: all PASS.
- [ ] **Step 5:** Commit `desktop: X reader, login and action windows`.

### Task 5: Web bridge wrapper and hook

**Files:**
- Create: `apps/web/src/desktop/xTimeline.ts`, `apps/web/src/desktop/xTimeline.test.ts`
- Modify: `apps/web/src/desktop/desktopBridge.ts` (add `xTimeline?: boolean` to `DesktopSettings`)

**Interfaces:**
- Consumes: bridge methods and `xPosts` event from Tasks 2 and 4.
- Produces (same shapes as Task 1, redeclared here because web and desktop share no code): `type XPost`, `type XStatus`, `type XActionKind`; `readXPosts(raw: unknown): XPost[]` with the same rules as `parseXPosts` (≤ 50 posts, text ≤ 1000, `https:` images only, `url` rebuilt as `https://x.com/i/web/status/<id>`); `useXTimeline(enabled: boolean): { status: XStatus; posts: XPost[]; refresh(): void; openAction(kind: XActionKind, id?: string): void; openLogin(): void }`, which does nothing and returns `{ status: 'off', posts: [] }` when `desktopBridge()` is null or `enabled` is false; otherwise sends `xStart` on mount and `xStop` on unmount, loads `xGetState`, subscribes to `xPosts`, and caches posts for the session in a module variable (not `localStorage`).
- Also export `useXEnabled(): boolean` (false with no bridge; otherwise the `xTimeline` value from `getInfo`, kept current by the `settings` event) and `clearXCache(): void`, called when the switch goes off.

- [ ] **Step 1: Write failing tests** (vitest, a fake bridge injected by mocking `./desktopBridge`): `readXPosts` drops `http:` images and bad ids and rebuilds the url; the hook sends `xStart` once on mount and `xStop` on unmount; with no bridge it never calls anything and reports `off`; an `xPosts` event updates the posts; `clearXCache()` empties the cache.
- [ ] **Step 2:** Run `cd apps/web && npx vitest run src/desktop/xTimeline.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4:** Run the same test. Expected: PASS.
- [ ] **Step 5:** Commit `web: X timeline bridge hook`.

### Task 6: Settings toggle

**Files:**
- Modify: `apps/web/src/app/DesktopSettings.tsx`
- Create: `apps/web/src/app/DesktopSettings.test.tsx` (or extend an existing test if one covers this file)

**Interfaces:**
- Consumes: `DesktopSettings.xTimeline`, `setSetting` with name `xTimeline`, `clearXCache` (Task 5).
- Produces: a checkbox `data-nu-role="desktop-x-timeline"` labelled "Show my X timeline in the Feed", with the hint: "Purrlor opens x.com in a hidden window on this PC with your own X login and shows the posts here. Nothing goes to Purrlor's servers. Turning it off signs this out of X in Purrlor." Turning it on calls `setSetting` (the app opens the X login window if needed); turning it off calls `setSetting` then `clearXCache()`.

- [ ] **Step 1: Write failing test:** renders the checkbox from a fake `getInfo` with `xTimeline: false`; ticking it sends `setSetting {name:'xTimeline', value:true}`; unticking sends false and empties the cache; without a bridge the component renders nothing.
- [ ] **Step 2:** Run the test. Expected: FAIL.
- [ ] **Step 3: Implement** the checkbox in the existing `set` flow, after the close-to-tray field.
- [ ] **Step 4:** Run the test. Expected: PASS.
- [ ] **Step 5:** Commit `web: desktop setting for the X timeline`.

### Task 7: The X tab, cards and actions

**Files:**
- Create: `apps/web/src/features/feed/XTimelineView.tsx`, `apps/web/src/features/feed/XPostCard.tsx`, `apps/web/src/features/feed/XTimeline.css`, tests `XPostCard.test.tsx` and `XTimelineView.test.tsx` beside them
- Modify: `apps/web/src/app/state/selection.ts` (`SocialView` gains `'x'`), `apps/web/src/features/feed/GlobalFeedView.tsx` (`TITLES.x = { title: 'X', icon: 'globe' }`; tab button and body), `apps/web/src/features/feed/SocialNav.tsx` (row), `apps/web/src/app/state/selection.test.ts` if it enumerates views

**Interfaces:**
- Consumes: `useXTimeline`, `XPost`, `XStatus` (Task 5); `desktopBridge()`; the setting from `getInfo` (read once through a small `useXEnabled(): boolean` exported from `desktop/xTimeline.ts`, listening to the `settings` event, false with no bridge).
- Produces:
  - `XPostCard({ post, onAction }: { post: XPost; onAction(kind: XActionKind, id: string): void })`: author name and `@handle`, relative time, text as plain text (React text node, no HTML), up to 4 images in a grid with `loading="lazy"` and `referrerPolicy="no-referrer"`, counts line, buttons Like, Reply, Repost, Open (`data-nu-role="x-like"` etc.); when `post.promoted`, a "Promoted" label and only the Open button.
  - `XTimelineView({ hidden }: { hidden: boolean })`: header row with a refresh button and a "New post" button (`onAction('compose')`); status copy: `loading` shows skeletons (`PostSkeletons`), `signedOut` shows "Log in to X to see your timeline" with a Log in button (`openLogin`), `unreadable` shows "Couldn't read X, open it to check" with an Open X button (`openLogin`), `ok` with zero posts shows "Nothing on your X timeline yet". The hook is mounted only while the tab is the selected view and not `hidden`.
  - In `GlobalFeedView` and `SocialNav` the X tab/row appear only when `useXEnabled()` is true. A `useEffect` resets the view to `'everyone'` when `tab === 'x'` and the setting is off or there is no bridge. Search and the composer are not shown on the X tab.

- [ ] **Step 1: Write failing tests:** `XPostCard` renders text containing `<img src=x onerror=alert(1)>` as literal text (no element created); a promoted card shows "Promoted" and only the Open button; the Like button calls `onAction('like', id)`. `XTimelineView` shows the signed-out, unreadable and empty messages for each status; "Log in" calls `openLogin`; the New post button calls `openAction('compose')`. In `GlobalFeedView` (existing render-test style in `src/demo/demoRender.test.tsx`), with `useXEnabled` false the X tab is absent and `socialView: 'x'` renders the Everyone feed.
- [ ] **Step 2:** Run `npx vitest run src/features/feed/XPostCard.test.tsx src/features/feed/XTimelineView.test.tsx src/demo/demoRender.test.tsx`. Expected: FAIL.
- [ ] **Step 3: Implement** the components, the new `SocialView` value and the tab/row/fallback wiring. Reuse existing `nu-feed__tab`, button and skeleton classes; new CSS in `XTimeline.css` using the same custom properties as `PostCard`/`FeedView.css`.
- [ ] **Step 4:** Run the same tests, then `npm run typecheck && npm run lint && npx vitest run && npx vite build`. Expected: all PASS.
- [ ] **Step 5:** Commit `web: X tab in the feed`.

### Task 8: Docs and the hands-on check

**Files:**
- Create: `docs/x-timeline.md`
- Modify: `apps/desktop/README.md` ("The bridge" section: the seven methods and `xPosts`)

- [ ] **Step 1:** Write `docs/x-timeline.md` (short): what it does, that it is desktop-only and client-side, the bridge methods and event, the post shape, the selector table location (`SELECTORS` in `apps/desktop/src/shared/xDom.ts`) and how to fix it when X changes its markup, and the plain note that reading x.com's page may be against X's terms so the switch is off by default and says what it does.
- [ ] **Step 2:** Run all checks: `cd apps/desktop && npm run typecheck && npm test && npm run build`; `cd apps/web && npm run typecheck && npm run lint && npx vitest run && npx vite build`. Expected: all PASS.
- [ ] **Step 3: Hands-on (needs a real X login and a display, so the user does it, or this session with the built-in browser cannot):** `cd apps/desktop && npm start`; in Settings → Desktop tick "Show my X timeline"; the X login window opens, log in; Feed shows an X tab with posts; Like opens a small X window on that post and, after closing it, the card's count refreshes; New post opens the compose window; unticking removes the tab and a re-tick asks for login again. Record what you saw in the final report; if it could not be run, say so.
- [ ] **Step 4:** Commit `docs: X timeline`.
