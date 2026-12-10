# X notifications and the cross-poster: design

2026-12-10. Builds on `docs/x-timeline.md` and the two earlier designs in this folder (the window
source and the Chrome extension source). Status: awaiting approval.

## Intent

The X timeline already lives in the desktop Feed so nobody has to jump between Purrlor and X. Two
more jumps remain: checking X's notifications, and posting the same thing in both places. This
adds both, still entirely on the user's machine, still with their own X login in their own Chrome.

## Goals

1. A **Notifications view** in the Feed's X tab, plus an unread count on the tab.
2. A **cross-poster** in Purrlor's own post box: post to Purrlor, post to Purrlor and draft on X, or
   draft on X only.
3. Photos and videos get from the Purrlor post box to X's compose box as far as can be done
   without scripting X (see Media).

## Non-goals and anti-goals

- Purrlor never posts to X, never clicks or types on an X page, never fills X's compose box or
  attaches a file to it. The user presses X's own Post button. (A script-driven post or attach is
  what X's bot detection looks for; it could lock the user's account. Not built, not an opt-in.)
- Nothing about X goes to Matrix, the homeserver, the token server or other users; X credentials are
  never stored.
- No desktop (OS) notifications for X items, no marking items read, no replying from the list.
- The built-in window source gets neither feature; the Notifications view says it needs the Chrome
  extension source. The cross-poster works with both sources (it only opens a window).
- Anti-goal: widening what the extension reads beyond what is listed under Notifications below.

## Approaches considered

- **Media into the X draft.** (a) Clipboard plus link: the first photo goes on the clipboard for the
  user to paste, everything else is attached by the user with X's own button, and a link to the
  public Purrlor post rides in the text. (b) The extension attaches the files on X's page. Chosen by
  the user: **(a)**. (b) is script-driven interaction with the account and was declined.
- **Notifications.** (a) Count only, from the badge already on X's home page. (b) A list, read from
  `x.com/notifications`. Chosen by the user: **(b)**, with the count from (a) kept because it comes
  free from the page the extension already reads.
- **Where the list is read.** (a) Navigate the one owned tab between /home and /notifications.
  (b) A second owned tab. **(b)**: with (a) a user's own x.com/home tab (which the extension reuses
  and must never navigate) could not show notifications at all.

## Cross-poster

**Where.** `PostComposer` (apps/web/src/features/feed). A small control next to the Post button,
shown only when the desktop bridge is present and `xTimeline` is on:
`Purrlor` (default) / `Purrlor + X draft` / `X draft only`. It remembers the last choice (local
storage; my call). With `X draft only` nothing is posted to Purrlor and the post box clears only
once the draft window has opened.

**What opens.** After the Purrlor post is sent (or immediately for `X draft only`), the desktop
opens `https://x.com/intent/post?text=<text>` in the same small action window as today (extension
popup, or the built-in window, or the default browser when the extension is offline). The user
presses X's Post. No new permission. Compose and draft windows are never auto-closed.

**The text.** The post's text as typed: Matrix @mentions become the person's display name, markdown
is left as written (X has no formatting). If the Purrlor post is public (global feed, a profile or
a public Space) and "Add a link to the Purrlor post" is on (default on), a final line with the
post's public web link is appended; the link works as a preview card because public posts already
serve link-preview pages (`docs/public-web.md`). A counter shows the length against X's 280 limit
(a link counts 23); over the limit it warns that only an account with long posts can send it, and
still opens the draft (my call: premium accounts allow longer).

**The URL.** `actionUrl('compose', undefined, text)` gains an optional text, percent-encoded and
capped at 1000 characters (longer text is cut and the user is told). It is still an
`https://x.com/...` URL checked by `isXUrl` on both sides. `xOpenAction` takes an optional
`text` (string, at most 1000 characters) and ignores it for every kind but `compose`.

**Media.** Intent pages cannot carry media, so the user gets help instead:
- When the post has media and the draft opens, a small panel (`XDraftHelper`) stays in Purrlor
  until dismissed: one **Copy photo N** button per photo (writes a PNG to the clipboard through
  `navigator.clipboard.write`; the page already has the `clipboard-sanitized-write` permission;
  photos in other formats are converted through a canvas) and a plain note for each video or GIF
  (the clipboard can't hold those): "Attach the video from where you saved it, with X's attach
  button". X allows four photos or one video per post; the panel says so when the post has more.
- The panel holds its own copies of the staged files until dismissed, since the post box clears
  after posting. Nothing is written to disk and no bytes cross the desktop bridge.
- The user pastes with Ctrl+V into X's box (a real paste by the user) and presses Post.

## Notifications

**Reading.** The content script gains `/notifications` as a second path it acts on, with the same
rules as today: read-only, at most three `scrollBy` calls per load, no clicks, no typing, no API
calls. It reads one thing per notification: who (up to five actors: name, handle, avatar), what X
says (its own summary line as plain text), the kind (like, repost, reply, mention, follow, quote,
other), the time, and the post it points at (status id) when there is one. The desktop validates
and bounds it exactly as it does posts: at most 50 items, text capped, https images only, an id
that matches `^\d{1,25}$`, an action URL rebuilt from the id (never taken from the page).

**The second tab.** A tab the worker owns, under the same ownership rules as the first (it exists,
it is still in the window the worker created, it shows an allowed X URL; otherwise it is released
and never touched), opened only while the Notifications view is open and closed when it is left or
the feature is switched off. A user's own tabs are never used for it. It lives in the existing
minimized window.

**The count.** The timeline reader also reads the unread badge on X's Notifications link in the
sidebar (the page already shows it) and sends it as `notificationCount` (integer 0 to 999,
default 0 when absent). The tab shows it as a badge, so no second tab is needed for the count.

**Wire.** `POST /v1/read` already carries `{ status, posts }`; the timeline body gains an optional
`notificationCount`, and a new body `{ kind: 'notifications', status, items }` carries the list
(absent `kind` means timeline, so an older extension keeps working). Two new commands,
`startNotifications` and `stopNotifications`, open and close the second tab. The 1 MB body cap and
all authorization rules are unchanged.

**The view.** In the X tab, a switch `Timeline | Notifications (n)`. Items show the actors'
avatars, X's summary line and the time. Clicking an item with a post opens that post in the action
window; a follow opens the profile. Refreshes every five minutes while the view is open and on the
refresh button. States mirror the timeline's: loading, signed out, "Couldn't read X notifications,
open it to check", and "needs the Chrome extension" on the window source. Entering the view sends
`startNotifications`; leaving it sends `stopNotifications`.

## Constraints

- The extension's permissions stay `storage` and `alarms`.
- `docs/x-timeline.md` changes its rule from "reads only /home and the login pages" to "reads only
  /home, /notifications and the login pages", and its caveat that reading x.com may be against X's
  terms stays.
- Everything keeps the existing rules: plain text only, https images only, nothing federated,
  feature off by default, never touching a user's own tab beyond reading `/home`.

## Left to the builder

- The selectors for the notifications list and the unread badge. They are a guess at X's markup
  and will need correcting from a console dump on the user's real page, as the timeline's did.
- How notification ids are derived when X gives none (a stable hash of kind, actors and time).
- Exact wording and layout of the composer control, the counter and the draft helper panel.
- Where the public post link comes from after the post is sent (the same helper the share and copy
  link actions use).

## Not in this design

- A reused "warm" action window to make Like, Repost and Reply open faster.
- Closing the intent popup by itself after Like: it needs the page's final state, which is not known
  yet.
