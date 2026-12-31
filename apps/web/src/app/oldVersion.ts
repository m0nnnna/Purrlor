/**
 * The build under /old/ (`npm run build:old`): this Purrlor beside the rebuilt one that took its
 * address, to look things up in and to move encrypted messages from (docs/switching.md). Nothing new
 * can be said in it. What would write is stopped here, in one place, and the page says where to go;
 * the server behind it refuses the same things (crates/deploy/old/closing.conf).
 */
export const BASE = import.meta.env?.BASE_URL ?? '/';
export const OLD_VERSION = BASE === '/old/';

/** Where the new Purrlor is, and where in it the messages moved from here are picked up. */
export const NEW_HOME = '/';
export const NEW_MESSAGES = '/old-messages';

export const MOVED_MESSAGE = 'Hey! Thanks for wanting to post or chat but please swap to the latest version for all interactions!';

const NEW_EVERY_MS = 5 * 60_000;

/** Whether the rebuilt Purrlor has taken this address, so that this page is of the version before it. */
export async function newVersionHere(): Promise<boolean> {
  try {
    const answer = await fetch('/api/v1/server', { cache: 'no-store' });
    return answer.ok && (await answer.json()).old_app === true;
  } catch {
    return false; // Today's web container answers with the app's page.
  }
}

/** For pages that stay open over the switch: calls `then` once it has happened. Returns a function that stops asking. */
export function awaitNewVersion(then: () => void): () => void {
  let over = false;
  const ask = () => {
    if (over || document.visibilityState !== 'visible') return;
    void newVersionHere().then((here) => {
      if (!here || over) return;
      stop();
      then();
    });
  };
  const timer = window.setInterval(ask, NEW_EVERY_MS);
  const stop = () => {
    over = true;
    window.clearInterval(timer);
    document.removeEventListener('visibilitychange', ask);
  };
  document.addEventListener('visibilitychange', ask);
  return stop;
}

/** What becomes of a request: sent, left out without a word, or left out and said so. */
export type Verdict = 'send' | 'drop' | 'say';

// What reading, signing in and unlocking encrypted messages have to send.
const MATRIX_SENDS =
  /^\/_matrix\/client\/[^/]+\/(login|logout|refresh|search|publicRooms|delete_devices|keys\/|room_keys\/|sendToDevice\/|devices\/|user_directory\/search$|user\/[^/]+\/(filter$|openid\/|account_data\/|rooms\/[^/]+\/(account_data|tags)\/)|rooms\/[^/]+\/(receipt\/|read_markers$))/;
const MATRIX_DROPS = /^\/_matrix\/client\/[^/]+\/(presence\/|pushers\/|pushrules\/|rooms\/[^/]+\/typing\/)/;
const OWN_SENDS =
  /^\/api\/(public\/(watch\/(catalogue|play)|streams\/(mine|[^/]+\/(download|token))|embeds\/resolve|peers\/emotes|client-errors)|livekit\/rooms\/participants)$/;
const OWN_DROPS = /^\/api\/(public\/online$|push\/)/;

export function verdictOf(method: string, address: string, origin: string): Verdict {
  if (/^(GET|HEAD|OPTIONS)$/i.test(method)) return 'send';
  let path: string;
  try {
    path = new URL(address, origin).pathname;
  } catch {
    return 'send';
  }
  if (MATRIX_SENDS.test(path) || OWN_SENDS.test(path)) return 'send';
  if (MATRIX_DROPS.test(path) || OWN_DROPS.test(path)) return 'drop';
  return 'say';
}

/** Someone's click or key press is behind a request that comes this soon after it. */
const THEIR_DOING_MS = 1500;
let touched = -Infinity;
const listeners = new Set<() => void>();

/** Calls `listener` when something a person did was stopped. Returns a function that stops listening. */
export function onStopped(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function stopped(verdict: Verdict): void {
  // What the app does by itself is nobody's to be told about.
  if (verdict === 'say' && performance.now() - touched < THEIR_DOING_MS) for (const listener of listeners) listener();
}

/** Before anything else runs: from here on nothing gets out that would write. */
export function keepReadOnly(): void {
  const note = (event: Event) => {
    if (event.isTrusted) touched = performance.now();
  };
  for (const kind of ['pointerup', 'keydown', 'drop', 'paste']) window.addEventListener(kind, note, { capture: true, passive: true });

  const send = window.fetch.bind(window);
  window.fetch = (input, init) => {
    const request = input instanceof Request ? input : undefined;
    const verdict = verdictOf(init?.method ?? request?.method ?? 'GET', request?.url ?? String(input), window.location.origin);
    if (verdict === 'send') return send(input, init);
    stopped(verdict);
    // Matrix's own words for "you may not": the client takes it for an answer and doesn't try again.
    return Promise.resolve(Response.json({ errcode: 'M_FORBIDDEN', error: MOVED_MESSAGE }, { status: 403 }));
  };

  // Uploads, which matrix-js-sdk sends this way for their progress.
  const open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (this: XMLHttpRequest, method: string, url: string | URL, ...rest: unknown[]) {
    const verdict = verdictOf(method, String(url), window.location.origin);
    if (verdict !== 'send') {
      stopped(verdict);
      throw new Error(MOVED_MESSAGE);
    }
    return (open as (...args: unknown[]) => void).call(this, method, url, ...rest);
  } as typeof open;
}

const HANDOVER = 'purrlor-move';

/** Leaves the moved messages where the new Purrlor, at the same address, finds them (`bringMoved` in its page.js), with whose they are. */
export async function handOver(blob: Blob, by: string): Promise<void> {
  const db = await new Promise<IDBDatabase>((done, fail) => {
    const asked = indexedDB.open(HANDOVER, 1);
    asked.onupgradeneeded = () => asked.result.createObjectStore('files');
    asked.onsuccess = () => done(asked.result);
    asked.onerror = () => fail(asked.error);
  });
  try {
    await new Promise<void>((done, fail) => {
      const write = db.transaction('files', 'readwrite');
      write.objectStore('files').put({ blob, by }, 'moved');
      write.oncomplete = () => done();
      write.onabort = write.onerror = () => fail(write.error ?? new Error('There is no room for them in this browser'));
    });
  } finally {
    db.close();
  }
}
