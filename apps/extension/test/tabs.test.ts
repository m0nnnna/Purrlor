import { describe, expect, it } from 'vitest';
import { chooseTab, createTabs, HOME_URL, MAX_POPUPS, type TabInfo, type TabsApi } from '../src/tabs';

/** A fake browser: tabs by id, session storage, and a log of every call that changes a tab or window. */
function fake(opts: { tabs?: TabInfo[]; chosen?: { tabId: number; windowId: number | null } } = {}) {
  const tabs = new Map<number, TabInfo>((opts.tabs ?? []).map((t) => [t.id!, { ...t }]));
  const store = new Map<string, unknown>();
  if (opts.chosen) store.set('chosen', opts.chosen);
  const log: string[] = [];
  let nextWindow = 100;
  let nextTab = 500;
  const api: TabsApi = {
    getTab: async (id) => tabs.get(id) ?? null,
    queryTabs: async () => [...tabs.values()],
    createWindow: async (o) => {
      const id = nextWindow++;
      const tab = { id: nextTab++, url: o.url as string, windowId: id };
      tabs.set(tab.id, tab);
      log.push(`createWindow(${o.type ?? 'normal'},${o.url})`);
      return { id, tabs: [tab] };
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
    sendMessage: async (id) => {
      log.push(`sendMessage(${id})`);
    },
    waitLoaded: async () => {},
    load: async (k) => store.get(k),
    save: async (k, v) => {
      if (v === null) store.delete(k);
      else store.set(k, v);
    },
  };
  return { api, log, tabs, store, t: createTabs(api) };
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
