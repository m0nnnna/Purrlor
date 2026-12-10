import { intentDone, isAllowedXUrl } from './lib';

/**
 * The X tab the worker reads from, and the popups it opens, with every `chrome` call injected
 * through `api` so the rules are unit-tested with fakes; worker.ts wires the real APIs in.
 *
 * Rules: a tab the user opened is never reloaded, navigated or closed; it is read only while it
 * shows /home. A tab the worker created (in its own minimized window) is marked by `windowId`, and
 * only that tab is ever reloaded, sent back to /home or closed, and only while it is still the
 * worker's: it exists, it is still in that window, and it shows an X page (any path). Once the user
 * moves it to another window or off X it is released: forgotten, never navigated, reloaded or closed.
 * Only the tab is closed, never its window, so tabs the user opened next to it survive (Chrome closes
 * a window when its last tab goes).
 *
 * Needs no `tabs` permission: the host permissions expose `url` for x.com and twitter.com tabs, the
 * only tabs whose url is ever looked at.
 */

export const HOME_URL = 'https://x.com/home';
/** How many popup window ids are remembered; older ones are forgotten. */
export const MAX_POPUPS = 20;

export type TabInfo = { id?: number; url?: string; windowId?: number };

/** `windowId` is set only for a tab in a minimized window the worker created itself. */
export type Chosen = { tabId: number; windowId: number | null };

export type TabsApi = {
  /** The tab, or null when it is gone. */
  getTab(tabId: number): Promise<TabInfo | null>;
  queryTabs(): Promise<TabInfo[]>;
  createWindow(opts: chrome.windows.CreateData): Promise<{ id?: number; tabs?: TabInfo[] } | undefined>;
  reload(tabId: number): Promise<void>;
  /** Navigates a tab; only ever called on a tab the worker created. */
  navigate(tabId: number, url: string): Promise<void>;
  removeTab(tabId: number): Promise<void>;
  sendMessage(tabId: number, msg: unknown): Promise<void>;
  /** Resolves once the tab has finished loading (or after a bounded wait). */
  waitLoaded(tabId: number, alreadyLoading: boolean): Promise<void>;
  /** chrome.storage.session, which content scripts cannot see. */
  load(key: string): Promise<unknown>;
  save(key: string, value: unknown): Promise<void>;
};

const CHOSEN_KEY = 'chosen';
const POPUPS_KEY = 'popups';
/** windowId -> the intent url a popup opened on, for popups that close themselves after the action. */
const INTENTS_KEY = 'popupIntents';

export function isHomeUrl(url: string | undefined): boolean {
  return !!url && isAllowedXUrl(url) && new URL(url).pathname === '/home';
}

/** The id of a tab showing the X home timeline (https, x.com or twitter.com, path /home), if any. */
export function chooseTab(tabs: TabInfo[]): number | null {
  for (const tab of tabs) {
    if (typeof tab.id === 'number' && isHomeUrl(tab.url)) return tab.id;
  }
  return null;
}

export function createTabs(api: TabsApi) {
  let chosenCache: Chosen | null | undefined;

  async function getChosen(): Promise<Chosen | null> {
    if (chosenCache !== undefined) return chosenCache;
    const c = (await api.load(CHOSEN_KEY)) as Chosen | undefined;
    chosenCache = c && typeof c.tabId === 'number' ? { tabId: c.tabId, windowId: c.windowId ?? null } : null;
    return chosenCache;
  }

  async function setChosen(c: Chosen | null): Promise<void> {
    chosenCache = c;
    await api.save(CHOSEN_KEY, c);
  }

  async function getPopups(): Promise<number[]> {
    const p = await api.load(POPUPS_KEY);
    return Array.isArray(p) ? p.filter((n): n is number => typeof n === 'number') : [];
  }

  /** The worker may still act on its tab: it exists, is in the window made for it, and shows an X page. */
  function stillOwned(cur: Chosen, tab: TabInfo | null): boolean {
    return cur.windowId !== null && !!tab && tab.windowId === cur.windowId && !!tab.url && isAllowedXUrl(tab.url);
  }

  /** Sends the worker's own tab to x.com/home (never called for a user's tab). */
  async function goHome(tabId: number): Promise<void> {
    const loaded = api.waitLoaded(tabId, true);
    await api.navigate(tabId, HOME_URL);
    await loaded;
  }

  /**
   * Makes sure there is an X home tab to read: the remembered one, a user's x.com/home tab, or a new
   * minimized window. Resolves true when the tab has just been loaded (opened, or the worker's own tab
   * sent back to /home from the login page or wherever it was), so a refresh need not reload it again.
   */
  async function ensureTab(): Promise<boolean> {
    const cur = await getChosen();
    if (cur) {
      const tab = await api.getTab(cur.tabId);
      if (stillOwned(cur, tab)) {
        if (!isHomeUrl(tab!.url)) {
          await goHome(cur.tabId);
          return true;
        }
        await api.waitLoaded(cur.tabId, false);
        return false;
      }
      // A user's tab is kept only while it shows /home; an owned tab the user adopted is released.
      if (cur.windowId === null && tab && chooseTab([tab]) !== null) {
        await api.waitLoaded(cur.tabId, false);
        return false;
      }
      await setChosen(null);
    }
    const reuse = chooseTab(await api.queryTabs());
    if (reuse !== null) {
      await setChosen({ tabId: reuse, windowId: null });
      await api.waitLoaded(reuse, false);
      return false;
    }
    const win = await api.createWindow({ url: HOME_URL, state: 'minimized', focused: false });
    const tabId = win?.tabs?.[0]?.id;
    if (!win || win.id === undefined || tabId === undefined) return false;
    await setChosen({ tabId, windowId: win.id });
    await api.waitLoaded(tabId, false);
    return true;
  }

  /** Reloads the worker's own tab, or sends it back to /home if it is elsewhere. A user's tab is left alone. */
  async function reloadTab(): Promise<void> {
    const cur = await getChosen();
    if (!cur || cur.windowId === null) return;
    const tab = await api.getTab(cur.tabId);
    if (!stillOwned(cur, tab)) {
      await setChosen(null);
      return;
    }
    if (!isHomeUrl(tab!.url)) {
      await goHome(cur.tabId);
      return;
    }
    const loaded = api.waitLoaded(cur.tabId, true);
    await api.reload(cur.tabId);
    await loaded;
  }

  /** Closes the tab the worker created while it is still the worker's (never a user's) and forgets the chosen tab. */
  async function closeOwnedTab(): Promise<void> {
    const cur = await getChosen();
    await setChosen(null);
    if (!cur || cur.windowId === null) return;
    const tab = await api.getTab(cur.tabId);
    if (stillOwned(cur, tab)) await api.removeTab(cur.tabId).catch(() => {});
  }

  async function rereadTab(): Promise<void> {
    const cur = await getChosen();
    if (cur) await api.sendMessage(cur.tabId, { type: 'reread' }).catch(() => {});
  }

  async function getIntents(): Promise<Record<string, string>> {
    const raw = await api.load(INTENTS_KEY);
    const out: Record<string, string> = {};
    if (raw !== null && typeof raw === 'object' && !Array.isArray(raw)) {
      for (const [k, v] of Object.entries(raw)) if (typeof v === 'string') out[k] = v;
    }
    return out;
  }

  async function openPopup(url: string): Promise<void> {
    const win = await api.createWindow({ url, type: 'popup', width: 520, height: 700 });
    if (win?.id === undefined) return;
    const popups = [...(await getPopups()), win.id].slice(-MAX_POPUPS);
    await api.save(POPUPS_KEY, popups);
    // Only a popup that opened on an intent page may close itself, and only its own window.
    const intents = Object.fromEntries(Object.entries(await getIntents()).filter(([id]) => popups.includes(Number(id))));
    if (isAllowedXUrl(url) && new URL(url).pathname.startsWith('/intent/')) intents[String(win.id)] = url;
    await api.save(INTENTS_KEY, intents);
  }

  /**
   * A tab in a window navigated. Returns the window to close when it is a popup the worker opened on
   * an intent page and it has now left the intent flow for an X page that is not a sign-in page (the
   * user acted); null otherwise. The window is forgotten as an intent popup so it is only closed once.
   */
  async function popupNavigated(windowId: number, url: string | undefined): Promise<number | null> {
    if (!url) return null;
    const intents = await getIntents();
    const start = intents[String(windowId)];
    if (!start || !(await getPopups()).includes(windowId) || !intentDone(start, url)) return null;
    delete intents[String(windowId)];
    await api.save(INTENTS_KEY, intents);
    return windowId;
  }

  /** A tab closed: forget it if it was the chosen one. */
  async function tabRemoved(tabId: number): Promise<void> {
    if ((await getChosen())?.tabId === tabId) await setChosen(null);
  }

  /** A window closed: true when it was a popup the worker opened (the user may have signed in there). */
  async function windowRemoved(windowId: number): Promise<boolean> {
    const popups = await getPopups();
    if (!popups.includes(windowId)) return false;
    await api.save(
      POPUPS_KEY,
      popups.filter((id) => id !== windowId),
    );
    const intents = await getIntents();
    if (String(windowId) in intents) {
      delete intents[String(windowId)];
      await api.save(INTENTS_KEY, intents);
    }
    return true;
  }

  return {
    ensureTab,
    reloadTab,
    closeOwnedTab,
    rereadTab,
    openPopup,
    popupNavigated,
    tabRemoved,
    windowRemoved,
    ownsTab: async () => (await getChosen())?.windowId != null,
    chosenTabId: async () => (await getChosen())?.tabId ?? null,
  };
}
