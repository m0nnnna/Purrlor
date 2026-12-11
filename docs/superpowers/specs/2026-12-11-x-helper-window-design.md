# X helper window: one puppeted tab, and "load more" from Purrlor

Date: 2026-12-11. Builds on `2026-12-10-x-timeline-extension-design.md` and
`2026-12-10-x-notifications-crosspost-design.md`. Extension source only.

## Why

Hands-on testing showed three problems with the current extension source:

- With an X tab open in the user's own Chrome, the timeline is read from *that* tab. Purrlor cannot make it load
  more posts, and it only refreshes when the user reloads that tab.
- Notifications open a *second* tab. In a `popup`-type helper window a second tab cannot live next to the first,
  so it ends up in another window, and the user sees two windows.
- X draws more rows only when the page is scrolled. Purrlor's list stops where the first few scrolls stopped.

## What the user decided (2026-12-11)

- The extension always uses its own helper window for the timeline; it no longer reads the user's own X tab.
- Switching to Notifications in Purrlor makes that same helper window go to X's notifications page. The helper is
  puppeted by Purrlor; there is one helper tab, not two.
- Scrolling down in Purrlor makes the helper scroll down so X loads more.

## Design

**One owned tab.** The worker owns at most one helper tab (in the window it created: small unfocused popup by
default, or minimized, as set on the options page). It is created on `start` at `x.com/home`. The user's own X
tabs are never read, scrolled, reloaded, navigated or closed: a content script that runs in a tab the worker does
not own ignores everything.

**Puppeting is navigation only.** Commands from Purrlor change which of two fixed addresses the owned tab shows:
- `startNotifications` → navigate the owned tab to `https://x.com/notifications`.
- `stopNotifications` → navigate it back to `https://x.com/home`.
Only these two URLs are ever navigated to, and only on the owned tab (the existing ownership rule: it exists, is in
the window the worker created, shows an allowed X address; otherwise it is released and never touched). The
second-tab code (`ensureNotificationsTab`, `closeNotificationsTab`, the stored notifications tab and its boot
cleanup) is removed.

**What is read follows the address.** On `/home` the page is read as a timeline, on `/notifications` (and its
sub-paths) as notifications, using the same readers as today. Reads from any other tab are dropped. While the
Notifications view shows, the timeline is not read: the unread count keeps its last value until the helper is back
on `/home`.

**Load more.** The web list shows a sentinel at its end. When it comes into view, Purrlor calls the new bridge
method `xLoadMore` (kind `timeline` or `notifications`). The desktop checks that the matching view is running on
the extension source, allows at most one per 3 seconds (others are dropped, not queued), and sends the new command
`{type:'loadMore'}`. The worker sends a `scrollMore` message to the owned tab only, and the content script calls
`window.scrollBy(0, innerHeight)` once, then reads. The scrolls that happen after a page load today are replaced by
this same one-scroll grant (the worker grants the first after each load). Nothing else scrolls: no grant, no scroll.
The worker enforces its own minimum of 3 seconds between scrolls.

**Still true.** The extension only reads the DOM and scrolls; it never clicks, types, dispatches events or calls
X's API. Permissions stay `storage` and `alarms`. Nothing about X goes to Matrix or any server. Purrlor still never
posts to X for the user.

## Goals / non-goals

Goals: one helper window, always; Purrlor's view decides which X page the helper shows; scrolling Purrlor to the
end loads more of X into Purrlor.

Non-goals: mirroring every pixel of scroll (only "reached the end" asks for more); using the user's own X tab for
anything; the built-in window source (it keeps its own reader and has no load-more); scripted likes or posting.

Anti-goals: scrolling in bursts or on a timer; anything that touches a tab the user opened.

## Approaches considered

1. **Puppet one tab by navigation (chosen).** Simplest ownership, one window, survives popup windows being
   single-tab. Cost: the timeline pauses while Notifications shows.
2. Keep two tabs and flip which is active. Rejected: a popup window cannot hold two tabs, and ownership code
   doubles.
3. Keep reading the user's own tab and only puppet the helper for notifications. Rejected by the user: "load more"
   would not work for the timeline.

## Risks and known limits

- Scripted scrolling and navigation of a logged-in session are still a grey area of X's terms; the docs say so.
- A small helper window is visible; a minimized one may not render on some systems (that is why the small window
  is the default).
- X's list is virtualized: only rows near the viewport exist in the DOM, so a single scroll adds roughly one
  screenful. The reader merges by id, so earlier rows are kept in Purrlor.
- The read-after-navigation depends on X's markup (selectors are still guesses for notifications).

## Left to the builder

Names of the new messages beyond those above; the exact sentinel/IntersectionObserver wiring in the web lists;
how the options page describes the helper window; docs and hands-on checklist updates.
