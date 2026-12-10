# X notifications and the cross-poster Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an X notifications list (with an unread count) to the Feed's X tab, and a cross-poster in Purrlor's own post box that drafts the same text on X for the user to post.

**Architecture:** Compose drafts reuse the existing action window with X's `intent/post?text=` page; media help is a web-only panel (clipboard for photos, a note for the rest), so no bytes cross the bridge. Notifications are read by the Chrome extension from a second tab it owns (same ownership rules as the first), sent over the existing `POST /v1/read` with a `kind: 'notifications'` body, validated by the desktop like posts are, and shown by a new view in the X tab.

**Tech Stack:** TypeScript, Electron main process (apps/desktop), Chrome MV3 extension (apps/extension), React + vitest (apps/web). Same suites as the rest of the branch.

**Spec:** `docs/superpowers/specs/2026-12-10-x-notifications-crosspost-design.md`. Read `docs/x-timeline.md` too: it holds the rules this extends.

## Global Constraints

- Purrlor never posts to X, clicks, types, dispatches events, fills a compose box or attaches a file on an X page. The extension only reads the DOM and calls `window.scrollBy` (at most 3 scrolls per load).
- The extension's manifest permissions stay exactly `storage` and `alarms`. No `tabs`, no new host permissions.
- The extension never reloads, navigates or closes a tab the user opened. A tab it created is its own only while it exists, is still in the window the worker created, and shows an allowed X URL; otherwise it is released and never touched. This holds for the new notifications tab too, and the notifications tab is never a user's tab.
- Allowed X hosts only: `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com`, over https. Status ids match `^\d{1,25}$`. Action URLs are rebuilt from validated ids, never taken from the page.
- Plain text only, images https only, nothing about X goes to Matrix, the homeserver, the token server or other users, no X credentials stored. Feature stays off by default.
- Extension commands stay `start | stop | refresh | openWindow` plus the two new ones; the local server keeps its authorization rules and 1 MB body cap.
- Compose and draft windows are never auto-closed; the intent auto-close rule is unchanged.
- Commit trailer: `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`. Checks per package: desktop `npm run typecheck && npm test && npm run build`, extension `npm run typecheck && npx vitest run && npm run build`, web `npm run typecheck && npm run lint && npx vitest run`.
- Names: the feed already has a Purrlor "notifications" tab. Everything for X's list is named `xNotifications` / `XNotification` so the two never collide.

## Review Focus

- A hostile or broken notifications payload (wrong types, 10 000 items, huge text, `javascript:` or non-https avatars, a post id like `1/../x`): the desktop must drop or bound it, never throw, never render an unsafe link.
- X changing its markup so the notifications page has zero readable items: the view must say it couldn't read X notifications, never show an empty "nothing new" list.
- A draft text containing `&`, `#`, `%`, newlines, emoji or more than 1000 characters: the intent URL must carry it intact (percent-encoded) up to the cap and never gain extra query parameters.
- Leaving the Notifications view (or switching the feature off, or Chrome moving the tab to another window) while the notifications tab is loading: the tab is closed or released and nothing touches a user's tab.
- `X draft only` when the draft window can't open (extension offline and no default browser, or a bridge error): the post box must keep the user's text and media instead of clearing, and `Purrlor + X draft` must still post to Purrlor.

---

### Task 1: Compose with text, and a notifications page action

**Files:**
- Modify: `apps/desktop/src/shared/x.ts` (`XActionKind`, `actionUrl`, new `X_DRAFT_MAX`)
- Modify: `apps/desktop/src/main/bridge.ts` (`BridgeHost.xOpenAction`, `X_ACTIONS`, the `xOpenAction` case)
- Modify: `apps/desktop/src/main/xTimeline.ts` (`openAction`), `apps/desktop/src/main/app.ts` (the `xOpenAction` host line)
- Modify: `apps/extension/src/lib.ts` (`XActionKind`, `ACTION_KINDS`)
- Modify: `apps/web/src/desktop/xTimeline.ts` (`XActionKind`, `openAction`, new `openXDraft`)
- Test: `apps/desktop/test/x.test.ts`, `apps/desktop/test/xTimeline.test.ts`, `apps/desktop/test/main.test.ts`, `apps/extension/test/lib.test.ts`, `apps/web/src/desktop/xTimeline.test.ts`

**Interfaces:**
- Produces:
  - `export const X_DRAFT_MAX = 1000` (desktop shared/x.ts)
  - `actionUrl(kind: XActionKind, id?: string, text?: string): string | null`. `compose` with a non-blank `text` returns `https://x.com/intent/post?text=<encodeURIComponent(text.slice(0, X_DRAFT_MAX))>`; `compose` without text stays `https://x.com/compose/post`; a new kind `'notifications'` returns `https://x.com/notifications` and needs no id; every other kind ignores `text`.
  - `XActionKind` gains `'notifications'` in the desktop, extension (`ACTION_KINDS` too), web and bridge `X_ACTIONS` copies.
  - `BridgeHost.xOpenAction(kind: XActionKind, id: string | null, text?: string): boolean`; `XTimeline.openAction(kind, id?, text?)`.
  - Web: `useXTimeline(...).openAction(kind: XActionKind, id?: string, text?: string): void` and `export async function openXDraft(text: string): Promise<boolean>` (true only when the bridge answered `{ opened: true }`; false in a browser or on any error).

- [ ] **Step 1: Write the failing tests.** Desktop `actionUrl`: compose with text `a&b #c 100%\nnew` equals `https://x.com/intent/post?text=a%26b%20%23c%20100%25%0Anew`; compose with `'   '` and with no text is `https://x.com/compose/post`; text of 1500 characters is cut to `X_DRAFT_MAX` before encoding; `actionUrl('like','1','ignored')` has no `text`; `actionUrl('notifications')` is `https://x.com/notifications`; every result passes `isXUrl` and parses with `new URL(...).searchParams.keys()` equal to `['text']` for a draft whose text contains `&x=1`. Bridge (`main.test.ts`): `xOpenAction` with `{kind:'compose', id:null, text:'hi'}` calls the host with `('compose', null, 'hi')`; `{kind:'compose', id:null, text: 5}` and a `text` longer than 5000 characters throw `BridgeError`; `{kind:'notifications', id:null}` is accepted; `{kind:'like', id:null}` still throws. `XTimeline.openAction('compose', null, 'hi')` sends `{type:'openWindow', url:'https://x.com/intent/post?text=hi', kind:'compose'}` (extension source) and `createWindow` gets that URL (window source). Extension `readCommands` keeps an `openWindow` with `kind: 'notifications'` and drops an unknown kind. Web: `openXDraft` sends `xOpenAction` with `{kind:'compose', id:null, text}` and resolves true/false from `opened`; resolves false with no bridge.
- [ ] **Step 2: Run them and see them fail** (`npx vitest run` in each package).
- [ ] **Step 3: Implement** the signatures above. The bridge accepts `text` only as a string of at most 5000 characters and passes it only for `compose`. `openAction` in the web hook includes `text` in the request only when it is a string.
- [ ] **Step 4: Run each package's checks** (Global Constraints) and expect all green.
- [ ] **Step 5: Commit** (`x timeline: compose drafts with text, notifications page action`).

### Task 2: The draft helpers in the web app

**Files:**
- Create: `apps/web/src/features/feed/xDraft.ts`
- Test: `apps/web/src/features/feed/xDraft.test.ts`

**Interfaces:**
- Consumes: `postLink` (`matrix/publicWeb.ts`), `PreparedMedia` (`matrix/postMedia.ts`).
- Produces:
  - `export const X_POST_LIMIT = 280` and `export const X_LINK_LENGTH = 23`
  - `xDraftLength(text: string): number`: counts code points, with every `https?://\S+` run counted as `X_LINK_LENGTH`.
  - `buildXDraftText(body: string, link: string | null): string`: `body.trim()`, then a blank line and `link` when `link` is not null; returns `''` for a blank body with no link.
  - `export type XDraftItem = { name: string; mimetype: string; file: Blob; copyable: boolean }` and `xDraftItems(media: { file: Blob; name: string; mimetype: string }[]): XDraftItem[]` (`copyable` is true for `image/jpeg`, `image/png`, `image/webp`; false for GIF, video and anything else; keeps input order).
  - `toPngBlob(file: Blob): Promise<Blob>` (decode with `createImageBitmap`, draw on an `OffscreenCanvas` or a canvas element, `toBlob('image/png')`; rejects when it cannot) and `copyImageToClipboard(file: Blob): Promise<void>` (writes `new ClipboardItem({ 'image/png': toPngBlob(file) })` through `navigator.clipboard.write`; rejects when the API is missing).

- [ ] **Step 1: Write the failing tests:** `xDraftLength('a'.repeat(10))` is 10; two emoji count 2; `'see https://example.com/very/long/path?x=1 ok'` counts the link as 23 (total 23 + 8); `buildXDraftText('  hi  ', 'https://purr.example/@a/post/1')` equals `'hi\n\nhttps://purr.example/@a/post/1'`; with a null link it equals `'hi'`; `xDraftItems` marks webp/png/jpeg copyable and gif/mp4/webm not, keeping order; `copyImageToClipboard` rejects when `navigator.clipboard` is undefined, and calls `clipboard.write` once with a `ClipboardItem` holding `image/png` (stub `ClipboardItem`, `createImageBitmap` and the canvas in the test).
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement** `xDraft.ts` with the signatures above.
- [ ] **Step 4: Run web typecheck, lint and the file's tests.**
- [ ] **Step 5: Commit** (`web: helpers for the X draft`).

### Task 3: The cross-poster in the post box

**Files:**
- Create: `apps/web/src/features/feed/XDraftHelper.tsx` (+ `XDraftHelper.css` if the existing composer CSS does not fit)
- Modify: `apps/web/src/features/feed/PostComposer.tsx`, `apps/web/src/features/feed/PostComposer.css`
- Test: `apps/web/src/features/feed/XDraftHelper.test.tsx`, `apps/web/src/features/feed/PostComposer.test.tsx`

**Interfaces:**
- Consumes: `useXEnabled`, `openXDraft` (Task 1), `buildXDraftText`, `xDraftLength`, `X_POST_LIMIT`, `xDraftItems`, `copyImageToClipboard` (Task 2), `postLink`, `publishToTarget`'s `{ source, eventId }`.
- Produces: `XDraftHelper({ items, onDismiss }: { items: XDraftItem[]; onDismiss(): void })`; in `PostComposer`, a `<select data-nu-role="x-draft-mode">` with values `purrlor` (default), `both`, `x`, labelled "Purrlor", "Purrlor + X draft", "X draft only", rendered only when `desktopBridge()` exists and `useXEnabled() === true`; the last choice is kept in `localStorage` key `purrlor.xDraftMode` (an unknown stored value falls back to `purrlor`). A checkbox `data-nu-role="x-draft-link"` "Add a link to the Purrlor post" (default on) shows for `both` when the post is public and not private; a counter `data-nu-role="x-draft-counter"` shows `xDraftLength(draft)/X_POST_LIMIT` for `both` and `x`, with an "over" class and the hint "Over 280: only an account that allows long posts can send this" past the limit (never blocks).

- [ ] **Step 1: Write the failing tests.** `XDraftHelper`: one "Copy photo N" button per copyable item (numbered among the photos, not among all items), pressing it calls `copyImageToClipboard` with that file and shows "Copied. Press Ctrl+V in X"; a rejected copy shows "Couldn't copy. Attach it from the file you picked" and no unhandled rejection; every non-copyable item shows a note naming its file ("Attach <name> with X's attach button") and no button; more than four photos or a video with other media adds "X takes four photos or one video per post"; Dismiss calls `onDismiss`. `PostComposer` (mock the bridge and `openXDraft`): the select is absent in a browser and when `useXEnabled` is false; mode `x` posts nothing to Matrix (`publishToTarget` not called), calls `openXDraft` with the text, and clears text and media only after it resolved true; when it resolves false the text and media stay and an error shows ("Couldn't open X. Your text is kept."); mode `both` publishes first, then calls `openXDraft` with `buildXDraftText(body, link)`, where `link` is `postLink(userId, eventId)` (plus the Space's room id for a Space post) when the link box is on and the post is public, else null; a failed publish in `both` opens no draft; a failed `openXDraft` after a successful publish still clears the form and shows "Posted. Couldn't open X."; the choice persists across mounts through `localStorage`; with media, the helper appears after the draft opened and keeps its own copies after the form clears, until dismissed.
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement.** The helper holds the `XDraftItem`s (built with `xDraftItems` from `staged` before `media.clear()`), so the blobs outlive the cleared form; mount it under the form. `x` mode needs no target upload: skip `media.upload` and keep `staged` for the helper, then clear. Do not change any behavior when the mode is `purrlor`.
- [ ] **Step 4: Run web typecheck, lint and the feed tests.**
- [ ] **Step 5: Commit** (`web: draft the post on X from the post box`).

### Task 4: Reading notifications (desktop shared code)

**Files:**
- Modify: `apps/desktop/src/shared/x.ts` (types and `parseXNotifications`)
- Modify: `apps/desktop/src/shared/xDom.ts` (selectors, `readNotifications`, `readNotificationCount`, `TimelineRead.notificationCount`)
- Test: `apps/desktop/test/x.test.ts`, `apps/desktop/test/xDom.test.ts` (with an HTML fixture string per case, as the existing tests do)

**Interfaces:**
- Produces:
  - `export type XNotificationKind = 'like' | 'repost' | 'reply' | 'mention' | 'follow' | 'quote' | 'other'`
  - `export type XNotification = { id: string; kind: XNotificationKind; text: string; actors: { name: string; handle: string; avatar: string | null }[]; time: string | null; postId: string | null; url: string }`
  - `export const MAX_NOTIFICATIONS = 50`, `MAX_ACTORS = 5`
  - `parseXNotifications(raw: unknown): XNotification[]`: keeps entries whose `id` is a string matching `^[\w-]{1,64}$`; `kind` outside the union becomes `'other'`; `text` cut to 500; at most `MAX_ACTORS` actors with name cut to 100, handle stripped of `@` and cut to 50, avatar `https` only else null; `time` only when a parseable ISO string of at most 64 characters; `postId` only when `isStatusId`; `url` is rebuilt: `https://x.com/i/web/status/<postId>` when there is a post, else `https://x.com/<handle>` when the first actor's handle matches `^[A-Za-z0-9_]{1,15}$`, else `https://x.com/notifications`. Never throws, returns at most `MAX_NOTIFICATIONS`.
  - `readNotifications(doc: Document, loc: { pathname: string }): { status: 'ok' | 'signedOut' | 'unreadable'; items: unknown[] }`: `signedOut` on the sign-in paths or a login link; `unreadable` when no readable item (or the column is missing); otherwise `ok` with raw items shaped for `parseXNotifications` (kind inferred best-effort from X's English summary line, else `'other'`; a stable id from the post id plus kind plus the time, or a short hash of the text when neither exists).
  - `readNotificationCount(doc: Document): number`: an integer 0 to 999 from the unread badge on X's Notifications link in the sidebar, 0 when absent or unparsable. `TimelineRead` gains optional `notificationCount?: number`, set by `readTimeline` on every `ok` read.
  - Selectors are added to `SELECTORS` as `notification` (`article[data-testid="notification"]`) and `notificationsLink` (`a[data-testid="AppTabBar_Notifications_Link"]`). They are a guess at X's current markup (see Review Focus); keep them in that one table.

- [ ] **Step 1: Write the failing tests.** `parseXNotifications`: a valid entry round-trips with the rebuilt url; id `''`, `'a b'`, 65 characters and a number are dropped; unknown kind becomes `other`; a `javascript:` avatar becomes null; six actors keep five; postId `'1/../x'` becomes null and the url falls back to the profile, then to the notifications page; 60 valid entries keep 50; `parseXNotifications('x')`, `null` and `[{}]` return `[]` without throwing. `readNotifications`: a fixture with three notifications (a like, a follow, a reply) returns three items with the right kinds, actors and post ids; a page with no matching articles is `unreadable`; the login path is `signedOut`. `readNotificationCount`: `aria-label="3 unread items"` gives 3, `"99+ unread items"` gives 99, a link with no badge gives 0, `"5000 …"` is capped at 999; `readTimeline` of a fixture with a badge carries `notificationCount`.
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement** with the signatures above, reusing `str`, `httpsUrl`, `isStatusId` already in the file.
- [ ] **Step 4: Run desktop typecheck, tests and build.**
- [ ] **Step 5: Commit** (`desktop: parse and read X notifications`).

### Task 5: The desktop side of notifications (controller, server, bridge)

**Files:**
- Modify: `apps/desktop/src/shared/xExtension.ts` (`ExtCommand`), `apps/desktop/src/main/xTimeline.ts`, `apps/desktop/src/main/bridge.ts`, `apps/desktop/src/main/app.ts`, `apps/desktop/src/preload/*` only if the event list lives there
- Test: `apps/desktop/test/xTimeline.test.ts`, `apps/desktop/test/xExtension.test.ts`, `apps/desktop/test/xExtensionServer.test.ts`, `apps/desktop/test/main.test.ts`

**Interfaces:**
- Consumes: `parseXNotifications`, `XNotification` (Task 4); `readNotificationCount`'s `notificationCount` arriving in the timeline read body.
- Produces:
  - `ExtCommand` gains `{ type: 'startNotifications' } | { type: 'stopNotifications' }`.
  - `XState` becomes `{ status: XStatus; posts: XPost[]; unread: number }` (`unread` 0 to 999, from `notificationCount` in timeline reads; 0 when off or unknown).
  - `export type XNotificationsState = { supported: boolean; status: XStatus; items: XNotification[] }`; `XTimeline.notificationsState(): XNotificationsState`, `startNotifications(): void`, `stopNotifications(): void`; `XTimelineDeps.onNotifications(state: XNotificationsState): void`. `supported` is true only while `source() === 'extension'`. `startNotifications` while the timeline is not started on the extension does nothing; it sends `startNotifications` and sets status `loading` (or `extensionOffline` when offline); `stopNotifications` sends `stopNotifications` and keeps the last items; `stop()` and `disable()` also send `stopNotifications` and clear the items.
  - `receiveExtension(payload)` accepts a body with `kind: 'notifications'` and `status` in `ok | signedOut | unreadable`: `ok` replaces `items` with `parseXNotifications(payload.items)` (an `ok` that parses to zero items becomes `unreadable`), `signedOut` and `unreadable` keep the old items with that status. A body without `kind` is the timeline as before and also updates `unread`. A notifications body while not started on the extension is ignored.
  - Bridge: `xState` returns `unread` too; new methods `xGetNotifications` (returns `XNotificationsState`), `xStartNotifications`, `xStopNotifications` (return null); the host event `xNotifications` carries `XNotificationsState`; the existing `xPosts` event payload gains `unread`.

- [ ] **Step 1: Write the failing tests:** timeline read with `notificationCount: 7` sets `unread` 7, a value of 5000 becomes 999, `-3`, `'x'` and absent become 0 (and absent keeps nothing stale after a new `ok`); a notifications body updates `notificationsState().items` and calls `onNotifications`; a body with 60 hostile entries keeps only the valid, bounded ones and never throws; an `ok` with only invalid entries is `unreadable`; a `signedOut` notifications body keeps the old items; `startNotifications` queues the command through `deps.extension.send` and the window source reports `supported: false` and sends nothing; `stop()` sends `stopNotifications` after `stop`'s own command rules (once, only if notifications were started); the server (`xExtensionServer.test.ts`) passes a `kind: 'notifications'` body to `onRead` unchanged and still returns 400 for a non-object; the bridge routes the three new methods and rejects params on none.
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement** in the controller and wire `onNotifications` and the events in `app.ts` the way `onChange`/`xPosts` are wired.
- [ ] **Step 4: Run desktop typecheck, tests and build.**
- [ ] **Step 5: Commit** (`desktop: X notifications state, commands and bridge`).

### Task 6: The extension reads notifications

**Files:**
- Modify: `apps/extension/src/lib.ts` (`Command`, `readCommands`, new `NotificationsMessage`), `apps/extension/src/content.ts`, `apps/extension/src/tabs.ts`, `apps/extension/src/workerCore.ts`, `apps/extension/src/worker.ts`
- Test: `apps/extension/test/lib.test.ts`, `apps/extension/test/content.test.ts`, `apps/extension/test/tabs.test.ts`, `apps/extension/test/workerCore.test.ts`

**Interfaces:**
- Consumes: `readNotifications`, `readNotificationCount` from `apps/desktop/src/shared/xDom` (the content script already imports from there).
- Produces:
  - `Command` gains `{ type: 'startNotifications' } | { type: 'stopNotifications' }`; `readCommands` keeps them.
  - Content script message `{ type: 'read', kind: 'notifications', status: string, items: unknown[] }` sent when `loc.pathname` starts with `/notifications` (at most `MAX_SEND_POSTS` items); the timeline message gains `notificationCount: number` (it comes from `readTimeline`). Nothing else changes: same flag, same 3-scroll cap, same timers; `/notifications` joins `/home` and the sign-in paths as the only paths acted on.
  - `TabsApi.createTab(opts: { windowId: number; url: string }): Promise<TabInfo | undefined>`. `createTabs` returns new `ensureNotificationsTab(): Promise<void>`, `closeNotificationsTab(): Promise<void>`, `notificationsTabId(): Promise<number | null>`, `rereadNotifications(): Promise<void>`, `reloadNotificationsTab(): Promise<void>`. The notifications tab is stored under its own session key and is always the extension's own: created in the worker's owned window (`createTab`) when the timeline tab is owned, else in a new minimized window (`createWindow`), at `https://x.com/notifications`. It is owned only while it exists, is in that window and shows an allowed X URL; otherwise it is forgotten and never navigated, reloaded or closed. `closeNotificationsTab` removes only that tab.
  - `WorkerEnv` gains `ensureNotificationsTab`, `closeNotificationsTab`, `notificationsTabId`, `rereadNotifications`, `reloadNotificationsTab` (same signatures as above). Command handling: `startNotifications` while active ensures the tab and asks it to reread, and does nothing when not active; `stopNotifications` closes it; `stop`/`switchOff` close it too; `refresh` also reloads and rereads the notifications tab when one is open. `handleMessage` forwards a `{ kind: 'notifications' }` read only from the notifications tab id while active, as `{ kind: 'notifications', status, items }` to `/v1/read`; a notifications message from any other tab, or a timeline message from the notifications tab, is dropped. `worker.ts` wires the new env members and clears the stored notifications tab on `chrome.tabs.onRemoved`.

- [ ] **Step 1: Write the failing tests.** Content: on `/notifications` a fixture page sends one `kind:'notifications'` message (and the same read twice sends once), on `/home` it still sends the timeline message with `notificationCount`, on `/i/bookmarks` and `/notifications/mentions`'s sibling paths it sends nothing, and it never calls `scrollBy` more than 3 times. Tabs (fake api): `ensureNotificationsTab` creates the tab in the owned window when the timeline tab is owned and calls `createWindow` (minimized, unfocused) when it is a user's tab or there is none; it never reuses a tab that merely shows `x.com/notifications` in a user's window; a notifications tab moved to another window or off X is released without a `navigate`, `reload` or `removeTab` call; `closeNotificationsTab` removes only that tab; ids survive a new `createTabs` over the same storage. Worker: `startNotifications` while inactive does nothing; while active it ensures the tab then rereads; `stopNotifications` and `stop` close it; `refresh` reloads it only when open; a notifications read from the chosen timeline tab or from an unknown tab is not forwarded; a notifications read from the notifications tab is posted to `/v1/read` as `{kind:'notifications',status,items}` with the items sliced to 50. Manifest test: permissions are still exactly `['storage','alarms']`.
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement** with the signatures above.
- [ ] **Step 4: Run extension typecheck, tests and build.**
- [ ] **Step 5: Commit** (`extension: read X notifications from a second owned tab`).

### Task 7: The notifications view in the X tab

**Files:**
- Modify: `apps/web/src/desktop/xTimeline.ts`, `apps/web/src/features/feed/XTimelineView.tsx`, `apps/web/src/features/feed/XTimeline.css`, `apps/web/src/features/feed/GlobalFeedView.tsx`
- Create: `apps/web/src/features/feed/XNotificationsView.tsx`, `apps/web/src/features/feed/XNotificationCard.tsx`
- Test: `apps/web/src/desktop/xTimeline.test.ts`, `apps/web/src/features/feed/XNotificationsView.test.tsx`, `apps/web/src/features/feed/XTab.test.tsx`

**Interfaces:**
- Consumes: bridge methods and events from Task 5; `useXSource`.
- Produces:
  - Web copies of the types: `XNotification`, `XNotificationKind`, `readXNotifications(raw: unknown): XNotification[]` (the same bounds and checks as `parseXNotifications`, repeated as `readXPosts` repeats `parseXPosts`).
  - `useXTimeline(enabled)` also returns `unread: number` (from `xGetState` and the `xPosts` event, validated as an integer 0 to 999, else 0).
  - `useXNotifications(enabled: boolean): { supported: boolean; status: XStatus; items: XNotification[]; refresh(): void; openItem(item: XNotification): void }`: while `enabled` it sends `xStartNotifications`, reads `xGetNotifications` and listens to `xNotifications`, and on cleanup sends `xStopNotifications`; `refresh` sends `xRefresh`; `openItem` sends `xOpenAction` with `open` and the post id when there is one, else `notifications`. In a browser it is `{ supported: false, status: 'off', items: [] }`.
  - In `XTimelineView`: a switch (`data-nu-role="x-view-switch"`) with "Timeline" and "Notifications" plus a count badge (`data-nu-role="x-unread"`, hidden at 0, "99+" past 99); the notifications view mounts `XNotificationsView` only while selected (and the timeline view only while selected, so only the selected one keeps its tab open). States: loading skeleton, `signedOut` (same Log in notice), `extensionOffline` and `unreadable` ("Couldn’t read X notifications, open it to check" with an Open X button that opens the notifications page), `supported: false` ("Notifications need the Chrome extension source"), `ok` with no items is NOT reachable (the desktop reports `unreadable`), items render the actors' avatars, X's summary text and the relative time; clicking opens the item.

- [ ] **Step 1: Write the failing tests.** Hook: `readXNotifications` drops hostile entries like the desktop's (non-https avatar, bad post id, 60 items keep 50, non-array gives `[]`); `useXNotifications(true)` starts on mount and stops on unmount, `false` sends nothing; `unread` comes from state and events and clamps; `openItem` sends the right request for a post item and a follow item. View: the switch shows Timeline by default; selecting Notifications mounts the notifications view (and sends `xStartNotifications`), selecting Timeline sends `xStopNotifications`; the badge shows 3, hides at 0 and shows "99+" for 120; each status renders its message; an item click calls `openItem`; with `supported: false` it shows the extension note and does not start. `XTab` test: the tab still mounts only when the X tab is selected and leaving it stops both.
- [ ] **Step 2: Run and see them fail.**
- [ ] **Step 3: Implement.** Reuse `XPostCard`'s avatar and time helpers where they fit; keep markup plain text (no HTML from X).
- [ ] **Step 4: Run web typecheck, lint and the feed tests, then the whole web suite once.**
- [ ] **Step 5: Commit** (`web: X notifications view in the X tab`).

### Task 8: Docs and the hands-on checklist

**Files:**
- Modify: `docs/x-timeline.md`, `apps/extension/README.md`, `apps/desktop/README.md` (bridge table: new methods, the `text` parameter, the `unread` field)

- [ ] **Step 1: Update `docs/x-timeline.md`:** the read-only rule now names `/home`, `/notifications` and the login pages; a Notifications section (the second owned tab, when it opens and closes, the count from the home page badge, the `kind: 'notifications'` body and the two commands, extension source only); a Cross-poster section (the three modes, the draft URL and its 1000 character cap, the link line, the 280 counter, the clipboard helper and what it cannot do for videos and GIFs, that the user presses X's Post); the limits (selectors are a guess; X's own length rules apply).
- [ ] **Step 2: Add to the hands-on checklist:** the notifications selector dump snippet (counts of `article[data-testid="notification"]`, the Notifications link and its `aria-label`, printing counts and test ids only, never text), seeing the list fill, the unread badge matching X's own, leaving the view closes the second tab, and the cross-poster in all three modes with a photo (paste with Ctrl+V), a video and a GIF.
- [ ] **Step 3: Run every package's checks once** (Global Constraints) and expect all green; confirm the manifest still lists only `storage` and `alarms`.
- [ ] **Step 4: Commit** (`docs: X notifications and the cross-poster`).
