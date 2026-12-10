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
  leaving). After a page load the status stays `loading` for a 12 s grace before it says
  `unreadable`, since X's app needs time to render. The page is reloaded every 5 minutes and when a
  login or action window closes. Each read is merged by post id, newest read first, capped at 50,
  because X drops posts from the DOM as it scrolls.
- **Allowed hosts.** `x.com`, `www.x.com`, `twitter.com`, `www.twitter.com`, https only. The reader
  and the windows block navigation, redirects and new windows to anything else; a reader that ends
  up elsewhere reports `unreadable`.

## Bridge

Methods (desktop bridge, see `apps/desktop/README.md`); all except `xGetState` do nothing unless
the setting is on:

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
- **Avatars aren't shown yet**; the card draws the author's initial. (`avatar` is in the post shape
  for later; showing it would make a request to X's servers per post.)
- **Not checked in a real Electron yet.** The hidden reader rendering X, the redirect guards and the
  login window closing by itself have only been tested with fakes in unit tests. They need a hand
  check with a real X login and a display (see the hands-on checklist in the task report).
