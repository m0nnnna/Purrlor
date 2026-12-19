# X timeline

The desktop app can show your own X (Twitter) timeline in an "X" tab in the Feed. It is desktop-only
and entirely client-side: the app reads x.com's page on your machine, with your own X login, and
shows what it finds. **Nothing about X is sent to the homeserver, the token server or other users.**
The posts live in the desktop process and the page's memory; they are never stored by Purrlor.

There are two sources for the posts: a hidden window of the app (this document up to "Extension
source") and a Chrome extension (that section). The desktop side is `apps/desktop/src/main/xTimeline.ts` (the state machine), `shared/x.ts` (post
shape, validation, allowed hosts), `shared/xDom.ts` (reading X's DOM) and `preload/xReader.ts` (the
reader's preload). The web side is `apps/web/src/desktop/xTimeline.ts` (the bridge hook),
`features/feed/XTimelineView.tsx` and `XPostCard.tsx`, and the switch in `app/DesktopSettings.tsx`.

## How it works

- **The switch.** Settings → Desktop → "Show my X timeline", off by default (`xTimeline` in the
  desktop settings). Turning it on opens a small X login window unless the X session already has an
  `auth_token`; the window closes itself once you land on `/home`. Turning it off closes every X
  window, drops the posts and wipes X's session (`persist:x`), so a re-tick asks for login again.
- **The reader.** While the X tab is open, the app keeps a hidden window on `https://x.com/home` in
  its own session (`persist:x`, no Purrlor cookies, no permissions). Its preload only reads the
  DOM (`SELECTORS`) and sends `x:read`; it never clicks or types. The main process accepts a read
  only from that window and only while it is on an X host.
- **Actions are X's own.** Like, reply, repost, open and New post each open a small visible X
  window: like, repost and reply open X's web intent page for that post (one confirm button), open shows
  the post, New post shows the compose page. You press X's own buttons there; Purrlor never clicks
  for you and has no script in those windows. An intent window closes itself shortly after your action
  takes it off the intent page; when any of them closes, the timeline refreshes.
- **Lifecycle.** The reader exists only while the X tab is open (`xStart` on open, `xStop` on
  leaving). After a page load starts, and again once it finishes, the status stays `loading` for a
  12 s grace before it says `unreadable` (also when no read arrives at all), since X's app needs
  time to render; a load that fails outright is `unreadable` at once. The page is reloaded every 5
  minutes and when a login or action window closes. It keeps reloading every 5 minutes while the X
  tab is selected, even with Purrlor's window hidden to the tray. The reads of one page load are
  merged by post id in order of first appearance (X drops scrolled-away posts from the DOM, so each
  read overlaps the last one further down); that load's posts come first, then posts from earlier
  loads it didn't see, capped at 50.
- **Open X.** The "Couldn't read X" notice's Open X button opens X's home in a normal X window when
  the session is signed in (it stays open until you close it, then the timeline refreshes), and
  the login flow otherwise.
- **Allowed hosts.** `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com`, https only. The reader
  and the windows block navigation, redirects and new windows to anything else; a reader that ends
  up elsewhere reports `unreadable`.

## Bridge

Methods (desktop bridge, see `apps/desktop/README.md`); all except `xGetState` and `xStop` do
nothing unless the setting is on. With the setting off, `xGetState` answers status `off` with no
posts:

| Method | Takes | Answers |
|---|---|---|
| `xGetState` | | `{ enabled, status, posts, unread }` |
| `xStart` | | nothing; `xPosts` events follow |
| `xStop` | | nothing |
| `xRefresh` | | nothing |
| `xOpenLogin` | | nothing |
| `xOpenAction` | `{ kind, id, text? }`, `kind` one of `like`, `reply`, `repost`, `open`, `compose`, `notifications`; `id` a numeric status id (`null` for `compose` and `notifications`); `text` (a string, at most 5000 characters) only matters for `compose` | `{ opened }` |
| `xGetNotifications` | | `{ supported, status, items }`; `supported` is true only on the extension source |
| `xStartNotifications` | | nothing; `xNotifications` events follow (extension source only, and only while the timeline runs: one that comes before `xStart` is remembered and sent when the timeline starts) |
| `xStopNotifications` | | nothing |

Event `xPosts` carries `{ status, posts, unread }` whenever one of them changes; `unread` is X's
notification badge, 0 to 999 (0 when off or unknown), and `xGetState` answers it too. Event
`xNotifications` carries `{ supported, status, items }` (see Notifications). `status` is `off`, `loading`,
`ok`, `signedOut` or `unreadable`. A post:

```ts
{
  id: string;            // numeric status id
  url: string;           // always https://x.com/i/web/status/<id>
  time: string | null;   // ISO 8601
  text: string;          // plain text, at most 1000 characters
  author: { name: string; handle: string; avatar: string | null }; // handle without "@"
  images: string[];      // https URLs, at most 4
  counts: { replies: number; reposts: number; likes: number };
  promoted: boolean;
}
```

The main process validates every read (`parseXPosts`) and the page draws the result as plain text.

## Notifications

The X tab has a switch, `Timeline | Notifications`, with an unread badge on "Notifications" while
the count is above 0. The list is **extension source only**: on the built-in window source the view
says "Notifications need the Chrome extension source." (`xGetNotifications` answers
`supported: false`). Nothing is posted, marked read or clicked on X.

- **The second tab.** The extension reads `x.com/notifications` from a second tab it owns, never one
  of yours, even one already showing `/notifications`. It is created next to the extension's own
  timeline tab in its window, or in a new minimized window when there is none. The ownership rules
  are the timeline tab's: it exists, is still in the window the extension made for it and shows an
  allowed X page, else it is released and never touched again. The desktop sends `startNotifications`
  when the Notifications view opens and `stopNotifications` when it is left; the tab is also closed
  when the timeline stops, the setting or source is switched, the extension is disconnected and when
  a new worker run starts (a leftover tab is closed at boot). When the extension comes back (online
  again or a hello) while the view is not open, the desktop sends `stopNotifications` again, so a
  worker that missed the stop cannot keep the tab reading; while it is open the view shows the
  extension offline and then loading again. `refresh` reloads it while it is open,
  and a tab that wandered off `/notifications` (the login page, `/home`) is navigated back to
  `x.com/notifications`.
- **What is read.** The content script acts on `/notifications` and its sub-paths, reads at most
  every 2 s for 15 s and then once a minute, and scrolls up to 3 times per load, but only in the
  extension's own notifications tab: it scrolls only after the worker's notifications `reread`
  (`{ type: 'reread', notifications: true }`), which the worker sends only to that tab, after it
  loads and after each refresh. Your own x.com/notifications tab (or an "Open X" popup that went
  there) is read but never scrolled, its reads are dropped by the worker, and it is never reloaded,
  navigated or closed. Per item: the
  summary line as plain text, the kind (`like`, `repost`, `reply`, `mention`, `follow`, `quote`,
  `other`, guessed from X's English wording of the summary), up to 5 actors (name, handle, avatar),
  the time and the post it points at. The desktop validates all of it (`parseXNotifications`): at
  most 50 items, id `^[\w-]{1,64}$`, text capped at 500 characters, names at 100, https avatars
  only, a post id matching `^\d{1,25}$`, and the item's `url` rebuilt from the id (the post, else
  the first actor's profile, else `x.com/notifications`), never taken from the page. Items without
  an id from X get one from the post id, kind and time, or from a hash of their text.
- **Wire.** `POST /v1/read` with `{ kind: 'notifications', status, items }`; a body without `kind`
  is a timeline read as before (an older extension keeps working). Two more commands,
  `startNotifications` and `stopNotifications`. The 1 MB cap and the authorization rules are
  unchanged. A notifications read is accepted only while they are started.
- **The count.** The unread badge is read from the sidebar's Notifications link on `/home` (the
  timeline read carries it as `notificationCount`, 0 to 999, 0 when absent), so the badge works
  without opening the second tab. It arrives as `unread` in `xPosts` and `xGetState`.
- **States shown.** Loading, empty ("No notifications yet."), signed out ("Sign in to X in your
  browser to see notifications." with Log in), "Couldn't read X notifications, open it to check"
  (also when the extension is offline) with Open X, and the extension-only notice above. An
  unreadable read shows as loading for the first 12 s after the view starts or refreshes. The
  desktop's 5-minute refresh, which runs while the timeline does, also reloads the notifications
  tab while the view is open, and so does the refresh button.
- **X probably marks them seen.** Opening x.com/notifications in the second tab is likely to make X
  mark those notifications as seen and clear its own badge, as opening the page yourself would.
- **Clicking an item** opens it in the small action window (`xOpenAction`): the post for an item
  with one (`open`), else the notifications page (`notifications`). Nothing else is done there.

## Cross-poster

In Purrlor's own post box a small control picks where a post goes. It appears only in the desktop
app with "Show my X timeline" on, and works with both sources (it only opens a window). Modes,
remembered between sessions in local storage (`purrlor.xDraftMode`):

- `Purrlor` (default): as always.
- `Purrlor + X draft`: the post is sent to Purrlor first, then X's draft opens with the same text.
- `X draft only`: nothing is sent to Purrlor; the post box clears only once the draft has opened,
  and the text is kept with an error if it could not.

**What opens.** `https://x.com/intent/post?text=<text>` (`xOpenAction` kind `compose` with `text`)
in the same small action window as Like and the rest (the extension's popup, the built-in window,
or the default browser when the extension is offline). **The window is never closed by Purrlor, and
you press X's own Post button: Purrlor never posts to X, never fills its compose box and never
attaches a file there.** The link is built by `actionUrl('compose', undefined, text)`: percent-encoded,
cut to 1000 code points, still an `https://x.com/...` url checked by `isXUrl` on both sides.

**The text.** The post as typed, markdown left as written. In `Purrlor + X draft` with a public
destination (global feed, a profile or a public Space) a checkbox "Add a link to the Purrlor post"
(on by default) appends the post's public web link as a last line (`docs/public-web.md`).
A counter shows the length against X's 280 (a link counts 23). Over the limit it warns that only an
account that allows long posts can send it, and still opens the draft. Over 1000 characters it
says the X draft will be cut at 1000 (the page sends only those 1000 code points, so a long text
never runs into the bridge's 5000 limit). In `Purrlor + X draft`, a text over Purrlor's own 500
greys out Post and says so ("Purrlor allows 500 characters: shorten it, or choose X draft only").

**Media.** X's intent page cannot carry media, so after the draft opens a helper panel
(`XDraftHelper`) stays under the post box until dismissed:

- Photos (JPEG, PNG, WebP): a "Copy photo N" button each, which writes the photo to the clipboard
  as PNG. Press it, then press Ctrl+V yourself in X's compose box.
- Videos and GIFs cannot go on the clipboard: the panel says to attach them with X's own attach
  button, from where you saved them. X allows 4 photos or 1 video per post and the panel says so
  when you have more.
- The panel keeps its own copies of the staged files until dismissed (the post box clears after
  posting). Nothing is saved to disk and no file data goes through the desktop app or the bridge.

## Privacy and terms

Nothing about X, the notifications included, goes to the homeserver, Matrix, the token server or
other users; the cross-poster sends X only the text you chose, through your own X window. Reading
x.com's pages this way may be against X's terms of service. The extension never clicks, types,
dispatches events or calls X's API, and its manifest permissions stay exactly `storage` and
`alarms`.

## When X changes its markup

X's markup is not an API and changes without notice. Every selector the reader uses is in one
table, `SELECTORS` in `apps/desktop/src/shared/xDom.ts` (`primaryColumn`, `tweet`, `text`,
`userName`, `avatar`, `photos`, `reply`, `retweet`, `like`, `time`, `statusLink`, `loginLink`,
`notification`, `notificationsLink`).
Symptoms are the tab saying it can't read X's page (`unreadable`) or posts missing a field. To fix:
open x.com/home in a browser, inspect the post, update the selector, adjust the fixture in the
`xDom` tests, run the desktop tests and rebuild.

## Known limits

- **X's terms.** Reading x.com's page this way may be against X's terms of service. That is why
  the switch is off by default and the setting says what it does. It is your own account, on your
  own machine, but the risk is yours.
- **Google and Apple sign-in don't work** in the login window; use username and password. Whether
  to support them is a pending decision.
- **Avatars come from X's image servers.** Each card loads the author's picture (a checked https
  URL, no referrer, lazy), like a post's images do, so X's servers see those requests from this PC.
  A missing or broken picture falls back to the author's initial.
- **Promoted posts** are recognised by having no timestamp, or by X's English "Ad"/"Promoted"
  label; if X changes either, ads may show up unmarked.
- **Not checked in a real Electron yet.** The hidden reader rendering X, the redirect guards and the
  login window closing by itself have only been tested with fakes in unit tests. They need a hand
  check with a real X login and a display (below).

## Extension source

The second source is the Chrome extension in `apps/extension` (see its README for building and
installing it). It lets you sign in to X in your normal browser, passkeys included, which the
built-in window cannot do. The extension reads x.com/home in that browser and sends the posts to the
desktop app over a local HTTP server. Everything else (validation by `parseXPosts`, the cards, the
posts staying out of the homeserver) is as above.

**The two sources and the default.** `xSource` in the desktop settings is `extension` or `window`.
It is chosen in Settings → Desktop → Show my X timeline → "Chrome extension" or the built-in
window (`xSetSource`). A new install uses `extension`; a settings file from before the extension
existed that already has the timeline on keeps `window`. Switching stops the old source and starts
the new one. The local server runs exactly while the timeline is on with `extension` as its source.

**Local server** (`apps/desktop/src/main/xExtensionServer.ts`, rules in
`shared/xExtension.ts`). It binds `127.0.0.1` only and never sends CORS headers. Default port
47819; if it is taken the server tries the next 9 (47819 to 47828). A saved port is tried first
while it lies in 47819 to 47828, so the bound port is at most 47837; anything else saved is
ignored. If none can be bound, `portBusy` is true and the settings say so.

| Route | Method | Meaning |
|---|---|---|
| `/v1/hello` | POST | `{ version }`; the extension says it is there. Counts as a poll. Answers `{ ok: true }` |
| `/v1/read` | POST | `{ status, posts }`, one read of the timeline, validated like the window's |
| `/v1/commands` | GET | long-poll: answers `{ commands }` as soon as there are any, else empty after 25 s |

Every request must carry: `Host: 127.0.0.1:<the bound port>`; `Authorization: Bearer <token>` (64
lowercase hex characters, compared in constant time, else 401); and an `Origin` of the form
`chrome-extension://<32 letters a to p>` (else 403). The first request that passes pins its origin;
any other origin gets 403 afterwards. Chrome sends `Origin` on the extension's POSTs but not on its
GET poll, so once an origin is pinned a GET without any `Origin` is accepted with the right host and
token; a POST without one, or any GET before the hello has pinned the origin, is 403. A wrong host is 403, an unknown path 404, a wrong method 405,
bad JSON 400 and a body over 1 MB 413. The extension counts as online if it polled (hello or
commands) within the last 60 s.

Commands the desktop sends: `start`, `stop`, `refresh`, and `openWindow { url, kind }` (`kind` as in
`xOpenAction`; the url must be a checked X https url). Commands can only be queued while the
extension is online, at most 20 are kept, and Like, Reply and the other actions fall back to the
default browser when it is not (the "isn't connected" state, status `extensionOffline`). An
`openWindow` the extension has not picked up within 30 s is dropped, so a popup never appears long
after the press. The online window and the command ages use a monotonic clock.

**Pairing code.** `purrlor-pair:<port>:<token>`, e.g. port 47819 and 64 hex characters. The token is
made by the desktop (32 random bytes) and shown in Settings with a Copy button; pasting it into the
extension's options page pairs them. "Reset pairing" makes a new token, forgets the pinned origin
and shows "not connected" at once, so the old extension's requests get 401 until the new code is
pasted. The settings keys are `xExtensionToken`, `xExtensionPort` and `xExtensionOrigin`.

**What the extension never does.** It never clicks, types, dispatches events or calls X's API; it
only reads the DOM and scrolls the page. It reads only `/home`, `/notifications` (and its sub-paths such as `/notifications/mentions`) and
the login pages, never another X page. It talks to nothing but the desktop on 127.0.0.1. Its permissions are exactly `storage` and
`alarms` (plus hosts for x.com, twitter.com and 127.0.0.1); it needs no `tabs` permission, since the
x.com and twitter.com host permissions expose the url of exactly the tabs it looks at. Like, Reply and the rest
still open X's own page in a small popup that you press yourself. Like, Repost and Reply open X's web
intent pages (`x.com/intent/like?tweet_id=<id>`, `/intent/retweet?tweet_id=<id>`,
`/intent/post?in_reply_to=<id>`): one confirm button, no timeline around it. When the popup then
navigates to an X page that is not the intent flow or a sign-in page, the extension closes that window
about a second later (the existing close hook refreshes the Feed). Popups for New post and Open are
never closed this way, and a popup that stays on the intent page is left for you to close. The
built-in window source does the same for its own action window; there a new action closes the
previous action window, except a compose window or draft (`/compose/`, `/intent/post?text=`),
which stays open beside the new one until you close it (or the timeline is switched off).

**Lifecycle.** The extension's service worker long-polls `/v1/commands`. On `start` it switches its
content script on and finds an `x.com/home` tab, or opens a minimized window of its own on it. On
`stop` it closes only the tab it opened itself (never its whole window, so tabs you added there
stay, and never one of your tabs); a new worker run also closes such a tab left over from the last
run. A reload (`refresh`) reloads only the tab the extension owns, and when that tab is not on
`/home` (left on the login page, or moved to a profile) both `start` and `refresh` send it back to
`x.com/home` instead. The extension's tab stays its own only while it is still in the window made
for it and shows an X page; once you move it to another window or off X it is released: forgotten,
never reloaded, navigated or closed, and a new minimized window is opened when one is needed. Your
own tabs are never reloaded, navigated or closed; one stops being read once it leaves `/home`
(the extension's own notifications tab is the only one read on `/notifications`). When a popup the extension opened (for example "Log in") is closed, the
worker refreshes at once, so a sign-in done there shows up without waiting for the 5-minute reload. The content script reads every 2 s for the
first 15 s after load, then once a minute, and scrolls up to 3 times to load more posts. An
unreachable server, a time-out or a non-200 is treated like `stop` and retried quietly (2 s, up to
10 s apart). A 401 or 403 clears the extension's pairing.

### Limits of the extension source

- **The notification selectors are a guess.** `notification` (`article[data-testid="notification"]`)
  and `notificationsLink` (`a[data-testid="AppTabBar_Notifications_Link"]`) were written without
  seeing X's real notifications page; correct them from the console dump below. The kind is guessed
  from English wording, so other languages show `other`.
- **Not verified in a real Chrome yet.** The extension and the server are covered by unit tests
  with fakes only; see the hands-on check below.
- **Hidden tabs may be throttled.** The extension's own window is minimized; Chrome may slow a
  hidden page so X stops loading more posts, in the timeline tab and the notifications tab alike.
  This is unconfirmed (check below).
- **Other /home tabs are touched too.** The content script runs in every open x.com/home tab while
  the timeline is on, so your other /home tabs can be scrolled up to 3 times per load. Only the
  chosen tab's data is used. (Known limit.)
- **Any local program that holds the token can inject posts.** The token is the only secret, and
  it is stored in the desktop settings file in plain text. What gets in is bounded by `parseXPosts`
  (shape, https urls, lengths, 50 posts), and the page draws it as plain text.
- **Service-worker restarts.** Chrome can stop the extension's worker; it comes back on the next
  hello, and the 1-minute alarm bounds the gap.
- **The pairing code can't be recovered from the extension** after saving (it shows
  `purrlor-pair:<port>:••••`): press Disconnect and paste it again. If the extension is reinstalled
  from another folder it gets a new id and the desktop answers 403 until you press "Reset pairing"
  in Purrlor and paste the new code.
- **Unpacked install only.** No Web Store listing. Chrome, Edge and Brave only.
- **X's terms.** Reading x.com this way may be against X's terms, as for the built-in window.

## Hands-on check (not yet done)

With a real X account, on a machine with a display. First the built-in window source
(Settings → choose the built-in window):

1. Tick "Show my X timeline": the X login window opens; log in.
2. After signing in, the login window closes by itself and the X tab fills with your timeline.
3. Like on a card opens a small X window on that post; after you close it, the card's counts refresh.
4. New post opens X's compose page.
5. A t.co link opened in an action window stays on X.
6. Log out of X and back in: the login window doesn't get stuck.
7. Switch the setting off: the X tab goes away, and a re-tick asks for login again.
8. Leave the X tab: the hidden reader stops.

Then the extension source:

1. Build the extension, install it with Load unpacked from `apps/extension/dist`, choose "Chrome
   extension" in Settings and confirm the pairing code is shown and Copy copies it.
2. Paste the code on the extension's options page: Purrlor shows connected.
3. Sign in to x.com in Chrome with a passkey, then open the X tab in Purrlor: the timeline fills.
4. (Found by hand, now handled.) Chrome sends the `Origin` header on the worker's POSTs but not on
   its GET /v1/commands; the server accepts that GET once the origin is pinned. If pairing is
   rejected right after the first hello, check the service worker's Network tab for the status
   of /v1/commands.
5. With no x.com/home tab open, confirm the extension's minimized window appears minimized
   (`state: 'minimized'` honored on your OS; otherwise a window shows) and keeps loading posts.
   Confirm a minimized or hidden X tab is not throttled so posts still load; if it is, note what
   asking you to keep an X tab open should look like instead.
6. Like on a card opens a small Chrome popup on X's like page for that post (a single confirm
   button). Press it: confirm the like lands on X, the popup closes by itself and the card's count
   updates. If X no longer serves `/intent/like`, or the popup stays open after the like, note what the
   page does (its final url) so the close rule can be adjusted; closing it by hand still refreshes the
   Feed. Try Repost and Reply the same way (`/intent/retweet`, `/intent/post?in_reply_to=`).
7. Kill the extension (disable it): within about 70 seconds (the 60 s online window plus the 10 s
   check) the X tab says it isn't connected, and Like
   falls back to the default browser.
8. Press "Reset pairing": connected shows false at once and the old code is refused; paste the new
   code to reconnect.
9. Switch to the built-in window and back: each switch stops the other source cleanly.
10. Close Purrlor's X tab: the extension's own tab closes (and its window with it when that was the
    last tab), and your own tabs stay, including a tab you opened in the extension's window.
11. Without the `tabs` permission: with your own x.com/home tab already open, confirm the worker
    still finds and reuses it (no minimized window of its own appears).
12. With no x.com/home tab open and signed out, press "Log in" in the Feed and sign in in the popup,
    then close it: the extension's own tab goes back to `x.com/home` and the timeline fills at once
    (not after 5 minutes).

13. Notifications selectors. On x.com/notifications in a normal tab (signed in), open the console and
    paste this; it prints counts and tag names only, never any text, name or handle:

    ```js
    (() => {
      const q = (s) => document.querySelectorAll(s);
      const first = q('article[data-testid="notification"]')[0];
      console.log({
        path: location.pathname,
        articles: q('article').length,
        notificationTestId: q('[data-testid="notification"]').length,
        cellInnerDiv: q('[data-testid="cellInnerDiv"]').length,
        statusLinks: q('a[href*="/status/"]').length,
        timeElements: q('time').length,
        avatarImages: q('img[src*="profile_images"]').length,
        firstItemTag: first ? first.tagName : null,
        firstItemTestIds: first ? [...first.querySelectorAll('[data-testid]')].map((e) => e.getAttribute('data-testid')) : [],
      });
    })();
    ```

    Then on x.com/home, for the unread badge (the test id and the badge text length only):

    ```js
    (() => {
      const link = document.querySelector('a[data-testid="AppTabBar_Notifications_Link"]');
      console.log({
        notificationsLink: !!link,
        ariaLabelLength: link ? (link.getAttribute('aria-label') || '').length : null,
        badgeTextLength: link ? (link.textContent || '').trim().length : null,
        testIdsInside: link ? [...link.querySelectorAll('[data-testid]')].map((e) => e.getAttribute('data-testid')) : [],
      });
    })();
    ```
14. Notifications view. With the extension connected, open the X tab and press Notifications: the
    list fills, and the badge matches X's own count on x.com. While it is showing, confirm in
    `chrome://extensions` ("service worker" link, Network and the window list) that the second tab is
    the extension's own (in its minimized window) and that none of your tabs was navigated. Leave the
    view (back to Timeline or another Feed tab): the second tab closes at once and no stray tab or
    window stays. Do it again with your own x.com/notifications tab open: the content script reads it
    but never scrolls it, its reads are dropped, and it is never reloaded, navigated or closed. Click an item with a post: the post opens in the small window. Sign out of X and
    refresh: the view says to sign in, and the second tab goes back to `x.com/notifications` after you
    sign in again. Note whether the list stops filling while the window is minimized.
15. Cross-poster. In Purrlor's post box (X timeline on), for each of the three modes (`Purrlor`,
    `Purrlor + X draft`, `X draft only`), post once with one photo, once with one video and once with
    one GIF:
    - `Purrlor`: posts as before, no X window.
    - `Purrlor + X draft`: the post appears in Purrlor, X's draft window opens with the text (and the
      post link when public and ticked) and the helper panel shows. For the photo press "Copy photo
      1", click in X's compose box and press Ctrl+V: the photo should attach. For the video and the
      GIF the panel says to attach with X's attach button: do that. Press X's Post yourself and check
      the window is never closed by Purrlor.
    - `X draft only`: nothing is posted to Purrlor, the post box clears once the draft opened.
    - Also try text over 280 characters (warns, still opens) and the mode surviving a restart.
16. What to report back: for each step whether it worked; the output of both console snippets (they
    contain no text); whether X's draft window kept the text and the link; whether Ctrl+V of a photo
    attached it; the final url of anything that did not behave; and whether the minimized window
    throttled the notifications list.
