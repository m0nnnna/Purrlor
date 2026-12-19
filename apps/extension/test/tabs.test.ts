import { describe, expect, it } from 'vitest';
import { createWorker } from '../src/workerCore';
import { chooseTab, createTabs, HOME_URL, MAX_POPUPS, NOTIFICATIONS_URL, type TabInfo, type TabsApi } from '../src/tabs';

/** A fake browser: tabs by id, session storage, and a log of every call that changes a tab or window. */
function fake(
  opts: {
    tabs?: TabInfo[];
    chosen?: { tabId: number; windowId: number | null };
    notifications?: { tabId: number; windowId: number };
    windows?: number[];
    store?: Map<string, unknown>;
    /** New tabs start as Chrome reports them before the first commit: url '', target in pendingUrl. */
    loading?: boolean;
  } = {},
) {
  const tabs = new Map<number, TabInfo>((opts.tabs ?? []).map((t) => [t.id!, { ...t }]));
  const tabWindows = [...tabs.values()].map((t) => t.windowId).filter((w): w is number => w !== undefined);
  const windows = new Set<number>([...(opts.windows ?? []), ...tabWindows]);
  const store = opts.store ?? new Map<string, unknown>();
  if (opts.chosen) store.set('chosen', opts.chosen);
  if (opts.notifications) store.set('notificationsTab', opts.notifications);
  const log: string[] = [];
  const messages: { id: number; msg: unknown }[] = [];
  const windowOpts: chrome.windows.CreateData[] = [];
  const minimized: number[] = [];
  let style: 'minimized' | 'small' = 'minimized';
  let nextWindow = 100;
  let nextTab = 500;
  const api: TabsApi = {
    getTab: async (id) => tabs.get(id) ?? null,
    queryTabs: async () => [...tabs.values()],
    createWindow: async (o) => {
      const id = nextWindow++;
      windows.add(id);
      const url = o.url as string;
      const tab: TabInfo = opts.loading
        ? { id: nextTab++, url: '', pendingUrl: url, windowId: id }
        : { id: nextTab++, url, windowId: id };
      tabs.set(tab.id!, tab);
      windowOpts.push(o);
      log.push(`createWindow(${o.type ?? 'normal'},${o.url})`);
      return { id, tabs: [{ ...tab }] };
    },
    windowStyle: async () => style,
    minimizeWindow: async (id) => {
      minimized.push(id);
    },
    createTab: async (o) => {
      log.push(`createTab(${o.windowId},${o.url})`);
      if (!windows.has(o.windowId)) throw new Error('No window with id');
      const tab: TabInfo = opts.loading
        ? { id: nextTab++, url: '', pendingUrl: o.url, windowId: o.windowId }
        : { id: nextTab++, url: o.url, windowId: o.windowId };
      tabs.set(tab.id!, tab);
      return { ...tab };
    },
    reload: async (id) => {
      log.push(`reload(${id})`);
    },
    navigate: async (id, url) => {
      log.push(`navigate(${id},${url})`);
      tabs.get(id)!.url = url;
    },
    removeTab: async (id) => {
      log.push(`removeTab(${id})`);
      if (!tabs.delete(id)) throw new Error('No tab with id');
    },
    sendMessage: async (id, msg) => {
      log.push(`sendMessage(${id})`);
      messages.push({ id, msg });
    },
    waitLoaded: async () => {},
    load: async (k) => store.get(k),
    save: async (k, v) => {
      if (v === null) store.delete(k);
      else store.set(k, v);
    },
  };
  return { api, log, messages, tabs, store, windows, windowOpts, minimized, setStyle: (v: 'minimized' | 'small') => (style = v), t: createTabs(api) };
}

const OWNED = { tabId: 1, windowId: 9 };
const USERS = { tabId: 2, windowId: null };

describe('the tab the worker created', () => {
  it('on start, an owned tab left on the login page is sent back to /home, not reloaded', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/i/flow/login', windowId: 9 }], chosen: OWNED });
    await expect(f.t.ensureTab()).resolves.toBe(true);
    expect(f.log).toEqual([`navigate(1,${HOME_URL})`]);
  });

  it('on refresh, an owned tab on the login page or a profile page is sent back to /home', async () => {
    for (const url of ['https://x.com/i/flow/login', 'https://twitter.com/someone']) {
      const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 9 }], chosen: OWNED });
      await f.t.ensureTab();
      f.tabs.get(1)!.url = url;
      await f.t.reloadTab();
      expect(f.log).toEqual([`navigate(1,${HOME_URL})`]);
    }
  });

  it('on refresh, an owned tab already on /home is reloaded', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 9 }], chosen: OWNED });
    await expect(f.t.ensureTab()).resolves.toBe(false);
    await f.t.reloadTab();
    expect(f.log).toEqual(['reload(1)']);
  });

  it('stop closes only the owned tab, never its window', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 9 }, { id: 3, url: 'https://example.com/' }], chosen: OWNED });
    await f.t.closeOwnedTab();
    expect(f.log).toEqual(['removeTab(1)']);
    expect(f.tabs.has(3)).toBe(true);
    await expect(f.t.ownsTab()).resolves.toBe(false);
  });

  it('closing a tab that is already gone does not throw', async () => {
    const f = fake({ chosen: OWNED });
    await expect(f.t.closeOwnedTab()).resolves.toBeUndefined();
  });

  it('opens a new minimized window when there is no X home tab, and owns its tab', async () => {
    const f = fake({ tabs: [{ id: 3, url: 'https://x.com/someone' }] });
    await expect(f.t.ensureTab()).resolves.toBe(true);
    expect(f.log).toEqual([`createWindow(normal,${HOME_URL})`]);
    await expect(f.t.ownsTab()).resolves.toBe(true);
    await expect(f.t.chosenTabId()).resolves.toBe(500);
  });

  it('forgets the owned tab once it is closed', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 9 }], chosen: OWNED });
    await f.t.tabRemoved(1);
    await expect(f.t.chosenTabId()).resolves.toBeNull();
  });
});

describe('an owned tab the user adopted is released, never touched', () => {
  const adopted = [
    ['navigated to another site (no url without the tabs permission)', { id: 1, windowId: 9 }],
    ['navigated to a non-X url', { id: 1, url: 'https://example.com/', windowId: 9 }],
    ['moved to another window, on a profile', { id: 1, url: 'https://x.com/someone', windowId: 4 }],
    ['moved to another window on the login page', { id: 1, url: 'https://x.com/i/flow/login', windowId: 4 }],
  ] as const;

  it.each(adopted)('on start: %s => released, and a new window is opened', async (_, tab) => {
    const f = fake({ tabs: [{ ...tab }], chosen: OWNED });
    await expect(f.t.ensureTab()).resolves.toBe(true);
    expect(f.log).toEqual([`createWindow(normal,${HOME_URL})`]);
    await expect(f.t.chosenTabId()).resolves.toBe(500);
    expect(f.tabs.get(1)).toEqual(tab);
  });

  it.each(adopted)('on refresh: %s => released, not reloaded or navigated', async (_, tab) => {
    const f = fake({ tabs: [{ ...tab }], chosen: OWNED });
    await f.t.reloadTab();
    expect(f.log).toEqual([]);
    await expect(f.t.chosenTabId()).resolves.toBeNull();
  });

  it.each(adopted)('on stop or boot: %s => forgotten, not closed', async (_, tab) => {
    const f = fake({ tabs: [{ ...tab }], chosen: OWNED });
    await f.t.closeOwnedTab();
    expect(f.log).toEqual([]);
    expect(f.tabs.has(1)).toBe(true);
    await expect(f.t.chosenTabId()).resolves.toBeNull();
  });

  it('a released tab on /home in another window is then reused as a user tab, never closed', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 4 }], chosen: OWNED });
    await expect(f.t.ensureTab()).resolves.toBe(false);
    await expect(f.t.ownsTab()).resolves.toBe(false);
    await f.t.closeOwnedTab();
    expect(f.log).toEqual([]);
  });
});

describe("the user's own tab", () => {
  it('reuses an already open x.com/home tab, whose url the host permission exposes', async () => {
    // Without the `tabs` permission Chrome leaves `url` out for every other site.
    const f = fake({ tabs: [{ id: 4 }, { id: 2, url: 'https://x.com/home' }] });
    await expect(f.t.ensureTab()).resolves.toBe(false);
    await expect(f.t.chosenTabId()).resolves.toBe(2);
    await expect(f.t.ownsTab()).resolves.toBe(false);
    expect(f.log).toEqual([]);
  });

  it('is never reloaded, navigated or closed', async () => {
    const f = fake({ tabs: [{ id: 2, url: 'https://x.com/home' }], chosen: USERS });
    await f.t.ensureTab();
    await f.t.reloadTab();
    f.tabs.get(2)!.url = 'https://x.com/i/flow/login';
    await f.t.reloadTab();
    await f.t.closeOwnedTab();
    expect(f.log).toEqual([]);
    expect(f.tabs.has(2)).toBe(true);
  });

  it('is let go (not navigated) once it leaves /home, and a new window is opened instead', async () => {
    const f = fake({ tabs: [{ id: 2, url: 'https://x.com/someone' }], chosen: USERS });
    await f.t.ensureTab();
    expect(f.log).toEqual([`createWindow(normal,${HOME_URL})`]);
    expect(f.tabs.get(2)!.url).toBe('https://x.com/someone');
  });
});

describe('popups', () => {
  it('a closed popup the worker opened is reported, once; other windows are not', async () => {
    const f = fake();
    await f.t.openPopup('https://x.com/i/flow/login');
    expect(f.log).toEqual(['createWindow(popup,https://x.com/i/flow/login)']);
    await expect(f.t.windowRemoved(55)).resolves.toBe(false);
    await expect(f.t.windowRemoved(100)).resolves.toBe(true);
    await expect(f.t.windowRemoved(100)).resolves.toBe(false);
  });

  it('remembers only the latest popups', async () => {
    const f = fake();
    for (let i = 0; i < MAX_POPUPS + 5; i++) await f.t.openPopup('https://x.com/home');
    expect(f.store.get('popups')).toHaveLength(MAX_POPUPS);
    await expect(f.t.windowRemoved(100)).resolves.toBe(false);
    await expect(f.t.windowRemoved(100 + MAX_POPUPS + 4)).resolves.toBe(true);
  });
});

describe('intent popups', () => {
  const LIKE = 'https://x.com/intent/like?tweet_id=1';

  it('reports the window once the popup leaves the intent page for another X page', async () => {
    const f = fake();
    await f.t.openPopup(LIKE);
    await expect(f.t.popupNavigated(100, 'https://x.com/intent/like?tweet_id=1')).resolves.toBeNull();
    await expect(f.t.popupNavigated(100, 'https://x.com/i/flow/login')).resolves.toBeNull();
    await expect(f.t.popupNavigated(100, 'https://x.com/home')).resolves.toBe(100);
    await expect(f.t.popupNavigated(100, 'https://x.com/home')).resolves.toBeNull();
  });

  it('never reports a compose draft with text', async () => {
    const f = fake();
    await f.t.openPopup('https://x.com/intent/post?text=hi');
    await expect(f.t.popupNavigated(100, 'https://x.com/home')).resolves.toBeNull();
  });

  it('never reports compose, post or other windows, nor a missing url', async () => {
    const f = fake();
    await f.t.openPopup('https://x.com/compose/post');
    await f.t.openPopup('https://x.com/i/web/status/1');
    await expect(f.t.popupNavigated(100, 'https://x.com/home')).resolves.toBeNull();
    await expect(f.t.popupNavigated(101, 'https://x.com/home')).resolves.toBeNull();
    await expect(f.t.popupNavigated(999, 'https://x.com/home')).resolves.toBeNull();
    await f.t.openPopup(LIKE);
    await expect(f.t.popupNavigated(102, undefined)).resolves.toBeNull();
    await expect(f.t.popupNavigated(102, 'https://evil.example/home')).resolves.toBeNull();
  });

  it('forgets an intent popup the user closed first', async () => {
    const f = fake();
    await f.t.openPopup(LIKE);
    await f.t.windowRemoved(100);
    expect(f.store.get('popupIntents')).toEqual({});
    await expect(f.t.popupNavigated(100, 'https://x.com/home')).resolves.toBeNull();
  });
});

describe('chooseTab', () => {
  it('picks an X home tab and nothing else', () => {
    expect(chooseTab([{ id: 1, url: 'https://x.com/elonmusk' }, { id: 2, url: 'https://x.com/home' }])).toBe(2);
    expect(chooseTab([{ id: 3, url: 'https://x.com/home?foo=1' }])).toBe(3);
    expect(chooseTab([{ id: 4, url: 'https://x.com/homework' }])).toBeNull();
    expect(chooseTab([{ id: 5, url: 'https://evil.com/home' }, { url: 'https://x.com/home' }])).toBeNull();
    expect(chooseTab([{ id: 6, url: 'http://x.com/home' }])).toBeNull();
    expect(chooseTab([{ id: 7 }])).toBeNull();
    expect(chooseTab([])).toBeNull();
  });
});

describe('the notifications tab', () => {
  const OWNED_HOME = { id: 1, url: 'https://x.com/home', windowId: 9 };

  it("is created in the worker's own window, next to its timeline tab", async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`]);
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
    expect(f.tabs.get(500)).toEqual({ id: 500, url: NOTIFICATIONS_URL, windowId: 9 });
  });

  it("gets its own minimized, unfocused window when the timeline tab is the user's", async () => {
    const f = fake({ tabs: [{ id: 2, url: 'https://x.com/home', windowId: 3 }], chosen: USERS });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`createWindow(normal,${NOTIFICATIONS_URL})`]);
    expect(f.windowOpts).toEqual([{ url: NOTIFICATIONS_URL, state: 'minimized', focused: false }]);
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
  });

  it('minimizes a window it just created, because some window managers ignore the creation state', async () => {
    const f = fake();
    await f.t.ensureNotificationsTab();
    expect(f.minimized).toEqual([100]);
  });

  it('opens a small unfocused popup, and does not minimize it, when the user chose the small window', async () => {
    const f = fake();
    f.setStyle('small');
    await f.t.ensureNotificationsTab();
    expect(f.windowOpts).toEqual([{ url: NOTIFICATIONS_URL, type: 'popup', width: 420, height: 320, focused: false }]);
    expect(f.minimized).toEqual([]);
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
  });

  it('uses the small window for the timeline window too', async () => {
    const f = fake();
    f.setStyle('small');
    await f.t.ensureTab();
    expect(f.windowOpts[0]).toMatchObject({ url: HOME_URL, type: 'popup', focused: false });
  });

  it('falls back to the small window when the style cannot be read', async () => {
    const f = fake();
    f.api.windowStyle = async () => {
      throw new Error('storage');
    };
    await f.t.ensureNotificationsTab();
    expect(f.windowOpts[0]).toMatchObject({ type: 'popup', focused: false });
  });

  it('never minimizes anything when it opens its tab in its own window', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    expect(f.minimized).toEqual([]);
  });

  it('keeps the tab when minimizing fails', async () => {
    const f = fake();
    f.api.minimizeWindow = async () => {
      throw new Error('no such window');
    };
    await f.t.ensureNotificationsTab();
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
  });

  it('minimizes the timeline window it creates too', async () => {
    const f = fake();
    await f.t.ensureTab();
    expect(f.minimized).toEqual([100]);
  });

  it('gets its own minimized window when there is no timeline tab', async () => {
    const f = fake();
    await f.t.ensureNotificationsTab();
    expect(f.windowOpts).toEqual([{ url: NOTIFICATIONS_URL, state: 'minimized', focused: false }]);
  });

  it('gets its own window when the owned timeline tab was adopted by the user', async () => {
    const f = fake({ tabs: [{ id: 1, url: 'https://x.com/home', windowId: 4 }], windows: [9], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`createWindow(normal,${NOTIFICATIONS_URL})`]);
  });

  it("falls back to a new minimized window when the owned window is gone", async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    f.windows.delete(9);
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`, `createWindow(normal,${NOTIFICATIONS_URL})`]);
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
  });

  it("never reuses a user's tab that shows x.com/notifications", async () => {
    const users = [
      { id: 2, url: 'https://x.com/notifications', windowId: 3 },
      { id: 4, url: 'https://x.com/notifications', windowId: 9 },
    ];
    const f = fake({ tabs: [OWNED_HOME, ...users], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`]);
    await f.t.reloadNotificationsTab();
    await f.t.closeNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`, 'reload(500)', 'removeTab(500)']);
    expect(f.tabs.get(2)).toEqual(users[0]);
    expect(f.tabs.get(4)).toEqual(users[1]);
  });

  it('a second ensure keeps the same tab', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`]);
  });

  it('an owned notifications tab that wandered elsewhere on X is sent back to /notifications', async () => {
    const f = fake({ tabs: [{ id: 6, url: 'https://x.com/home', windowId: 9 }], notifications: { tabId: 6, windowId: 9 } });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`navigate(6,${NOTIFICATIONS_URL})`]);
    f.log.length = 0;
    f.tabs.get(6)!.url = 'https://x.com/someone';
    await f.t.reloadNotificationsTab();
    expect(f.log).toEqual([`navigate(6,${NOTIFICATIONS_URL})`]);
  });

  it('a notifications sub-tab is left where it is', async () => {
    const f = fake({
      tabs: [{ id: 6, url: 'https://x.com/notifications/mentions', windowId: 9 }],
      notifications: { tabId: 6, windowId: 9 },
    });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([]);
  });

  it('an owned notifications tab on a sign-in page is sent back to /notifications (X redirects it if signed out)', async () => {
    const f = fake({
      tabs: [{ id: 6, url: 'https://x.com/i/flow/login', windowId: 9 }],
      notifications: { tabId: 6, windowId: 9 },
    });
    await f.t.ensureNotificationsTab();
    expect(f.log).toEqual([`navigate(6,${NOTIFICATIONS_URL})`]);
    f.log.length = 0;
    f.tabs.get(6)!.url = 'https://x.com/login';
    await f.t.reloadNotificationsTab();
    expect(f.log).toEqual([`navigate(6,${NOTIFICATIONS_URL})`]);
    await expect(f.t.notificationsTabId()).resolves.toBe(6);
  });

  it('a notifications tab still loading (url empty, pendingUrl on X) stays owned and is closed on stop', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED, loading: true });
    await f.t.ensureNotificationsTab();
    expect(f.tabs.get(500)).toEqual({ id: 500, url: '', pendingUrl: NOTIFICATIONS_URL, windowId: 9 });
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
    await f.t.ensureNotificationsTab();
    await f.t.reloadNotificationsTab();
    await f.t.closeNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`, 'reload(500)', 'removeTab(500)']);
  });

  it('a loading tab whose pendingUrl is not on X is released, not closed', async () => {
    const tab = { id: 6, url: '', pendingUrl: 'https://example.com/', windowId: 9 };
    const f = fake({ tabs: [{ ...tab }], notifications: { tabId: 6, windowId: 9 } });
    await f.t.closeNotificationsTab();
    expect(f.log).toEqual([]);
    expect(f.tabs.get(6)).toEqual(tab);
  });

  it('storedNotificationsTab only reads: no getTab, and it never forgets the tab', async () => {
    const f = fake({
      tabs: [{ id: 6, url: 'https://example.com/', windowId: 4 }],
      notifications: { tabId: 6, windowId: 9 },
    });
    let lookups = 0;
    const getTab = f.api.getTab;
    f.api.getTab = async (id) => {
      lookups++;
      return getTab(id);
    };
    await expect(f.t.storedNotificationsTab()).resolves.toEqual({ tabId: 6, windowId: 9 });
    expect(lookups).toBe(0);
    expect(f.store.get('notificationsTab')).toEqual({ tabId: 6, windowId: 9 });
  });

  const adopted = [
    ['moved to another window', { id: 6, url: 'https://x.com/notifications', windowId: 4 }],
    ['navigated off X', { id: 6, url: 'https://example.com/', windowId: 9 }],
    ['navigated to a page whose url is hidden', { id: 6, windowId: 9 }],
  ] as const;

  it.each(adopted)('%s => released: never navigated, reloaded, closed or messaged', async (_, tab) => {
    for (const act of ['ensure', 'reload', 'close', 'reread'] as const) {
      const f = fake({ tabs: [{ ...tab }], notifications: { tabId: 6, windowId: 9 }, windows: [9] });
      if (act === 'ensure') await f.t.ensureNotificationsTab();
      if (act === 'reload') await f.t.reloadNotificationsTab();
      if (act === 'close') await f.t.closeNotificationsTab();
      if (act === 'reread') await f.t.rereadNotifications();
      expect(f.log.filter((l) => /^(navigate|reload|removeTab|sendMessage)\(6/.test(l)), act).toEqual([]);
      expect(f.tabs.get(6), act).toEqual(tab);
      if (act !== 'ensure') await expect(f.t.notificationsTabId(), act).resolves.toBeNull();
      else await expect(f.t.notificationsTabId(), act).resolves.not.toBe(6);
    }
  });

  it('closeNotificationsTab removes only that tab, never the timeline tab or a user tab in its window', async () => {
    const f = fake({ tabs: [OWNED_HOME, { id: 3, url: 'https://example.com/', windowId: 9 }], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    f.log.length = 0;
    await f.t.closeNotificationsTab();
    expect(f.log).toEqual(['removeTab(500)']);
    expect(f.tabs.has(1)).toBe(true);
    expect(f.tabs.has(3)).toBe(true);
    await expect(f.t.notificationsTabId()).resolves.toBeNull();
    await expect(f.t.chosenTabId()).resolves.toBe(1);
  });

  it('closing a notifications tab that is already gone does not throw', async () => {
    const f = fake({ notifications: { tabId: 6, windowId: 9 } });
    await expect(f.t.closeNotificationsTab()).resolves.toBeUndefined();
    await expect(f.t.notificationsTabId()).resolves.toBeNull();
  });

  it('rereadNotifications messages only the owned notifications tab', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.rereadNotifications();
    expect(f.log).toEqual([]);
    await f.t.ensureNotificationsTab();
    await f.t.rereadNotifications();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`, 'sendMessage(500)']);
  });

  it('only the notifications reread lets a page scroll /notifications; the timeline reread does not', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    await f.t.rereadNotifications();
    await f.t.rereadTab();
    expect(f.messages).toEqual([
      { id: 500, msg: { type: 'reread', notifications: true } },
      { id: OWNED.tabId, msg: { type: 'reread' } },
    ]);
  });

  it('reloadNotificationsTab does nothing when there is none', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.reloadNotificationsTab();
    expect(f.log).toEqual([]);
  });

  it('is forgotten once it is closed, and the timeline tab is kept', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    await f.t.tabRemoved(500);
    await expect(f.t.notificationsTabId()).resolves.toBeNull();
    await expect(f.t.chosenTabId()).resolves.toBe(1);
  });

  it('the ids survive a new createTabs over the same storage (a worker restart)', async () => {
    const f = fake({ tabs: [OWNED_HOME], chosen: OWNED });
    await f.t.ensureNotificationsTab();
    const again = createTabs(f.api);
    await expect(again.notificationsTabId()).resolves.toBe(500);
    await again.closeNotificationsTab();
    expect(f.log).toEqual([`createTab(9,${NOTIFICATIONS_URL})`, 'removeTab(500)']);
  });

  /** Holds the first getTab of tab `id` until `release()`. */
  function holdFirstGetTab(f: ReturnType<typeof fake>, id: number) {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const getTab = f.api.getTab;
    let first = true;
    f.api.getTab = async (tabId) => {
      if (first && tabId === id) {
        first = false;
        await gate;
      }
      return getTab(tabId);
    };
    return release;
  }

  it('a slow ownership check never forgets a newer notifications tab opened meanwhile', async () => {
    const f = fake({
      tabs: [{ id: 6, url: 'https://x.com/notifications', windowId: 4 }],
      notifications: { tabId: 6, windowId: 9 },
      windows: [9],
    });
    const release = holdFirstGetTab(f, 6);
    const check = f.t.notificationsTabId();
    await f.t.ensureNotificationsTab();
    release();
    await expect(check).resolves.toBeNull();
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
  });

  it('a slow close never forgets a newer notifications tab opened meanwhile', async () => {
    const f = fake({
      tabs: [{ id: 6, url: 'https://x.com/notifications', windowId: 9 }],
      notifications: { tabId: 6, windowId: 9 },
    });
    await expect(f.t.notificationsTabId()).resolves.toBe(6);
    f.tabs.get(6)!.windowId = 4; // the user moved it away
    const release = holdFirstGetTab(f, 6);
    const close = f.t.closeNotificationsTab();
    await new Promise((r) => setTimeout(r, 0)); // close is now waiting on its getTab
    await f.t.ensureNotificationsTab();
    release();
    await close;
    await expect(f.t.notificationsTabId()).resolves.toBe(500);
    await f.t.closeNotificationsTab();
    expect(f.log).toEqual([`createWindow(normal,${NOTIFICATIONS_URL})`, 'removeTab(500)']);
  });

  it('the timeline never picks the notifications tab as a user tab, even when it shows /home', async () => {
    const f = fake({ tabs: [{ id: 6, url: 'https://x.com/home', windowId: 4 }], notifications: { tabId: 6, windowId: 4 } });
    await f.t.ensureTab();
    await expect(f.t.chosenTabId()).resolves.toBe(500);
    expect(f.log).toEqual([`createWindow(normal,${HOME_URL})`]);
  });
});

describe('the worker and its tabs together', () => {
  it('a timeline read while the notifications tab is still loading never loses it, and stop closes it', async () => {
    const f = fake({ loading: true });
    let lookups = 0;
    const getTab = f.api.getTab;
    f.api.getTab = async (id) => {
      lookups++;
      return getTab(id);
    };
    const answers = [
      { commands: [{ type: 'start' }] },
      { commands: [{ type: 'startNotifications' }] },
      { commands: [{ type: 'stop' }] },
    ];
    const worker = createWorker({
      fetch: (async (url: RequestInfo | URL) => {
        const body = String(url).endsWith('/v1/commands') ? (answers.shift() ?? { commands: [] }) : { ok: true };
        return new Response(JSON.stringify(body), { status: 200 });
      }) as typeof fetch,
      extensionId: 'self',
      getPairing: async () => ({ port: 47819, token: 'a'.repeat(64) }),
      clearPairing: async () => {},
      setActive: async () => {},
      ensureTab: f.t.ensureTab,
      ownsTab: f.t.ownsTab,
      chosenTabId: f.t.chosenTabId,
      closeOwnedTab: f.t.closeOwnedTab,
      reloadTab: f.t.reloadTab,
      rereadTab: f.t.rereadTab,
      openPopup: f.t.openPopup,
      ensureNotificationsTab: f.t.ensureNotificationsTab,
      closeNotificationsTab: f.t.closeNotificationsTab,
      notificationsTabId: f.t.notificationsTabId,
      storedNotificationsTab: f.t.storedNotificationsTab,
      rereadNotifications: f.t.rereadNotifications,
      reloadNotificationsTab: f.t.reloadNotificationsTab,
      now: () => 0,
      sleep: async () => {},
    });
    await worker.pollOnce();
    await worker.pollOnce();
    // Timeline tab 500 (window 100) and notifications tab 501 next to it, both still loading.
    expect(f.log).toEqual([
      `createWindow(normal,${HOME_URL})`,
      'sendMessage(500)',
      `createTab(100,${NOTIFICATIONS_URL})`,
      'sendMessage(501)',
    ]);
    const before = lookups;
    const timelineTab = { id: 500, url: 'https://x.com/home', windowId: 100 };
    await worker.handleMessage({ type: 'read', status: 'ok', posts: [] }, { id: 'self', tab: timelineTab });
    expect(lookups).toBe(before);
    expect(f.store.get('notificationsTab')).toEqual({ tabId: 501, windowId: 100 });
    await worker.pollOnce();
    expect(f.log.slice(-2)).toEqual(['removeTab(500)', 'removeTab(501)']);
  });
});
