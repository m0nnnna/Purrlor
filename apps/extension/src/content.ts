import { readTimeline } from '../../desktop/src/shared/xDom';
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

export function createReader(deps: ReaderDeps): { tick(): void; reread(): void } {
  let last = '';
  let scrolls = 0;

  function tick(): void {
    if (!deps.isActive() || !isAllowedXUrl(deps.loc.href)) return;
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

  return {
    tick,
    /** Sends the current read now even if it hasn't changed (after a start or refresh). */
    reread(): void {
      last = '';
      tick();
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

  reader.tick();
  const fast = setInterval(reader.tick, CONTENT_INTERVAL_MS);
  setTimeout(() => {
    clearInterval(fast);
    setInterval(reader.tick, RECHECK_MS);
  }, CONTENT_WINDOW_MS);
}

if (typeof chrome !== 'undefined' && chrome.runtime?.id) wire();
