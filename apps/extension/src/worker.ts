import { chooseTab, createWorker, type Pairing } from './workerCore';
import { isAllowedXUrl } from './lib';

/**
 * The service worker: wires the real `chrome` APIs into workerCore.ts, which makes every decision.
 *
 * Storage: chrome.storage.local holds `pairing` ({port, token}, written by the options page),
 * `pairingRejected` (set when Purrlor answered 401/403) and `active` (the content script's on/off
 * flag). The tab the worker reads from, and whether it opened that tab's window itself, live in
 * chrome.storage.session, which content scripts cannot see.
 */

const HOME_URL = 'https://x.com/home';
const CHOSEN_KEY = 'chosen';
const ALARM = 'purrlor-x';
const LOAD_TIMEOUT_MS = 15_000;
const TOKEN_RE = /^[0-9a-f]{64}$/;

/** The tab being read. `windowId` is set only for a minimized window the extension created itself. */
type Chosen = { tabId: number; windowId: number | null };

let chosenCache: Chosen | null | undefined;

async function getChosen(): Promise<Chosen | null> {
  if (chosenCache !== undefined) return chosenCache;
  const r = await chrome.storage.session.get(CHOSEN_KEY);
  const c = r[CHOSEN_KEY] as Chosen | undefined;
  chosenCache = c && typeof c.tabId === 'number' ? c : null;
  return chosenCache;
}

async function setChosen(c: Chosen | null): Promise<void> {
  chosenCache = c;
  if (c) await chrome.storage.session.set({ [CHOSEN_KEY]: c });
  else await chrome.storage.session.remove(CHOSEN_KEY);
}

/** Resolves once the tab has finished loading (or after a bounded wait). */
function waitLoaded(tabId: number, alreadyLoading = false): Promise<void> {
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

async function ensureTab(): Promise<void> {
  const cur = await getChosen();
  if (cur) {
    const tab = await chrome.tabs.get(cur.tabId).catch(() => null);
    // Our own window may sit on X's login page; a user's tab is kept only while it shows /home.
    const keep = cur.windowId !== null ? !!tab?.url && isAllowedXUrl(tab.url) : !!tab && chooseTab([tab]) !== null;
    if (keep) {
      await waitLoaded(cur.tabId);
      return;
    }
    await setChosen(null);
  }
  const reuse = chooseTab(await chrome.tabs.query({}));
  if (reuse !== null) {
    await setChosen({ tabId: reuse, windowId: null });
    await waitLoaded(reuse);
    return;
  }
  const win = await chrome.windows.create({ url: HOME_URL, state: 'minimized', focused: false });
  const tabId = win?.tabs?.[0]?.id;
  if (!win || win.id === undefined || tabId === undefined) return;
  await setChosen({ tabId, windowId: win.id });
  await waitLoaded(tabId);
}

async function closeOwnedTab(): Promise<void> {
  const cur = await getChosen();
  await setChosen(null);
  if (cur?.windowId != null) await chrome.windows.remove(cur.windowId).catch(() => {});
}

async function reloadTab(): Promise<void> {
  const cur = await getChosen();
  // Never reload a tab of the user's own.
  if (!cur || cur.windowId === null) return;
  const loaded = waitLoaded(cur.tabId, true);
  await chrome.tabs.reload(cur.tabId);
  await loaded;
}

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
  ensureTab,
  ownsTab: async () => (await getChosen())?.windowId != null,
  chosenTabId: async () => (await getChosen())?.tabId ?? null,
  closeOwnedTab,
  reloadTab,
  rereadTab: async () => {
    const cur = await getChosen();
    if (cur) await chrome.tabs.sendMessage(cur.tabId, { type: 'reread' }).catch(() => {});
  },
  openPopup: async (url) => {
    await chrome.windows.create({ url, type: 'popup', width: 520, height: 700 });
  },
  now: () => Date.now(),
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
});

chrome.runtime.onMessage.addListener((msg: unknown, sender, sendResponse) => {
  if (sender.id !== chrome.runtime.id) return;
  if (msg !== null && typeof msg === 'object' && (msg as { type?: unknown }).type === 'status') {
    if (sender.url?.startsWith(chrome.runtime.getURL('options.html'))) sendResponse(core.status());
    return;
  }
  void core.handleMessage(msg, sender);
});

chrome.storage.onChanged.addListener((changes, area) => {
  if (area !== 'local' || !('pairing' in changes)) return;
  void core.pairingChanged().then(() => core.run());
});

chrome.tabs.onRemoved.addListener((tabId) => {
  void getChosen().then((c) => (c?.tabId === tabId ? setChosen(null) : undefined));
});

chrome.windows.onRemoved.addListener((windowId) => {
  void getChosen().then((c) => (c?.windowId === windowId ? setChosen(null) : undefined));
});

// The worker restarts often; each restart keeps the alarm and the loop going.
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name !== ALARM) return;
  void core.hello().then(() => core.run());
});

void (async () => {
  // Off until the desktop says start (it re-sends start after a hello).
  await chrome.storage.local.set({ active: false }).catch(() => {});
  await chrome.alarms.create(ALARM, { periodInMinutes: 1 });
  void core.run();
})();
