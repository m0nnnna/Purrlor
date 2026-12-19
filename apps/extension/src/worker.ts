import { createTabs } from './tabs';
import { createWorker, type Pairing } from './workerCore';

/**
 * The service worker: wires the real `chrome` APIs into workerCore.ts, which makes every decision.
 *
 * Storage: chrome.storage.local holds `pairing` ({port, token}, written by the options page),
 * `pairingRejected` (set when Purrlor answered 401/403) and `active` (the content script's on/off
 * flag). The tab the worker reads from, whether it created that tab itself, its notifications tab
 * and the popups it opened live in chrome.storage.session, which content scripts cannot see (see
 * tabs.ts for the tab rules).
 */

const ALARM = 'purrlor-x';
const LOAD_TIMEOUT_MS = 15_000;
const TOKEN_RE = /^[0-9a-f]{64}$/;

/** Resolves once the tab has finished loading (or after a bounded wait). */
function waitLoaded(tabId: number, alreadyLoading: boolean): Promise<void> {
  return new Promise((resolve) => {
    const done = () => {
      clearTimeout(timer);
      chrome.tabs.onUpdated.removeListener(onUpdated);
      resolve();
    };
    const onUpdated = (id: number, info: { status?: string }) => {
      if (id === tabId && info.status === 'complete') done();
    };
    const timer = setTimeout(done, LOAD_TIMEOUT_MS);
    chrome.tabs.onUpdated.addListener(onUpdated);
    if (!alreadyLoading) {
      chrome.tabs.get(tabId).then(
        (t) => {
          if (t.status === 'complete') done();
        },
        () => done(),
      );
    }
  });
}

const tabs = createTabs({
  getTab: (tabId) => chrome.tabs.get(tabId).catch(() => null),
  queryTabs: () => chrome.tabs.query({}),
  createWindow: (opts) => chrome.windows.create(opts),
  windowStyle: async () => ((await chrome.storage.local.get('windowStyle')).windowStyle === 'minimized' ? 'minimized' : 'small'),
  minimizeWindow: async (id) => {
    await chrome.windows.update(id, { state: 'minimized' });
  },
  // A background tab in the worker's own window; needs no extra permission.
  createTab: ({ windowId, url }) => chrome.tabs.create({ windowId, url, active: false }),
  reload: (tabId) => chrome.tabs.reload(tabId),
  navigate: async (tabId, url) => {
    await chrome.tabs.update(tabId, { url });
  },
  removeTab: (tabId) => chrome.tabs.remove(tabId),
  sendMessage: async (tabId, msg) => {
    await chrome.tabs.sendMessage(tabId, msg);
  },
  waitLoaded,
  load: async (key) => (await chrome.storage.session.get(key))[key],
  save: (key, value) => (value === null ? chrome.storage.session.remove(key) : chrome.storage.session.set({ [key]: value })),
});

async function getPairing(): Promise<Pairing | null> {
  const { pairing } = await chrome.storage.local.get('pairing');
  if (pairing === null || typeof pairing !== 'object') return null;
  const { port, token } = pairing as Record<string, unknown>;
  if (!Number.isInteger(port) || (port as number) < 1024 || (port as number) > 65535) return null;
  if (typeof token !== 'string' || !TOKEN_RE.test(token)) return null;
  return { port: port as number, token };
}

const core = createWorker({
  fetch: (input, init) => fetch(input, init),
  extensionId: chrome.runtime.id,
  getPairing,
  clearPairing: async () => {
    await chrome.storage.local.set({ pairingRejected: true });
    await chrome.storage.local.remove('pairing');
  },
  setActive: (on) => chrome.storage.local.set({ active: on }),
  ensureTab: tabs.ensureTab,
  ownsTab: tabs.ownsTab,
  chosenTabId: tabs.chosenTabId,
  closeOwnedTab: tabs.closeOwnedTab,
  reloadTab: tabs.reloadTab,
  rereadTab: tabs.rereadTab,
  openPopup: tabs.openPopup,
  ensureNotificationsTab: tabs.ensureNotificationsTab,
  closeNotificationsTab: tabs.closeNotificationsTab,
  notificationsTabId: tabs.notificationsTabId,
  storedNotificationsTab: tabs.storedNotificationsTab,
  rereadNotifications: tabs.rereadNotifications,
  reloadNotificationsTab: tabs.reloadNotificationsTab,
  now: () => Date.now(),
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
});

/**
 * Boot, once per worker start: switch off until the desktop says start (it re-sends start after a
 * hello) and close the owned timeline and notifications tabs left over from an earlier run (the next
 * start opens new ones; a `stopNotifications` may have been dropped while the desktop thought the
 * extension was offline).
 * Every listener below waits for it, and the loop starts only after it, so the leftover close can
 * never interleave with a start and close the tab that start just chose. Listeners are still added
 * synchronously, as Manifest V3 requires.
 */
const booted: Promise<void> = (async () => {
  await chrome.storage.local.set({ active: false }).catch(() => {});
  await tabs.closeOwnedTab().catch(() => {});
  await tabs.closeNotificationsTab().catch(() => {});
  await chrome.alarms.create(ALARM, { periodInMinutes: 1 }).catch(() => {});
})();

/** Runs `fn` once the boot is done. */
function afterBoot(fn: () => unknown): void {
  void booted.then(fn);
}

chrome.runtime.onMessage.addListener((msg: unknown, sender, sendResponse) => {
  if (sender.id !== chrome.runtime.id) return;
  if (msg !== null && typeof msg === 'object' && (msg as { type?: unknown }).type === 'status') {
    // A read-only answer for the options page; it needs no boot.
    if (sender.url?.startsWith(chrome.runtime.getURL('options.html'))) sendResponse(core.status());
    return;
  }
  afterBoot(() => core.handleMessage(msg, sender));
});

chrome.storage.onChanged.addListener((changes, area) => {
  if (area !== 'local' || !('pairing' in changes)) return;
  afterBoot(() => core.pairingChanged().then(() => core.run()));
});

chrome.tabs.onRemoved.addListener((tabId) => {
  afterBoot(() => tabs.tabRemoved(tabId));
});

// An intent popup (like, repost, reply) closes itself a moment after the user's action takes it off
// the intent page; closing it fires the onRemoved refresh below. Compose and post popups never do.
chrome.tabs.onUpdated.addListener((_tabId, changeInfo, tab) => {
  if (!changeInfo.url || tab.windowId === undefined) return;
  const windowId = tab.windowId;
  afterBoot(async () => {
    const close = await tabs.popupNavigated(windowId, changeInfo.url);
    if (close === null) return;
    await new Promise((resolve) => setTimeout(resolve, 1200));
    await chrome.windows.remove(close).catch(() => {});
  });
});

// A popup we opened was closed: the user may have just signed in there, so look again now.
chrome.windows.onRemoved.addListener((windowId) => {
  afterBoot(() => tabs.windowRemoved(windowId).then((popup) => (popup ? core.refresh() : undefined)));
});

// The worker restarts often; each restart keeps the alarm and the loop going.
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name !== ALARM) return;
  afterBoot(() => core.hello().then(() => core.run()));
});

afterBoot(() => core.run());
