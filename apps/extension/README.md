# Purrlor X timeline (Chrome extension)

A small Manifest V3 extension that lets the Purrlor desktop app show your own X (Twitter) home
timeline using the browser you already use, so you can sign in to X with a passkey, Google or Apple.
It reads the page and hands the posts to Purrlor on your own machine. **It only reads: it never
clicks, types, posts, likes or follows for you**, and it sends nothing anywhere but
`http://127.0.0.1:<port>` (the Purrlor desktop app). The full protocol and limits are in
`docs/x-timeline.md` ("Extension source").

Works in Chrome, Edge and Brave. There is no Web Store listing; it is installed unpacked.

## Build and install

```
cd apps/extension
npm install
npm run build        # writes apps/extension/dist
```

Then open `chrome://extensions` (or `edge://extensions`, `brave://extensions`), turn on Developer
mode, press "Load unpacked" and choose `apps/extension/dist`. Other scripts: `npm run typecheck`,
`npm test`. Loading it from a different folder later gives it a new extension id, which Purrlor
refuses until you press "Reset pairing" (below).

## Pair it with Purrlor

1. In Purrlor: Settings -> Desktop -> tick "Show my X timeline", and choose "Chrome extension".
2. Press Copy on the pairing code (`purrlor-pair:<port>:<64 hex characters>`).
3. In the browser, open the extension's options page (Details -> Extension options), paste the code
   and save. Purrlor then shows it as connected.

Purrlor remembers the first extension that talks to it with the right code and refuses any other
extension id after that. The code cannot be read back from the extension (it shows
`purrlor-pair:<port>:••••`): to pair again, press Disconnect and paste the code again. After
"Reset pairing" in Purrlor, the old code stops working and the new one must be pasted.

Sign in to x.com in that browser as usual. While the X tab is open in Purrlor the extension reads
`x.com/home` from an existing tab, or from a minimized window of its own that it closes again when
the timeline is switched off.

## Permissions

| Permission | Why |
|---|---|
| `storage` | keeps the pairing, and a flag telling the page script whether to read |
| `alarms` | a 1-minute alarm that wakes the service worker if Chrome stopped it, so it says hello to Purrlor again |
| `tabs` | finds the open `x.com/home` tab and opens and closes the extension's own minimized window and the small popup windows for Like, Reply and so on |
| host `https://x.com/*`, `https://twitter.com/*` | where the page script runs |
| host `http://127.0.0.1/*` | talking to the Purrlor desktop app on this PC |

No other permission is requested.

## What it does and does not do

- The page script reads the DOM with the same reader the desktop app uses and scrolls the page up
  to 3 times per load to get more posts. It does nothing on any x.com page except `/home` and the
  login pages.
- Like, Reply, Repost, Open and New post open a small browser popup on X's own page; you press X's
  buttons there yourself.
- It does not call X's API, send cookies or read anything outside X.
