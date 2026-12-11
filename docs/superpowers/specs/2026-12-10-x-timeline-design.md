# X timeline in the desktop feed

Approved by the user, 2026-12-10. Desktop app only, first.

## Intent

People who read X alongside Purrlor shouldn't have to jump between the two. The desktop app can
show the user's own X home timeline as a tab in Purrlor's Feed, using the X login they already
use on their machine, and let them like, reply, repost and post through a small X window without
leaving Purrlor.

Everything is client side. Nothing about X goes to the homeserver, the token server, other users
or Matrix events. Purrlor stores no X credentials.

## Goals

- A "Show my X timeline" switch in the desktop settings, off by default.
- An "X" tab in the Feed view, present only in the desktop app with the switch on.
- Posts drawn as Purrlor cards, including promoted ones, labeled "Promoted".
- Like, Reply, Repost, Open on each card, and New post on the tab, each opening a small X window.
- Turning the switch off removes the tab and clears the X session and the cache.

## Non-goals and anti-goals

- No web, Android or TUI version yet. A browser extension could reuse the page reader later.
- Purrlor never performs an action on X itself: no scripted clicks, no calls to X's API, no
  intercepting X's own data requests. The user presses X's own buttons in X's own page.
- No stored X credentials, no server-side fetching, no federation of X content.
- Not a failure to hide ads or strip their labels; promoted posts stay visible and labeled.

## Constraints

- `x.com` can't be framed and a web page can't read another site's DOM, so the reading happens in
  the Electron main process, behind the existing bridge (`apps/desktop/src/preload/page.ts`,
  `apps/web/src/desktop/desktopBridge.ts`).
- Cards follow `docs/embeds.md` rule 4: plain text, images from `https:` only, never HTML.
- The X session uses its own partition (for example `persist:x`), separate from Purrlor's
  `PARTITION`, so the two never share cookies.
- Reading X's page may be against X's terms; the user was told this and chose to go ahead. The
  feature stays off by default and says plainly what it does when enabled.

## Approaches

1. **Read the page's DOM (chosen).** A hidden `WebContentsView` loads `x.com/home` in the X
   partition. A preload script reads the `article` elements (author, text, images, counts, time,
   promoted flag), scrolls a little to load more, and sends plain data to the app. Simple and uses
   only what the user would see. Fragile when X changes its markup, so it fails loudly.
2. **Intercept X's data responses.** Cleaner JSON, but heavier and closer to using X's private
   API than to showing the website. Rejected.

For actions: **a small X window per action (chosen)** versus **scripted clicks (rejected)**, which
is account-automation that X flags and can get users suspended.

## Design

**Main process (`apps/desktop/src/main`)**
- `xTimeline.ts`: owns the hidden reader view (created when the X tab opens, destroyed when it
  closes or the switch goes off), the login window, and the action windows. Refreshes on a slow
  timer (a few minutes) and on request.
- Login: the first enable opens a visible X window on `x.com/login`. When the user reaches
  `x.com/home`, it closes and the reader starts.
- Actions: `openAction(kind, id?)` opens a compact window (about 520x700, no menu, same X
  partition): like, reply and repost open `x.com/i/web/status/<id>`; new post opens
  `x.com/compose/post`. Only `https://x.com/...` and `https://twitter.com/...` are allowed, and the
  id must match `^\d{1,25}$`. When an action window closes, the reader refreshes.
- Settings: a persisted `xTimeline` boolean in `SettingsStore`; off clears the X partition's storage.

**Preload (`preload/xReader.ts`)**: runs only in the reader view. Reads posts into a typed list
(`id`, `author {name, handle, avatar}`, `text`, `images[]`, `counts`, `time`, `promoted`, `url`)
with length and count caps, and posts it to the main process. If it finds no posts after the page
loads, or sees the login page, it reports `signedOut` or `unreadable`.

**Bridge**: new methods `x.getState`, `x.setEnabled`, `x.refresh`, `x.openAction`, and an event
`x.posts` carrying `{ posts, status }` where status is `ok`, `signedOut`, `unreadable` or
`loading`. The page-side bridge only answers the server it was pointed at, as today.

**Web client (`apps/web`)**: `desktop/xTimeline.ts` (bridge wrapper and validation, drops anything
not matching the post shape), an `XTimelineView` in the Feed with an `XPostCard` (text, images,
"Promoted" label, the four buttons), a toggle in the desktop settings, and the status messages
("Couldn't read X, open it to check", "Log in to X to see your timeline"). Posts are cached in
memory and in `localStorage` for the session only, cleared with the switch.

## Left to the builder

- Exact selectors in the page reader; start from `data-testid` attributes and keep them in one
  table so a layout change is a one-line fix.
- Refresh interval, scroll depth and caps, window sizes.
- Tests: unit tests for the post validation, the URL and id checks and the settings clearing;
  a fixture HTML page for the reader. Real X is never part of the automated tests.
