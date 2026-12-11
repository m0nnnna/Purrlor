import { intentDone, isAllowedXUrl, isNotificationsPath } from './lib';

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
 * The notifications tab is a second tab, always the worker's own: never a user's tab, never reused
 * from one (even one showing x.com/notifications). It is created in the worker's own window next to
 * its timeline tab while that tab is still the worker's, else in a new minimized, unfocused window.
 * It follows the same ownership rule (exists, still in that window, shows an X page); once it fails
 * it, it is forgotten and never navigated, reloaded, closed or messaged again. While owned it is sent
 * back to /notifications whenever it is elsewhere on X (a sign-in page or /home included, as the
 * timeline tab is sent back to /home). The timeline never picks it.
 *
 * A tab that is still loading has an empty `url` and its target in `pendingUrl`; both rules read
 * that, so a tab just created is never released before its first page commits.
 *
 * Needs no `tabs` permission: the host permissions expose `url` for x.com and twitter.com tabs, the
 * only tabs whose url is ever looked at.
 */

export const HOME_URL = 'https://x.com/home';
export const NOTIFICATIONS_URL = 'https://x.com/notifications';
/** How many popup window ids are remembered; older ones are forgotten. */
export const MAX_POPUPS = 20;

/** `pendingUrl` is where a tab is still loading to; Chrome leaves `url` empty until that commits. */
export type TabInfo = { id?: number; url?: string; pendingUrl?: string; windowId?: number };

/** The url a tab shows, or the one it is loading when nothing has committed yet. */
export function tabUrl(tab: TabInfo): string | undefined {
  return tab.url || tab.pendingUrl || undefined;
}

/**
 * The ownership rule for a tab the worker created in window `windowId`: it exists, it is still in
 * that window, and it shows (or is still loading) an X page.
 */
export function stillOwnedIn(windowId: number | null, tab: TabInfo | null): boolean {
  if (windowId === null || !tab || tab.windowId !== windowId) return false;
  const url = tabUrl(tab);
  return !!url && isAllowedXUrl(url);
}

/** `windowId` is set only for a tab in a minimized window the worker created itself. */
export type Chosen = { tabId: number; windowId: number | null };

export type TabsApi = {
  /** The tab, or null when it is gone. */
  getTab(tabId: number): Promise<TabInfo | null>;
  queryTabs(): Promise<TabInfo[]>;
  createWindow(opts: chrome.windows.CreateData): Promise<{ id?: number; tabs?: TabInfo[] } | undefined>;
  /** Minimizes a window the worker created; some window managers ignore `state: 'minimized'` at creation. */
  minimizeWindow(windowId: number): Promise<void>;
  /** How the worker's own windows look: out of sight in the taskbar, or small and unfocused in a corner. */
  windowStyle(): Promise<'minimized' | 'small'>;
  /** Opens a background tab in a window the worker created; rejects when the window is gone. */
  createTab(opts: { windowId: number; url: string }): Promise<TabInfo | undefined>;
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
/** The notifications tab: always one the worker created, so its windowId is always set. */
const NOTIFICATIONS_KEY = 'notificationsTab';
const POPUPS_KEY = 'popups';
/** windowId -> the intent url a popup opened on, for popups that close themselves after the action. */
const INTENTS_KEY = 'popupIntents';

export function isHomeUrl(url: string | undefined): boolean {
  return !!url && isAllowedXUrl(url) && new URL(url).pathname === '/home';
}

/** The id of a tab showing the X home timeline (https, x.com or twitter.com, path /home), if any. */
export function chooseTab(tabs: TabInfo[], except: number | null = null): number | null {
  for (const tab of tabs) {
    if (typeof tab.id === 'number' && tab.id !== except && isHomeUrl(tab.url)) return tab.id;
  }
  return null;
}

type Owned = { tabId: number; windowId: number };

const SMALL_WINDOW = { type: 'popup', width: 420, height: 320, focused: false } as const;

export function createTabs(api: TabsApi) {
  /**
   * A window of the worker's own. A minimized page may never render on some systems (X then loads
   * nothing), so the user can choose a small unfocused window instead; it is never one of theirs.
   */
  async function openHelperWindow(url: string) {
    const style = await api.windowStyle().catch(() => 'small' as const);
    if (style === 'small') return api.createWindow({ url, ...SMALL_WINDOW });
    const win = await api.createWindow({ url, state: 'minimized', focused: false });
    // Some window managers ignore the creation state.
    if (win?.id !== undefined) await api.minimizeWindow(win.id).catch(() => undefined);
    return win;
  }

  let chosenCache: Chosen | null | undefined;
  let notifCache: Owned | null | undefined;

  async function getNotif(): Promise<Owned | null> {
    if (notifCache !== undefined) return notifCache;
    const n = (await api.load(NOTIFICATIONS_KEY)) as Owned | undefined;
    // Set meanwhile (by a call that started after this one): that value is newer than the stored one.
    if (notifCache !== undefined) return notifCache;
    const valid = n && typeof n.tabId === 'number' && typeof n.windowId === 'number';
    notifCache = valid ? { tabId: n.tabId, windowId: n.windowId } : null;
    return notifCache;
  }

  async function setNotif(n: Owned | null): Promise<void> {
    notifCache = n;
    await api.save(NOTIFICATIONS_KEY, n);
  }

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
    return stillOwnedIn(cur.windowId, tab);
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
        if (!isHomeUrl(tabUrl(tab!))) {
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
    // Never the notifications tab, even if it shows /home: it is not a user's tab.
    const reuse = chooseTab(await api.queryTabs(), (await getNotif())?.tabId ?? null);
    if (reuse !== null) {
      await setChosen({ tabId: reuse, windowId: null });
      await api.waitLoaded(reuse, false);
      return false;
    }
    const win = await openHelperWindow(HOME_URL);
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
    if (!isHomeUrl(tabUrl(tab!))) {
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

  /**
   * The notifications tab, while it is still the worker's: it exists, is in its window and shows an
   * X page. Otherwise it is forgotten (never touched again) and null is returned.
   */
  async function ownedNotif(): Promise<{ cur: Owned; url: string } | null> {
    const cur = await getNotif();
    if (!cur) return null;
    const tab = await api.getTab(cur.tabId);
    if (!stillOwnedIn(cur.windowId, tab)) {
      // Forget only this tab: a newer one may have been opened while getTab was out.
      if ((await getNotif()) === cur) await setNotif(null);
      return null;
    }
    return { cur, url: tabUrl(tab!)! };
  }

  /**
   * The owned notifications tab is somewhere else on X, a sign-in page included: send it back (while
   * signed out X just redirects it to the login page again, from where the reader reports signedOut).
   */
  function wandered(url: string): boolean {
    return !isNotificationsPath(new URL(url).pathname);
  }

  async function goNotifications(tabId: number): Promise<void> {
    const loaded = api.waitLoaded(tabId, true);
    await api.navigate(tabId, NOTIFICATIONS_URL);
    await loaded;
  }

  /** A new notifications tab: next to the worker's own timeline tab, else in a new minimized window. */
  async function openNotifications(): Promise<Owned | null> {
    const chosen = await getChosen();
    if (chosen && chosen.windowId !== null && stillOwned(chosen, await api.getTab(chosen.tabId))) {
      const tab = await api.createTab({ windowId: chosen.windowId, url: NOTIFICATIONS_URL }).catch(() => undefined);
      // The window may have gone since: then createTab rejects and a new window is opened instead.
      if (tab && typeof tab.id === 'number') return { tabId: tab.id, windowId: tab.windowId ?? chosen.windowId };
    }
    const win = await openHelperWindow(NOTIFICATIONS_URL);
    const tabId = win?.tabs?.[0]?.id;
    if (!win || win.id === undefined || tabId === undefined) return null;
    return { tabId, windowId: win.id };
  }

  /** Makes sure the worker's own notifications tab is open and loaded. */
  async function ensureNotificationsTab(): Promise<void> {
    const owned = await ownedNotif();
    if (owned) {
      if (wandered(owned.url)) await goNotifications(owned.cur.tabId);
      else await api.waitLoaded(owned.cur.tabId, false);
      return;
    }
    const opened = await openNotifications();
    if (!opened) return;
    await setNotif(opened);
    await api.waitLoaded(opened.tabId, false);
  }

  /** Reloads the owned notifications tab, or sends it back to /notifications if it wandered off. */
  async function reloadNotificationsTab(): Promise<void> {
    const owned = await ownedNotif();
    if (!owned) return;
    if (wandered(owned.url)) {
      await goNotifications(owned.cur.tabId);
      return;
    }
    const loaded = api.waitLoaded(owned.cur.tabId, true);
    await api.reload(owned.cur.tabId);
    await loaded;
  }

  /** Closes the notifications tab while it is still the worker's (only that tab) and forgets it. */
  async function closeNotificationsTab(): Promise<void> {
    // Forget it first, as closeOwnedTab does, so a tab opened while getTab is out is never forgotten.
    const cur = await getNotif();
    await setNotif(null);
    if (!cur) return;
    if (stillOwnedIn(cur.windowId, await api.getTab(cur.tabId))) await api.removeTab(cur.tabId).catch(() => {});
  }

  async function rereadNotifications(): Promise<void> {
    const owned = await ownedNotif();
    // `notifications: true` lets that page's content script scroll /notifications (only this tab's).
    if (owned) await api.sendMessage(owned.cur.tabId, { type: 'reread', notifications: true }).catch(() => {});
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

  /** A tab closed: forget it if it was the chosen one or the notifications tab. */
  async function tabRemoved(tabId: number): Promise<void> {
    if ((await getChosen())?.tabId === tabId) await setChosen(null);
    if ((await getNotif())?.tabId === tabId) await setNotif(null);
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
    ensureNotificationsTab,
    reloadNotificationsTab,
    closeNotificationsTab,
    rereadNotifications,
    /** The notifications tab's id while it is still the worker's, else null (forgets it otherwise). */
    notificationsTabId: async () => (await ownedNotif())?.cur.tabId ?? null,
    /** The stored notifications tab, read only: no getTab, never forgets it. For the read path. */
    storedNotificationsTab: async (): Promise<{ tabId: number; windowId: number } | null> => {
      const n = await getNotif();
      return n ? { ...n } : null;
    },
  };
}
