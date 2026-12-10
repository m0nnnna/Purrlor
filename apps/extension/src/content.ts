import { isSignedOutPath, readTimeline } from '../../desktop/src/shared/xDom';
import {
  CONTENT_INTERVAL_MS,
  CONTENT_MAX_SCROLLS,
  CONTENT_WINDOW_MS,
  isAllowedXUrl,
  MAX_SEND_POSTS,
  RECHECK_MS,
} from './lib';

/**
 * Runs on x.com / twitter.com. While the desktop has the X timeline switched on (the `active` flag
 * in chrome.storage.local), it reads the timeline from the DOM with the desktop's own reader and
 * sends the result to the worker, which forwards it to Purrlor. It only reads the DOM and calls
 * window.scrollBy: it never clicks, types, dispatches events or calls X's API.
 *
 * Only the home timeline (/home) and the login/signup pages are read; on any other X page (a
 * profile, a search, a post) it does nothing at all, so it never reports someone else's posts as
 * the timeline and never scrolls a page the user is reading.
 *
 * The manifest matches https://x.com/* and https://twitter.com/* only. www.x.com and
 * www.twitter.com are deliberately absent because X redirects them to the bare host;
 * isAllowedXUrl still accepts them (it mirrors the desktop's rule).
 */

export type ReadMessage = { type: 'read'; status: string; posts: unknown[] };

export type ReaderDeps = {
  doc: Document;
  loc: { pathname: string; href: string };
  scrollBy(y: number): void;
  innerHeight: number;
  send(msg: ReadMessage): void;
  isActive(): boolean;
};

export type Reader = { tick(): void; reread(): void; start(): void };

export function createReader(deps: ReaderDeps): Reader {
  let last = '';
  let scrolls = 0;
  let started = false;
  let fast: ReturnType<typeof setInterval> | null = null;
  let slow: ReturnType<typeof setInterval> | null = null;
  let windowEnd: ReturnType<typeof setTimeout> | null = null;

  function tick(): void {
    if (!deps.isActive() || !isAllowedXUrl(deps.loc.href)) return;
    if (deps.loc.pathname !== '/home' && !isSignedOutPath(deps.loc.pathname)) return;
    try {
      const result = readTimeline(deps.doc, deps.loc);
      const msg: ReadMessage = { type: 'read', status: result.status, posts: result.posts.slice(0, MAX_SEND_POSTS) };
      const key = JSON.stringify(msg);
      if (key !== last) {
        last = key;
        deps.send(msg);
      }
      if (result.status === 'ok' && scrolls < CONTENT_MAX_SCROLLS) {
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
     * restarts the fast window so a later navigation to /home is read promptly.
     */
    reread(): void {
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
    if (msg !== null && typeof msg === 'object' && (msg as { type?: unknown }).type === 'reread') reader.reread();
  });

  reader.start();
}

if (typeof chrome !== 'undefined' && chrome.runtime?.id) wire();
