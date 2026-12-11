import { type Command, EXT_VERSION, isAllowedXUrl, MAX_NOTIFICATION_COUNT, MAX_SEND_POSTS, readCommands } from './lib';

/**
 * The service worker's decisions, with every browser API injected through `env` so it is
 * unit-tested with fakes; worker.ts only wires the real `chrome` APIs in.
 *
 * It talks to the Purrlor desktop on http://127.0.0.1:<port> (apps/desktop/src/shared/xExtension.ts):
 * POST /v1/hello, POST /v1/read (`{status, posts, notificationCount?}` for the timeline,
 * `{kind: 'notifications', status, items}` for the notifications page), and GET /v1/commands, a
 * long-poll the desktop answers within 25 s.
 * A 401 (token no longer valid) or 403 (origin/host refused) clears the pairing, so nothing is sent
 * again until the user pastes a new code. An unreachable server, a non-200 or a time-out counts as
 * the desktop going away: the timeline is switched off as on a `stop`, and the loop retries quietly,
 * 2 s after the first error, backing off to 10 s.
 */

/** A little above the desktop's 25 s long-poll. */
export const POLL_TIMEOUT_MS = 30_000;
export const REQUEST_TIMEOUT_MS = 10_000;
export const ERROR_PAUSE_MS = 2_000;
export const MAX_ERROR_PAUSE_MS = 10_000;
/** A poll answered faster than this is followed by a pause of this length, so the loop never spins. */
export const MIN_POLL_GAP_MS = 1_000;

export type Pairing = { port: number; token: string };

export type WorkerEnv = {
  fetch: typeof fetch;
  /** This extension's id; messages from anyone else are dropped. */
  extensionId: string;
  getPairing(): Promise<Pairing | null>;
  /** Forgets the pairing after a 401/403 and leaves a note for the options page. */
  clearPairing(): Promise<void>;
  /** The content script's on/off flag (chrome.storage.local `active`). */
  setActive(on: boolean): Promise<void>;
  /**
   * Makes sure there is an X home tab to read: the remembered one, a user's x.com/home tab, or a new
   * minimized window. True when the tab has just been loaded (opened, or the extension's own tab sent
   * back to /home), so a refresh need not reload it again.
   */
  ensureTab(): Promise<boolean>;
  /** True when the chosen tab is in a window the extension opened itself. */
  ownsTab(): Promise<boolean>;
  chosenTabId(): Promise<number | null>;
  /** Closes the tab the extension opened (never a user's tab, never a whole window) and forgets the chosen tab. */
  closeOwnedTab(): Promise<void>;
  /**
   * If the extension owns the chosen tab: reloads it when it shows /home, otherwise sends it back to
   * x.com/home; then waits until it has loaded. Never touches a user's tab.
   */
  reloadTab(): Promise<void>;
  /** Asks the chosen tab's content script to send its read again now. */
  rereadTab(): Promise<void>;
  openPopup(url: string): Promise<void>;
  /**
   * Makes sure the extension's own notifications tab is open: next to its timeline tab when it owns
   * that one, else in a new minimized window. Never a user's tab.
   */
  ensureNotificationsTab(): Promise<void>;
  /** Closes the notifications tab while it is still the extension's (only that tab) and forgets it. */
  closeNotificationsTab(): Promise<void>;
  /** The notifications tab's id while it is still the extension's, else null (forgets it otherwise). */
  notificationsTabId(): Promise<number | null>;
  /**
   * The stored notifications tab, read without any tab lookup and never forgetting it: what the read
   * path compares a sender with, so a message can never make the extension lose track of its tab.
   */
  storedNotificationsTab(): Promise<{ tabId: number; windowId: number } | null>;
  /** Asks the notifications tab's content script to send its read again now. */
  rereadNotifications(): Promise<void>;
  /** Reloads the notifications tab (or sends it back to /notifications) while it is still the extension's. */
  reloadNotificationsTab(): Promise<void>;
  now(): number;
  sleep(ms: number): Promise<void>;
};

/** `stale`: the pairing changed while the request was out, so its answer was dropped. */
export type Outcome = 'ok' | 'unpaired' | 'rejected' | 'error' | 'stale';

export type MessageSender = { id?: string; tab?: { id?: number; url?: string; windowId?: number } };

export type Worker = {
  pollOnce(): Promise<Outcome>;
  forwardRead(msg: { status: string; posts: unknown[]; notificationCount?: unknown }): Promise<Outcome>;
  hello(): Promise<Outcome>;
  /** Hello, then long-polls until the pairing is gone or rejected. Only one loop runs at a time. */
  run(): Promise<void>;
  /**
   * A `{type:'read'}` from a content script, forwarded only while switched on: a timeline read only
   * from the chosen X tab, a `kind: 'notifications'` read only from the notifications tab.
   */
  handleMessage(msg: unknown, sender: MessageSender): Promise<void>;
  /** The stored pairing changed (saved or removed): switch off and drop answers to old requests. */
  pairingChanged(): Promise<void>;
  /** Same as a `refresh` command; used when a popup the extension opened (maybe a sign-in) is closed. */
  refresh(): Promise<void>;
  status(): { connected: boolean };
};

type Called = { kind: 'ok'; res: Response } | { kind: Exclude<Outcome, 'ok'> };

export function createWorker(env: WorkerEnv): Worker {
  let active = false;
  /** True once the timeline has been switched off, so a run of errors stops only once. */
  let stopped = false;
  /** The last request reached the desktop (shown on the options page). */
  let online = false;
  /**
   * Set whenever the extension switched itself off for an error, a rejection or a new pairing, and
   * cleared only by a successful hello: the hello is what makes the desktop send `start` again. It is
   * kept apart from `online` because a poll running alongside a failed read can still succeed.
   */
  let needsHello = true;
  let running = false;
  let generation = 0;
  const inflight = new Set<AbortController>();
  /** Commands and popup-close refreshes run one at a time, in order, on this chain. */
  let chain: Promise<void> = Promise.resolve();

  async function quietly(fn: () => Promise<unknown>): Promise<void> {
    try {
      await fn();
    } catch {
      // A closed window or a missing tab must not break the loop.
    }
  }

  function serial(fn: () => Promise<unknown>): Promise<void> {
    const next = chain.then(() => quietly(fn));
    chain = next;
    return next;
  }

  async function switchOff(): Promise<void> {
    active = false;
    stopped = true;
    await quietly(() => env.setActive(false));
    await quietly(() => env.closeOwnedTab());
    await quietly(() => env.closeNotificationsTab());
  }

  async function wentAway(): Promise<void> {
    online = false;
    needsHello = true;
    if (!stopped) await switchOff();
  }

  async function call(method: 'GET' | 'POST', path: string, body: unknown, timeoutMs: number): Promise<Called> {
    const pairing = await env.getPairing();
    if (!pairing) return { kind: 'unpaired' };
    const gen = generation;
    const ctl = new AbortController();
    inflight.add(ctl);
    const timer = setTimeout(() => ctl.abort(), timeoutMs);
    let res: Response;
    try {
      res = await env.fetch(`http://127.0.0.1:${pairing.port}${path}`, {
        method,
        headers:
          method === 'POST'
            ? { Authorization: `Bearer ${pairing.token}`, 'Content-Type': 'application/json' }
            : { Authorization: `Bearer ${pairing.token}` },
        body: body === undefined ? undefined : JSON.stringify(body),
        credentials: 'omit',
        cache: 'no-store',
        referrerPolicy: 'no-referrer',
        signal: ctl.signal,
      });
    } catch {
      if (gen !== generation) return { kind: 'stale' };
      await wentAway();
      return { kind: 'error' };
    } finally {
      clearTimeout(timer);
      inflight.delete(ctl);
    }
    if (gen !== generation) return { kind: 'stale' };
    if (res.status === 401 || res.status === 403) {
      online = false;
      needsHello = true;
      if (!stopped) await switchOff();
      await quietly(() => env.clearPairing());
      return { kind: 'rejected' };
    }
    if (!res.ok) {
      await wentAway();
      return { kind: 'error' };
    }
    online = true;
    return { kind: 'ok', res };
  }

  async function runCommand(cmd: Command): Promise<void> {
    switch (cmd.type) {
      case 'start': {
        const gen = generation;
        active = true;
        stopped = false;
        await env.setActive(true);
        await env.ensureTab();
        // Disconnected, stopped or re-paired while the tab was opening: don't leave a stray tab behind.
        if (gen !== generation || !active) {
          await switchOff();
          return;
        }
        await env.rereadTab();
        return;
      }
      case 'stop':
        await switchOff();
        return;
      case 'refresh': {
        if (!active) return;
        const gen = generation;
        const fresh = await env.ensureTab();
        if (gen !== generation || !active) {
          await switchOff();
          return;
        }
        if (!fresh && (await env.ownsTab())) await env.reloadTab();
        await env.rereadTab();
        // Only a notifications tab that is open (and still the extension's) is reloaded.
        if ((await env.notificationsTabId()) !== null) {
          await env.reloadNotificationsTab();
          await env.rereadNotifications();
        }
        return;
      }
      case 'startNotifications': {
        if (!active) return;
        const gen = generation;
        await env.ensureNotificationsTab();
        // Disconnected, stopped or re-paired while the tab was opening: don't leave a stray tab behind.
        if (gen !== generation || !active) {
          await switchOff();
          return;
        }
        await env.rereadNotifications();
        return;
      }
      case 'stopNotifications':
        await env.closeNotificationsTab();
        return;
      case 'openWindow':
        // readCommands already checked the url; check again right before it is opened.
        if (isAllowedXUrl(cmd.url)) await env.openPopup(cmd.url);
        return;
    }
  }

  async function pollOnce(): Promise<Outcome> {
    const r = await call('GET', '/v1/commands', undefined, POLL_TIMEOUT_MS);
    if (r.kind !== 'ok') return r.kind;
    let json: unknown;
    try {
      json = await r.res.json();
    } catch {
      return 'ok';
    }
    const commands = json !== null && typeof json === 'object' ? (json as { commands?: unknown }).commands : undefined;
    for (const cmd of readCommands(commands)) {
      const gen = generation;
      await serial(() => runCommand(cmd));
      if (gen !== generation) return 'stale';
    }
    return 'ok';
  }

  async function hello(): Promise<Outcome> {
    const r = await call('POST', '/v1/hello', { version: EXT_VERSION }, REQUEST_TIMEOUT_MS);
    if (r.kind === 'ok') needsHello = false;
    return r.kind;
  }

  /** The unread badge as the desktop takes it: a whole number 0..999, or undefined to leave it out. */
  function unreadCount(n: unknown): number | undefined {
    if (typeof n !== 'number' || !Number.isFinite(n)) return undefined;
    return Math.min(Math.max(Math.floor(n), 0), MAX_NOTIFICATION_COUNT);
  }

  async function forwardRead(msg: { status: string; posts: unknown[]; notificationCount?: unknown }): Promise<Outcome> {
    const count = unreadCount(msg.notificationCount);
    const body =
      count === undefined
        ? { status: msg.status, posts: msg.posts }
        : { status: msg.status, posts: msg.posts, notificationCount: count };
    const r = await call('POST', '/v1/read', body, REQUEST_TIMEOUT_MS);
    return r.kind;
  }

  async function forwardNotifications(msg: { status: string; items: unknown[] }): Promise<Outcome> {
    const body = { kind: 'notifications', status: msg.status, items: msg.items };
    const r = await call('POST', '/v1/read', body, REQUEST_TIMEOUT_MS);
    return r.kind;
  }

  async function run(): Promise<void> {
    if (running) return;
    running = true;
    let pause = ERROR_PAUSE_MS;
    try {
      for (;;) {
        const started = env.now();
        let r: Outcome = needsHello ? await hello() : 'ok';
        if (r === 'ok') r = await pollOnce();
        if (r === 'unpaired' || r === 'rejected') return;
        if (r === 'error') {
          await env.sleep(pause);
          pause = Math.min(pause * 2, MAX_ERROR_PAUSE_MS);
          continue;
        }
        pause = ERROR_PAUSE_MS;
        if (r === 'ok' && env.now() - started < MIN_POLL_GAP_MS) await env.sleep(MIN_POLL_GAP_MS);
      }
    } finally {
      running = false;
    }
  }

  async function handleMessage(msg: unknown, sender: MessageSender): Promise<void> {
    if (sender.id !== env.extensionId) return;
    if (msg === null || typeof msg !== 'object') return;
    const { type, kind, status, posts, items, notificationCount } = msg as Record<string, unknown>;
    if (type !== 'read' || typeof status !== 'string') return;
    if (kind !== undefined && kind !== 'notifications') return;
    if (kind === 'notifications' ? !Array.isArray(items) : !Array.isArray(posts)) return;
    const tab = sender.tab;
    if (!tab || typeof tab.id !== 'number' || typeof tab.url !== 'string' || !isAllowedXUrl(tab.url)) return;
    if (!active) return;
    // Read only: compare with the stored tab, never look it up or forget it from here.
    const notifTab = await env.storedNotificationsTab();
    const fromNotifTab = notifTab !== null && tab.id === notifTab.tabId && tab.windowId === notifTab.windowId;
    if (kind === 'notifications') {
      if (!fromNotifTab) return;
      await forwardNotifications({ status, items: (items as unknown[]).slice(0, MAX_SEND_POSTS) });
      return;
    }
    if (fromNotifTab) {
      // The notifications tab landed on a sign-in page, where the reader can only send a timeline
      // read: pass the sign-out on as a notifications read. Any other timeline read from it is dropped.
      if (status === 'signedOut') await forwardNotifications({ status, items: [] });
      return;
    }
    const chosen = await env.chosenTabId();
    if (chosen === null || tab.id !== chosen) return;
    await forwardRead({ status, posts: (posts as unknown[]).slice(0, MAX_SEND_POSTS), notificationCount });
  }

  async function pairingChanged(): Promise<void> {
    generation++;
    online = false;
    needsHello = true;
    for (const ctl of inflight) ctl.abort();
    inflight.clear();
    await switchOff();
  }

  return {
    pollOnce,
    forwardRead,
    hello,
    run,
    handleMessage,
    pairingChanged,
    refresh: () => serial(() => runCommand({ type: 'refresh' })),
    status: () => ({ connected: online }),
  };
}
