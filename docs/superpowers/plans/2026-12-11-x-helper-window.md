# X helper window (one puppeted tab, load more) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Chrome extension reads X only in one helper tab it owns, Purrlor's view (Timeline or Notifications) decides which of two X addresses that tab shows, and reaching the end of a Purrlor list asks the helper to scroll once so X loads more.

**Architecture:** The worker owns at most one tab (in a window it created). The second notifications tab is removed. `startNotifications` / `stopNotifications` navigate the owned tab between `x.com/notifications` and `x.com/home`. A new `loadMore` command (web sentinel → bridge `xLoadMore` → desktop rate limit → extension command → worker rate limit → `{type:'scrollMore'}` to the owned tab) makes the content script scroll once. The content script never scrolls without a one-scroll credit from the worker.

**Tech Stack:** TypeScript; Chrome MV3 extension (`apps/extension`, vitest); Electron main (`apps/desktop`, vitest); React web (`apps/web`, vitest + testing-library).

**Spec:** `docs/superpowers/specs/2026-12-11-x-helper-window-design.md` (read it first; also the two earlier specs it builds on).

## Global Constraints

- The extension only reads the DOM and calls `window.scrollBy`; it never clicks, types, dispatches events or calls X's API. A scroll happens only when the content script holds a credit sent by the worker to the owned tab (`{type:'reread', scroll:true}` after a load, or `{type:'scrollMore'}`); each credit is exactly one `window.scrollBy(0, innerHeight)` and credits do not stack past 1.
- Manifest permissions stay exactly `storage` and `alarms` (hosts `https://x.com/*`, `https://twitter.com/*`, `http://127.0.0.1/*`).
- The worker never reads, scrolls, reloads, navigates or closes a tab the user opened. It owns a tab only while it exists, is in the window the worker created, and shows an allowed X URL; otherwise it forgets it and never touches it. It never reuses a user's `x.com/home` tab (the old "reuse" path is deleted).
- The only addresses the worker ever navigates its tab to are `https://x.com/home` and `https://x.com/notifications`.
- Allowed X hosts: `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com` over https. Nothing about X goes to Matrix or any server. Purrlor never posts to X for the user.
- Load more: the desktop drops a `loadMore` that arrives less than 3000 ms after the last one it sent (dropped, not queued); the worker enforces the same 3000 ms again before it scrolls.
- The helper window style (small unfocused popup by default, or minimized) stays as on the options page.
- Commit messages end with `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`.

## Review Focus

1. A user's own `x.com/home` or `x.com/notifications` tab (even the only X tab open): never read into Purrlor, scrolled, reloaded, navigated or closed (T2, T3 tests with such tabs).
2. A burst of `loadMore` commands (or a web list shorter than the viewport that keeps the sentinel visible): at most one scroll per 3 s, and the web stops asking after a request that added nothing until the list changes (T3, T5 tests).
3. Switching view while the helper tab is still loading, or twice quickly: the owned tab is navigated at most to the two fixed URLs, never forgotten and left open, and `stop` still closes it (T2, T3).
4. After a worker restart or reconnect: the desktop's re-sent `startNotifications` puts the helper back on notifications, and a leftover owned helper tab/window is closed at boot (T3).
5. A sign-in page in the helper: shown as signed out in the view that is active (timeline or notifications), never navigated away from by the worker (T3).

---

### Task 1: Scroll credits and the `loadMore` command (extension lib + content script)

**Files:**
- Modify: `apps/extension/src/lib.ts`, `apps/extension/src/content.ts`
- Test: `apps/extension/test/lib.test.ts`, `apps/extension/test/content.test.ts`

**Interfaces:**
- Produces (lib): `Command` gains `{ type: 'loadMore' }`, accepted by `readCommands`. Remove `CONTENT_MAX_SCROLLS`. Add `export const SCROLL_GAP_MS = 3000`.
- Produces (content): `Reader.reread(opts?: { scroll?: boolean })` (the old `notifications` option is removed) and a new `Reader.scrollMore(): void`. Both grant one scroll credit (never more than 1 held). Wire messages: `{type:'reread', scroll?: true}` and `{type:'scrollMore'}`, accepted only when `sender.id === chrome.runtime.id`.

- [ ] **Step 1: Write failing tests.** lib: `readCommands([{type:'loadMore'}, {type:'loadMore', url:'x'}])` returns two `{type:'loadMore'}` with no extra fields. content: (a) a ready `/home` page with `ok` status does NOT scroll on `start()` or on plain `reread()`; (b) `reread({scroll:true})` scrolls exactly once even if called three times before the next tick; (c) `scrollMore()` scrolls once, then a further tick does not scroll; (d) a credit granted while the page status is not `ok` is kept until an `ok` tick, then used once; (e) a `/notifications` page behaves identically (no separate `notifOwned` flag); (f) `scrollMore()` restarts the fast tick window so the new rows are read within 2 s.
- [ ] **Step 2: Run them, confirm they fail** (`apps/extension`: `npx vitest run test/lib.test.ts test/content.test.ts`).
- [ ] **Step 3: Implement** in `content.ts`: replace `scrolls` / `notifOwned` with `let credit = 0`; `tick()` scrolls and sets `credit = 0` when `status === 'ok' && credit > 0`; `reread({scroll})` sets `credit = 1` when `scroll === true`; `scrollMore()` sets `credit = 1`, clears `last`, calls `tick()` and restarts the fast window. Update the message listener (`reread` with `scroll === true`, `scrollMore`) and the header comment (scrolls only on a worker credit).
- [ ] **Step 4: Run the two test files, then the whole extension suite and typecheck; confirm green.**
- [ ] **Step 5: Commit** (`extension: scroll only on a worker credit; add the loadMore command`).

### Task 2: One owned helper tab (extension tabs.ts)

**Files:**
- Modify: `apps/extension/src/tabs.ts`
- Test: `apps/extension/test/tabs.test.ts`

**Interfaces:**
- Consumes: `TabsApi` as it is today (including `windowStyle`, `minimizeWindow`; `createTab` is no longer used and is removed from `TabsApi`).
- Produces (from `createTabs`): `ensureTab(): Promise<boolean>` (true when the tab was just loaded); `showNotifications(): Promise<void>` (ensure the owned tab, navigate it to `NOTIFICATIONS_URL` unless it already shows a notifications path, wait for load); `showHome(): Promise<void>` (the same for `HOME_URL`); `reloadTab()` (reloads the owned tab when it shows `/home` or a notifications path, else navigates to `HOME_URL`); `rereadTab(opts?: { scroll?: boolean })` (sends `{type:'reread', scroll?:true}`); `scrollMore(): Promise<boolean>` (sends `{type:'scrollMore'}` to the owned tab only, true when sent); `chosenTabId()`, `ownsTab()`, `closeOwnedTab()`, popups and `tabRemoved`/`windowRemoved` as today. All `*Notifications*` functions and `storedNotificationsTab` are deleted, along with `chooseTab`'s use for reuse (a user's tab is never chosen; `Chosen.windowId` is now always a number).

- [ ] **Step 1: Write failing tests** (rewrite the notifications-tab and reuse tests): (a) with a user's `x.com/home` tab present and nothing owned, `ensureTab()` creates the helper window (and never calls `sendMessage`, `reload`, `navigate`, `removeTab` on the user's tab id); (b) `showNotifications()` navigates only the owned tab to `NOTIFICATIONS_URL` and resolves after load; called while already on `/notifications/mentions` it does not navigate; `showHome()` mirrors it; (c) navigating while the owned tab was adopted by the user (moved to another window) or shows a non-X URL forgets it and opens a new helper instead of navigating; (d) a tab with `url: ''` and an X `pendingUrl` stays owned; (e) `reloadTab()` reloads on `/home` and on `/notifications`, and navigates a tab on `/i/flow/login` or `/search` to `HOME_URL`; (f) `scrollMore()` returns false and sends nothing when nothing is owned or the owned tab was released, and sends exactly one message to the owned tab otherwise; (g) `closeOwnedTab()` removes only the owned tab.
- [ ] **Step 2: Run `npx vitest run test/tabs.test.ts`, confirm the new tests fail for the stated reasons.**
- [ ] **Step 3: Implement** in `tabs.ts`, deleting the notifications-tab code (`getNotif`, `setNotif`, `ownedNotif`, `wandered`, `goNotifications`, `openNotifications`, `ensureNotificationsTab`, `reloadNotificationsTab`, `closeNotificationsTab`, `rereadNotifications`, `NOTIFICATIONS_KEY`, `storedNotificationsTab`, `notificationsTabId`). Keep `openHelperWindow`, `stillOwnedIn`, the popup code and the cache/race protections around `getChosen`/`setChosen`.
- [ ] **Step 4: Run the tabs tests green** (the extension typecheck will fail until Task 3; that is expected, say so in the report).
- [ ] **Step 5: Commit** (`extension: one owned helper tab, puppeted between /home and /notifications`).

### Task 3: Worker commands, routing and wiring (extension workerCore + worker + options)

**Files:**
- Modify: `apps/extension/src/workerCore.ts`, `apps/extension/src/worker.ts`, `apps/extension/src/options.html`
- Test: `apps/extension/test/workerCore.test.ts`

**Interfaces:**
- Consumes: Task 1 (`Command`, `SCROLL_GAP_MS`) and Task 2 (`showNotifications`, `showHome`, `rereadTab({scroll})`, `scrollMore`, `chosenTabId`, `ownsTab`, `ensureTab`, `reloadTab`, `closeOwnedTab`). Remove every use of the deleted notifications-tab env functions.
- Produces: the worker keeps a `view: 'home' | 'notifications'` (memory only, `'home'` after any stop/restart) and behaves as follows.
  - `start`: as today, then `rereadTab({scroll:true})`.
  - `refresh`: `ensureTab`, `reloadTab` unless just loaded, then `rereadTab({scroll:true})`.
  - `startNotifications` (only when active): `view='notifications'`, `showNotifications()`, stale-generation check like `start`, then `rereadTab({scroll:true})`.
  - `stopNotifications`: `view='home'`, `showHome()` (only when a tab is owned), then `rereadTab({scroll:true})`.
  - `loadMore` (only when active): drop it when `env.now() - lastScroll < SCROLL_GAP_MS`, else set `lastScroll` and call `env.scrollMore()`.
  - `stop`/`switchOff`/pairing change/boot: close the owned tab (as today), `view='home'`.
  - `handleMessage`: a read counts only from the owned tab (`chosenTabId()`), never from another tab. With `view==='notifications'` and a path that is a notifications path, a `kind:'notifications'` read is forwarded as notifications; with `view==='home'`, a timeline read is forwarded as a timeline read. A `signedOut` read from the owned tab is forwarded in the active view's shape (notifications: `{kind:'notifications',status:'signedOut',items:[]}`). Reads whose shape does not match the active view are dropped.
  - `worker.ts` wires the new env names, drops the removed ones, and the options page text drops "second tab" wording and says the helper window is always used.

- [ ] **Step 1: Write failing tests** with the existing worker fakes: each command's env calls in order; `loadMore` ignored when inactive, when offline-stopped, and when called twice inside 3000 ms (use the fake clock), and sent again after 3000 ms; a user's tab id sending reads is ignored in both views; a read of the wrong shape for the active view is dropped; `signedOut` forwarding in both views; `startNotifications` interrupted by a pairing change calls `switchOff` and leaves no owned tab (stale-generation test as for `start`); `view` is `home` again after `stop`; the unread `notificationCount` still passes through for timeline reads.
- [ ] **Step 2: Run `npx vitest run test/workerCore.test.ts`, confirm failures.**
- [ ] **Step 3: Implement** in `workerCore.ts` and `worker.ts` (wire `tabs.showNotifications`, `tabs.showHome`, `tabs.scrollMore`; remove `tabs.*Notifications*` wiring and the boot-time notifications cleanup; keep the boot-time `closeOwnedTab`).
- [ ] **Step 4: In `apps/extension` run typecheck, the full vitest suite and the build; confirm `dist/manifest.json` permissions are exactly `["storage","alarms"]`.**
- [ ] **Step 5: Commit** (`extension: puppet the helper tab from the worker; load more with a rate limit`).

### Task 4: Desktop `loadMore` (desktop shared, controller, bridge)

**Files:**
- Modify: `apps/desktop/src/shared/xExtension.ts`, `apps/desktop/src/main/xTimeline.ts`, `apps/desktop/src/main/bridge.ts`, `apps/desktop/src/main/app.ts` (only if a host line is needed)
- Test: `apps/desktop/test/xTimeline.test.ts`, `apps/desktop/test/bridge.test.ts` (and `xExtension.test.ts` if `ExtCommand` is validated there)

**Interfaces:**
- Consumes: the extension command shape from Task 1 (`{type:'loadMore'}`).
- Produces: `ExtCommand` gains `{ type: 'loadMore' }`; `XTimeline.loadMore(kind: 'timeline' | 'notifications'): boolean` (true when a command was sent); bridge method `xLoadMore` taking `{ kind: 'timeline' | 'notifications' }` (anything else is an error "xLoadMore takes a kind.") and returning `{ sent: boolean }`.
- Rules in `loadMore`: only on the extension source; `kind==='timeline'` needs the timeline started and notifications not started; `kind==='notifications'` needs notifications started; drop when less than 3000 ms (injectable clock, same `now` the controller already uses) since the last sent one; drop when the extension is offline (`CommandQueue.push` false). The last-sent time resets on `stop`/`disable`/`restart`.

- [ ] **Step 1: Write failing tests:** each rule above, including a second call within 3000 ms (false, nothing sent), after 3000 ms (true), the wrong kind for the active view (false), the window source (false), offline (false); bridge: `xLoadMore` with a bad or missing kind throws the error text, with a good kind returns `{sent}`.
- [ ] **Step 2: Run the desktop tests, confirm they fail.**
- [ ] **Step 3: Implement** as described.
- [ ] **Step 4: Run desktop typecheck, `npx vitest run`, build; green.**
- [ ] **Step 5: Commit** (`desktop: loadMore command and bridge method`).

### Task 5: Web "load more" sentinel (apps/web)

**Files:**
- Modify: `apps/web/src/desktop/xTimeline.ts`, `apps/web/src/features/feed/XTimelineView.tsx`, `apps/web/src/features/feed/XNotificationsView.tsx` (and their CSS if the sentinel needs a class)
- Test: `apps/web/src/desktop/xTimeline.test.ts`, `apps/web/src/features/feed/XTimelineView.test.tsx`, `apps/web/src/features/feed/XNotificationsView.test.tsx`

**Interfaces:**
- Consumes: bridge method `xLoadMore` (Task 4).
- Produces: `loadMoreX(kind: 'timeline' | 'notifications'): Promise<boolean>` in `desktop/xTimeline.ts` (false without a bridge or on error; never throws) and a hook `useLoadMore(kind, itemCount, active): RefObject<HTMLDivElement>` in the same module returning the ref to put on a sentinel `<div data-nu-role="x-load-more">` after the last card.
- Behaviour of the hook: when the sentinel intersects (IntersectionObserver) and `active`, call `loadMoreX` once; do not call again until `itemCount` has changed or 30 s have passed; if a call returned false, retry only after the same wait. Disconnect the observer on unmount or when `active` is false. A list with zero items never calls it.

- [ ] **Step 1: Write failing tests** (mock `IntersectionObserver` and the bridge): intersecting calls `xLoadMore` with the right kind once; a second intersection with the same `itemCount` before 30 s does not; after `itemCount` grows it can call again; inactive (view hidden) never calls; unmount disconnects; empty list never calls; `loadMoreX` returns false without a bridge and when the bridge rejects.
- [ ] **Step 2: Run, confirm failures.**
- [ ] **Step 3: Implement** the wrapper, the hook (guard the observer for environments without `IntersectionObserver`: then do nothing), and mount the sentinel in both views.
- [ ] **Step 4: Run web typecheck, lint, `npx vitest run`, `npx vite build`; green.**
- [ ] **Step 5: Commit** (`web: ask the helper for more when a list reaches its end`).

### Task 6: Docs and final checks

**Files:**
- Modify: `docs/x-timeline.md`, `apps/extension/README.md`, `apps/desktop/README.md`

- [ ] **Step 1: Update the docs** to match the design: one helper tab always, the user's own X tabs are never read, scrolled, reloaded or closed; the helper window style option; view switching navigates only to `/home` and `/notifications`; the timeline pauses while Notifications shows; "load more" (one scroll per request, 3 s limits on both sides, credits, nothing scrolls without one); remove every statement about the second notifications tab, reuse of the user's tab and the "3 scrolls per load" rule; new hands-on checklist steps: switch view and watch the single helper window follow; scroll to the end of the Purrlor list and see more posts arrive; confirm a user's own X tab is untouched.
- [ ] **Step 2: Run every package's checks and report real output:** desktop (typecheck, vitest, build); extension (typecheck, vitest, build, manifest permissions exactly `["storage","alarms"]`); web (typecheck, lint, vitest run, vite build). Docker e2e is not run; say so.
- [ ] **Step 3: Commit** (`docs: the helper window and load more`).
