import { isSignedOutPath, readNotifications, readTimeline } from '../../desktop/src/shared/xDom';
import {
  CONTENT_INTERVAL_MS,
  CONTENT_MAX_SCROLLS,
  CONTENT_WINDOW_MS,
  isAllowedXUrl,
  isNotificationsPath,
  MAX_SEND_POSTS,
  type ReadMessage,
  RECHECK_MS,
} from './lib';

/**
 * Runs on x.com / twitter.com. While the desktop has the X timeline switched on (the `active` flag
 * in chrome.storage.local), it reads the timeline from the DOM with the desktop's own reader and
 * sends the result to the worker, which forwards it to Purrlor. It only reads the DOM and calls
 * window.scrollBy: it never clicks, types, dispatches events or calls X's API. The notifications
 * page is scrolled only after the worker's notifications reread, which goes only to the tab the
 * worker opened itself; anyone else's /notifications page is read (the worker drops that read) and
 * never scrolled.
 *
 * Only the home timeline (/home), the notifications page (/notifications and its sub-tabs such as
 * /notifications/mentions) and the login/signup pages are read; on any other X page (a profile, a
 * search, a post) it does nothing at all, so it never reports someone else's posts as the timeline
 * and never scrolls a page the user is reading. The timeline read carries the unread count from the
 * sidebar's Notifications badge; the notifications page is sent as `kind: 'notifications'`, which
 * the worker forwards only from the notifications tab it opened itself.
 *
 * The manifest matches https://x.com/* and https://twitter.com/* only. www.x.com and
 * www.twitter.com are deliberately absent because X redirects them to the bare host;
 * isAllowedXUrl still accepts them (it mirrors the desktop's rule).
 */

export type { ReadMessage };

export type ReaderDeps = {
  doc: Document;
  loc: { pathname: string; href: string };
  scrollBy(y: number): void;
  innerHeight: number;
  send(msg: ReadMessage): void;
  isActive(): boolean;
};

export type Reader = { tick(): void; reread(opts?: { notifications?: boolean }): void; start(): void };

export function createReader(deps: ReaderDeps): Reader {
  let last = '';
  let scrolls = 0;
  let started = false;
  /**
   * The worker sent this page its notifications reread, which it sends only to the notifications tab
   * it opened itself: only then is /notifications scrolled. A user's own notifications tab (or an
   * "Open X" popup that went there) is read but never scrolled. Forgotten once the page leaves
   * /notifications.
   */
  let notifOwned = false;
  let fast: ReturnType<typeof setInterval> | null = null;
  let slow: ReturnType<typeof setInterval> | null = null;
  let windowEnd: ReturnType<typeof setTimeout> | null = null;

  function tick(): void {
    if (!deps.isActive() || !isAllowedXUrl(deps.loc.href)) return;
    const path = deps.loc.pathname;
    const notifications = isNotificationsPath(path);
    if (!notifications) notifOwned = false;
    if (path !== '/home' && !notifications && !isSignedOutPath(path)) return;
    try {
      let msg: ReadMessage;
      let status: string;
      if (notifications) {
        const result = readNotifications(deps.doc, deps.loc);
        status = result.status;
        msg = { type: 'read', kind: 'notifications', status, items: result.items.slice(0, MAX_SEND_POSTS) };
      } else {
        const result = readTimeline(deps.doc, deps.loc);
        status = result.status;
        msg = { type: 'read', status, posts: result.posts.slice(0, MAX_SEND_POSTS) };
        if (result.notificationCount !== undefined) msg.notificationCount = result.notificationCount;
      }
      const key = JSON.stringify(msg);
      if (key !== last) {
        last = key;
        deps.send(msg);
      }
      if (status === 'ok' && scrolls < CONTENT_MAX_SCROLLS && (!notifications || notifOwned)) {
        scrolls++;
        deps.scrollBy(deps.innerHeight);
      }
    } catch {
      // A markup change must not break the page; the next tick tries again.
    }
  }

  /** Ticks every 2 s for 15 s, then once a minute. Restarting drops the old timers. */
  function schedule(): void {
    if (fast) clearInterval(fast);
    if (slow) clearInterval(slow);
    if (windowEnd) clearTimeout(windowEnd);
    slow = null;
    fast = setInterval(tick, CONTENT_INTERVAL_MS);
    windowEnd = setTimeout(() => {
      if (fast) clearInterval(fast);
      fast = null;
      windowEnd = null;
      slow = setInterval(tick, RECHECK_MS);
    }, CONTENT_WINDOW_MS);
  }

  return {
    tick,
    /** Reads now and starts the timers. */
    start(): void {
      started = true;
      tick();
      schedule();
    },
    /**
     * Sends the current read now even if it hasn't changed (after a start or refresh), and
     * restarts the fast window so a later navigation to /home or /notifications is read promptly.
     */
    reread(opts?: { notifications?: boolean }): void {
      if (opts?.notifications === true && isNotificationsPath(deps.loc.pathname)) notifOwned = true;
      last = '';
      tick();
      if (started) schedule();
    },
  };
}

function wire(): void {
  let active = false;
  const reader = createReader({
    doc: document,
    loc: location,
    scrollBy: (y) => window.scrollBy(0, y),
    get innerHeight() {
      return window.innerHeight;
    },
    send: (msg) => {
      chrome.runtime.sendMessage(msg).catch(() => {
        // The worker may be restarting; the next read or refresh sends again.
      });
    },
    isActive: () => active,
  });

  const setActive = (on: boolean) => {
    active = on;
    if (on) reader.reread();
  };

  chrome.storage.local.get('active').then(
    (r) => setActive(r.active === true),
    () => {},
  );
  chrome.storage.onChanged.addListener((changes, area) => {
    if (area === 'local' && 'active' in changes) setActive(changes.active.newValue === true);
  });
  chrome.runtime.onMessage.addListener((msg: unknown, sender) => {
    if (sender.id !== chrome.runtime.id) return;
    if (msg === null || typeof msg !== 'object') return;
    const m = msg as { type?: unknown; notifications?: unknown };
    if (m.type === 'reread') reader.reread({ notifications: m.notifications === true });
  });

  reader.start();
}

if (typeof chrome !== 'undefined' && chrome.runtime?.id) wire();
