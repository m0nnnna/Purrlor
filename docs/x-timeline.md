# X timeline

The desktop app can show your own X (Twitter) timeline in an "X" tab in the Feed. It is desktop-only
and entirely client-side: the app reads x.com's page on your machine, with your own X login, and
shows what it finds. **Nothing about X is sent to the homeserver, the token server or other users.**
The posts live in the desktop process and the page's memory; they are never stored by Purrlor.

The desktop side is `apps/desktop/src/main/xTimeline.ts` (the state machine), `shared/x.ts` (post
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
  window on that post (or the compose page). You press X's own buttons there; Purrlor never clicks
  for you and has no script in those windows. When one closes, the timeline refreshes.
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
| `xGetState` | | `{ enabled, status, posts }` |
| `xStart` | | nothing; `xPosts` events follow |
| `xStop` | | nothing |
| `xRefresh` | | nothing |
| `xOpenLogin` | | nothing |
| `xOpenAction` | `{ kind, id }`, `kind` one of `like`, `reply`, `repost`, `open`, `compose`; `id` a numeric status id (`null` for `compose`) | `{ opened }` |

Event `xPosts` carries `{ status, posts }` whenever either changes. `status` is `off`, `loading`,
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

## When X changes its markup

X's markup is not an API and changes without notice. Every selector the reader uses is in one
table, `SELECTORS` in `apps/desktop/src/shared/xDom.ts` (`primaryColumn`, `tweet`, `text`,
`userName`, `avatar`, `photos`, `reply`, `retweet`, `like`, `time`, `statusLink`, `loginLink`).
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

## Hands-on check (not yet done)

With a real X account, on a machine with a display:

1. Tick "Show my X timeline": the X login window opens; log in.
2. After signing in, the login window closes by itself and the X tab fills with your timeline.
3. Like on a card opens a small X window on that post; after you close it, the card's counts refresh.
4. New post opens X's compose page.
5. A t.co link opened in an action window stays on X.
6. Log out of X and back in: the login window doesn't get stuck.
7. Switch the setting off: the X tab goes away, and a re-tick asks for login again.
8. Leave the X tab: the hidden reader stops.
