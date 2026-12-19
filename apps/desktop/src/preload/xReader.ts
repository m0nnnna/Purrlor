import { ipcRenderer } from 'electron';
import { readTimeline } from '../shared/xDom';

/**
 * Runs inside the hidden X page. Reads the timeline from the DOM after load and then every 2 s up
 * to 15 s, sends `x:read` whenever the result changes, and scrolls by one viewport at most 3 times
 * to pull in more posts. It only reads and calls window.scrollBy: it never clicks, types or
 * dispatches events on the page's elements.
 */
const INTERVAL_MS = 2000;
const WINDOW_MS = 15000;
const MAX_SCROLLS = 3;

let last = '';
let scrolls = 0;

function tick(): void {
  try {
    const result = readTimeline(document, location);
    const key = JSON.stringify(result);
    if (key !== last) {
      last = key;
      ipcRenderer.send('x:read', result);
    }
    if (result.status === 'ok' && scrolls < MAX_SCROLLS) {
      scrolls++;
      window.scrollBy(0, window.innerHeight);
    }
  } catch {
    // A markup change must not break the page; the next tick tries again.
  }
}

function start(): void {
  tick();
  const timer = setInterval(tick, INTERVAL_MS);
  setTimeout(() => clearInterval(timer), WINDOW_MS);
}

if (document.readyState === 'loading') window.addEventListener('DOMContentLoaded', start, { once: true });
else start();
