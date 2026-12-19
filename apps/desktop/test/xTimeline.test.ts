import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { X_PARTITION } from '../src/shared/x';
import type { XNotificationsState, XState } from '../src/main/xTimeline';
import { XTimeline, type ReaderHandle, type WindowHandle, type XSession } from '../src/main/xTimeline';
import type { ExtCommand } from '../src/shared/xExtension';

type FakeReader = ReaderHandle & { loads: string[]; destroyed: boolean; finish(): void; navigated(url: string): void; fail(code: number): void };
type FakeWindow = WindowHandle & { url: string; size: { width: number; height: number }; closed: boolean; navigate(url: string): void; userClose(): void };

const raw = (id: string, text = `post ${id}`) => ({
  id,
  time: '2026-12-01T10:00:00Z',
  text,
  author: { name: 'Ann', handle: 'ann', avatar: null },
  images: [],
  counts: { replies: 0, reposts: 0, likes: 0 },
  promoted: false,
});

const HOME = 'https://x.com/home';

type SetupOpts = {
  source?: () => 'window' | 'extension';
  extension?: { online(): boolean; send(cmd: ExtCommand): boolean; openExternal(url: string): void };
};

function setup(cookies: { name: string }[] = [], cookiesGet?: () => Promise<{ name: string }[]>, opts: SetupOpts = {}) {
  const readers: FakeReader[] = [];
  const windows: FakeWindow[] = [];
  const changes: XState[] = [];
  const notifChanges: XNotificationsState[] = [];
  const session: XSession & { clearStorageData: ReturnType<typeof vi.fn>; clearCache: ReturnType<typeof vi.fn>; partition?: string } = {
    clearStorageData: vi.fn(async () => undefined),
    clearCache: vi.fn(async () => undefined),
    cookies: { get: vi.fn(cookiesGet ?? (async () => cookies)) },
  };
  const partitions: string[] = [];
  const timeline = new XTimeline({
    session: (partition) => {
      partitions.push(partition);
      return session;
    },
    createReader: () => {
      let onFinish = () => {};
      let onNavigated = (_url: string) => {};
      let onFailed = (_code: number) => {};
      const r: FakeReader = {
        sender: {},
        loads: [],
        destroyed: false,
        load(url) {
          r.loads.push(url);
        },
        destroy() {
          r.destroyed = true;
        },
        onFinishLoad(cb) {
          onFinish = cb;
        },
        onNavigated(cb) {
          onNavigated = cb;
        },
        onFailed(cb) {
          onFailed = cb;
        },
        fail(code) {
          onFailed(code);
        },
        finish() {
          onFinish();
        },
        navigated(url) {
          onNavigated(url);
        },
      };
      readers.push(r);
      return r;
    },
    createWindow: (url, size) => {
      let onClosed = () => {};
      let onNavigate = (_url: string) => {};
      const w: FakeWindow = {
        url,
        size,
        closed: false,
        close() {
          if (w.closed) return;
          w.closed = true;
          onClosed();
        },
        focus() {},
        onClosed(cb) {
          onClosed = cb;
        },
        onNavigate(cb) {
          onNavigate = cb;
        },
        navigate(to) {
          onNavigate(to);
        },
        userClose() {
          w.close();
        },
      };
      windows.push(w);
      return w;
    },
    onChange: (state) => changes.push(state),
    onNotifications: (state) => notifChanges.push(state),
    source: opts.source ?? (() => 'window'),
    extension: opts.extension ?? { online: () => false, send: () => false, openExternal: () => undefined },
  });
  return { timeline, readers, windows, changes, notifChanges, session, partitions };
}

function setupExt(initial: { online?: boolean; sendOk?: boolean; source?: 'window' | 'extension' } = {}) {
  const ext = {
    isOnline: initial.online ?? true,
    sendOk: initial.sendOk ?? true,
    source: initial.source ?? ('extension' as 'window' | 'extension'),
  };
  const send = vi.fn((_cmd: ExtCommand) => ext.sendOk);
  const openExternal = vi.fn((_url: string) => undefined);
  const t = setup([], undefined, {
    source: () => ext.source,
    extension: { online: () => ext.isOnline, send, openExternal },
  });
  return { ...t, ext, send, openExternal, sent: () => send.mock.calls.map((c) => c[0]) };
}

describe('XTimeline', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('builds one reader when started twice, loading the home timeline', () => {
    const { timeline, readers } = setup();
    timeline.start();
    timeline.start();
    expect(readers).toHaveLength(1);
    expect(readers[0].loads).toEqual(['https://x.com/home']);
    expect(timeline.state().status).toBe('loading');
  });

  it('refreshes every 5 minutes while started, and stops with stop()', () => {
    const { timeline, readers } = setup();
    timeline.start();
    vi.advanceTimersByTime(5 * 60_000);
    expect(readers[0].loads).toHaveLength(2);
    timeline.stop();
    expect(readers[0].destroyed).toBe(true);
    vi.advanceTimersByTime(15 * 60_000);
    expect(readers[0].loads).toHaveLength(2);
  });

  it('ignores a read from a different sender', () => {
    const { timeline, changes } = setup();
    timeline.start();
    changes.length = 0;
    timeline.receive({}, HOME, { status: 'ok', posts: [raw('1')] });
    expect(changes).toEqual([]);
    expect(timeline.state().posts).toEqual([]);
  });

  it('ignores a read from a frame that is not on X', () => {
    const { timeline, readers, changes } = setup();
    timeline.start();
    changes.length = 0;
    timeline.receive(readers[0].sender, 'https://evil.example/home', { status: 'ok', posts: [raw('1')] });
    timeline.receive(readers[0].sender, undefined, { status: 'ok', posts: [raw('1')] });
    expect(changes).toEqual([]);
  });

  it('reports unreadable when the reader ends up off X, and reads nothing there', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const r = readers[0];
    timeline.receive(r.sender, HOME, { status: 'ok', posts: [raw('1')] });
    r.navigated('https://evil.example/');
    expect(timeline.state().status).toBe('unreadable');
    timeline.receive(r.sender, 'https://evil.example/', { status: 'ok', posts: [raw('2')] });
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1']);
    r.navigated(HOME);
    expect(timeline.state().status).toBe('unreadable');
  });

  it('drops posts with a bad id before onChange', () => {
    const { timeline, readers, changes } = setup();
    timeline.start();
    timeline.receive(readers[0].sender, HOME, { status: 'ok', posts: [raw('1'), raw('12/../x'), raw('abc')] });
    const last = changes.at(-1)!;
    expect(last.status).toBe('ok');
    expect(last.posts.map((p) => p.id)).toEqual(['1']);
  });

  it('fires onChange only when status or posts changed', () => {
    const { timeline, readers, changes } = setup();
    timeline.start();
    const before = changes.length;
    timeline.receive(readers[0].sender, HOME, { status: 'ok', posts: [raw('1')] });
    timeline.receive(readers[0].sender, HOME, { status: 'ok', posts: [raw('1')] });
    expect(changes.length).toBe(before + 1);
  });

  it('keeps the previous posts when signed out', () => {
    const { timeline, readers } = setup();
    timeline.start();
    timeline.receive(readers[0].sender, HOME, { status: 'ok', posts: [raw('1')] });
    timeline.receive(readers[0].sender, HOME, { status: 'signedOut', posts: [] });
    expect(timeline.state().status).toBe('signedOut');
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1']);
  });

  it('merges reads of one load by id in order of first appearance, capped at 50', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const s = readers[0].sender;
    timeline.receive(s, HOME, { status: 'ok', posts: [raw('1'), raw('2'), raw('3')] });
    timeline.receive(s, HOME, { status: 'ok', posts: [raw('3', 'edited'), raw('4')] });
    const posts = timeline.state().posts;
    expect(posts.map((p) => p.id)).toEqual(['1', '2', '3', '4']);
    expect(posts[2].text).toBe('edited');
    const many = Array.from({ length: 50 }, (_, i) => raw(String(100 + i)));
    timeline.receive(s, HOME, { status: 'ok', posts: many });
    expect(timeline.state().posts).toHaveLength(50);
    expect(timeline.state().posts[0].id).toBe('1');
  });

  it('keeps the newest first when a later read of the same load has scrolled', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const s = readers[0].sender;
    timeline.receive(s, HOME, { status: 'ok', posts: ['1', '2', '3', '4'].map((id) => raw(id)) });
    timeline.receive(s, HOME, { status: 'ok', posts: ['3', '4', '5', '6'].map((id) => raw(id)) });
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1', '2', '3', '4', '5', '6']);
  });

  it('puts a fresh load first and the previous loads after it', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const s = readers[0].sender;
    timeline.receive(s, HOME, { status: 'ok', posts: [raw('1'), raw('2')] });
    timeline.refresh();
    timeline.receive(s, HOME, { status: 'ok', posts: [raw('3'), raw('1', 'new')] });
    const posts = timeline.state().posts;
    expect(posts.map((p) => p.id)).toEqual(['3', '1', '2']);
    expect(posts[1].text).toBe('new');
    timeline.receive(s, HOME, { status: 'ok', posts: [raw('1', 'new'), raw('4')] });
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['3', '1', '4', '2']);
  });

  it('reports unreadable 12 s after a load that never finished or sent a read', () => {
    const { timeline } = setup();
    timeline.start();
    vi.advanceTimersByTime(11_000);
    expect(timeline.state().status).toBe('loading');
    vi.advanceTimersByTime(1_000);
    expect(timeline.state().status).toBe('unreadable');
  });

  it('reports unreadable at once when the reader page fails to load, but not on ERR_ABORTED', () => {
    const { timeline, readers } = setup();
    timeline.start();
    readers[0].fail(-3);
    expect(timeline.state().status).toBe('loading');
    readers[0].fail(-106);
    expect(timeline.state().status).toBe('unreadable');
  });

  it('reports loading, not unreadable, until 12 s after the page finished loading', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const r = readers[0];
    timeline.receive(r.sender, HOME, { status: 'unreadable', posts: [] });
    expect(timeline.state().status).toBe('loading');
    r.finish();
    vi.advanceTimersByTime(11_000);
    expect(timeline.state().status).toBe('loading');
    vi.advanceTimersByTime(1_000);
    expect(timeline.state().status).toBe('unreadable');
  });

  it('does not report a transient unreadable that an ok replaced', () => {
    const { timeline, readers, changes } = setup();
    timeline.start();
    const r = readers[0];
    r.finish();
    timeline.receive(r.sender, HOME, { status: 'unreadable', posts: [] });
    timeline.receive(r.sender, HOME, { status: 'ok', posts: [raw('1')] });
    vi.advanceTimersByTime(20_000);
    expect(timeline.state().status).toBe('ok');
    expect(changes.some((c) => c.status === 'unreadable')).toBe(false);
  });

  it('reports unreadable at once when it comes after the grace period, and signedOut at once', () => {
    const { timeline, readers } = setup();
    timeline.start();
    const r = readers[0];
    timeline.receive(r.sender, HOME, { status: 'signedOut', posts: [] });
    expect(timeline.state().status).toBe('signedOut');
    r.finish();
    vi.advanceTimersByTime(13_000);
    timeline.receive(r.sender, HOME, { status: 'unreadable', posts: [] });
    expect(timeline.state().status).toBe('unreadable');
  });

  it('refuses a bad action id and opens no window', () => {
    const { timeline, windows } = setup();
    expect(timeline.openAction('like', '123/../x')).toBe(false);
    expect(windows).toHaveLength(0);
  });

  it('opens an action on its intent page in a 520x700 window', () => {
    const { timeline, windows } = setup();
    expect(timeline.openAction('like', '123')).toBe(true);
    expect(windows).toHaveLength(1);
    expect(windows[0].url).toBe('https://x.com/intent/like?tweet_id=123');
    expect(windows[0].size).toEqual({ width: 520, height: 700 });
  });

  it('closes the first action window when a second opens', () => {
    const { timeline, windows } = setup();
    timeline.openAction('like', '1');
    timeline.openAction('compose');
    expect(windows).toHaveLength(2);
    expect(windows[0].closed).toBe(true);
    expect(windows[1].closed).toBe(false);
    expect(windows[1].url).toBe('https://x.com/compose/post');
  });

  it('never closes a compose or draft window when another action opens; disable() still closes it', async () => {
    const { timeline, windows } = setup();
    timeline.openAction('compose', null, 'my draft');
    timeline.openAction('like', '1');
    timeline.openAction('compose');
    timeline.openAction('repost', '2');
    expect(windows.map((w) => w.closed)).toEqual([false, true, false, false]);
    expect(windows[0].url).toBe('https://x.com/intent/post?text=my%20draft');
    await timeline.disable();
    expect(windows.every((w) => w.closed)).toBe(true);
  });

  it('refreshes when a kept draft window is closed by the user', () => {
    const { timeline, windows, readers } = setup();
    timeline.start();
    timeline.openAction('compose', null, 'draft');
    timeline.openAction('like', '1');
    const loads = readers[0].loads.length;
    windows[0].userClose();
    expect(readers[0].loads.length).toBe(loads + 1);
  });

  it('closes an intent window by itself a moment after the action leaves the intent page', () => {
    vi.useFakeTimers();
    try {
      const { timeline, windows, readers } = setup();
      timeline.start();
      timeline.openAction('like', '5');
      windows[0].navigate('https://x.com/intent/like?tweet_id=5');
      windows[0].navigate('https://x.com/i/flow/login');
      vi.advanceTimersByTime(5000);
      expect(windows[0].closed).toBe(false);
      windows[0].navigate('https://x.com/home');
      expect(windows[0].closed).toBe(false);
      vi.advanceTimersByTime(2000);
      expect(windows[0].closed).toBe(true);
      expect(readers[0].loads).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('never auto-closes a compose draft opened with text', () => {
    vi.useFakeTimers();
    try {
      const { timeline, windows } = setup();
      timeline.openAction('compose', null, 'hi');
      windows[0].navigate('https://x.com/home');
      vi.advanceTimersByTime(5000);
      expect(windows[0].closed).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it('never auto-closes compose or an open-post window', () => {
    vi.useFakeTimers();
    try {
      const { timeline, windows } = setup();
      timeline.openAction('compose');
      windows[0].navigate('https://x.com/home');
      vi.advanceTimersByTime(5000);
      expect(windows[0].closed).toBe(false);
      timeline.openAction('open', '7');
      windows[1].navigate('https://x.com/home');
      vi.advanceTimersByTime(5000);
      expect(windows[1].closed).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it('refreshes the reader when an action window closes', () => {
    const { timeline, windows, readers } = setup();
    timeline.start();
    timeline.openAction('reply', '5');
    expect(readers[0].loads).toHaveLength(1);
    windows[0].userClose();
    expect(readers[0].loads).toHaveLength(2);
  });

  it('opens the login window when signed out and closes it on /home, then refreshes', async () => {
    const { timeline, windows, readers } = setup();
    timeline.start();
    await timeline.openLogin();
    await timeline.openLogin();
    expect(windows).toHaveLength(1);
    expect(windows[0].url).toBe('https://x.com/i/flow/login');
    expect(windows[0].size).toEqual({ width: 480, height: 720 });
    windows[0].navigate('https://x.com/i/flow/login?step=2');
    expect(windows[0].closed).toBe(false);
    windows[0].navigate('https://x.com/home');
    expect(windows[0].closed).toBe(true);
    expect(readers[0].loads).toHaveLength(2);
  });

  it('opens X home without closing it on /home when already signed in, and refreshes when it closes', async () => {
    const { timeline, windows, readers } = setup([{ name: 'auth_token' }]);
    timeline.start();
    await timeline.openLogin();
    expect(windows).toHaveLength(1);
    expect(windows[0].url).toBe('https://x.com/home');
    windows[0].navigate('https://x.com/home');
    expect(windows[0].closed).toBe(false);
    expect(readers[0].loads).toHaveLength(1);
    windows[0].userClose();
    expect(readers[0].loads).toHaveLength(2);
  });

  it('enable() opens login only without an auth_token cookie', async () => {
    const without = setup();
    await without.timeline.enable();
    expect(without.windows).toHaveLength(1);
    expect(without.session.cookies.get).toHaveBeenCalledWith({ domain: '.x.com', name: 'auth_token' });
    const signedIn = setup([{ name: 'auth_token' }]);
    await signedIn.timeline.enable();
    expect(signedIn.windows).toHaveLength(0);
  });

  it('enable() opens no window when disable() ran while the cookie lookup was pending', async () => {
    let resolve: (v: { name: string }[]) => void = () => {};
    const { timeline, windows } = setup([], () => new Promise((r) => (resolve = r)));
    const enabling = timeline.enable();
    await timeline.disable();
    resolve([]);
    await enabling;
    expect(windows).toHaveLength(0);
  });

  it('enable() waits for a disable() still clearing the partition', async () => {
    let finishClear: () => void = () => {};
    let cleared = false;
    const t = setup([{ name: 'auth_token' }], async () => (cleared ? [] : [{ name: 'auth_token' }]));
    t.session.clearStorageData.mockImplementation(
      () =>
        new Promise<void>((r) => {
          finishClear = () => {
            cleared = true;
            r();
          };
        })
    );
    const disabling = t.timeline.disable();
    const enabling = t.timeline.enable();
    await Promise.resolve();
    expect(t.session.cookies.get).not.toHaveBeenCalled();
    finishClear();
    await disabling;
    await enabling;
    expect(t.windows).toHaveLength(1);
  });

  it('disable() closes everything, clears the X partition and ignores late reads', async () => {
    const { timeline, readers, windows, changes, session, partitions } = setup();
    timeline.start();
    const sender = readers[0].sender;
    timeline.receive(sender, HOME, { status: 'ok', posts: [raw('1')] });
    await timeline.openLogin();
    timeline.openAction('like', '1');
    await timeline.disable();
    expect(readers[0].destroyed).toBe(true);
    expect(windows.every((w) => w.closed)).toBe(true);
    expect(readers[0].loads).toHaveLength(1);
    expect(partitions).toContain(X_PARTITION);
    expect(partitions.every((p) => p === X_PARTITION)).toBe(true);
    expect(session.clearStorageData).toHaveBeenCalledTimes(1);
    expect(session.clearCache).toHaveBeenCalledTimes(1);
    expect(timeline.state()).toEqual({ status: 'off', posts: [], unread: 0 });
    const count = changes.length;
    timeline.receive(sender, HOME, { status: 'ok', posts: [raw('2')] });
    vi.advanceTimersByTime(20 * 60_000);
    expect(changes.length).toBe(count);
  });
});

describe('XTimeline with the extension as source', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('start() creates no reader and sends start', () => {
    const { timeline, readers, windows, sent } = setupExt();
    timeline.start();
    timeline.start();
    expect(readers).toHaveLength(0);
    expect(windows).toHaveLength(0);
    expect(sent()).toEqual([{ type: 'start' }]);
  });

  it('starts as extensionOffline when the extension is offline, loading when online', () => {
    const off = setupExt({ online: false });
    off.timeline.start();
    expect(off.timeline.state().status).toBe('extensionOffline');
    const on = setupExt({ online: true });
    on.timeline.start();
    expect(on.timeline.state().status).toBe('loading');
  });

  it('shows an ok read and merges reads by id', () => {
    const { timeline, changes } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: ['1', '2', '3', '4'].map((id) => raw(id)) });
    expect(changes.at(-1)!.status).toBe('ok');
    timeline.receiveExtension({ status: 'ok', posts: ['3', '4', '5', '6'].map((id) => raw(id)) });
    expect(timeline.state().status).toBe('ok');
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1', '2', '3', '4', '5', '6']);
  });

  it('runs forged posts through parseXPosts and ignores non-object payloads', () => {
    const { timeline } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('12/3'), raw('7', 'x'.repeat(5000))] });
    const posts = timeline.state().posts;
    expect(posts.map((p) => p.id)).toEqual(['7']);
    expect(posts[0].text.length).toBeLessThanOrEqual(1000);
    expect(() => timeline.receiveExtension(null)).not.toThrow();
    expect(() => timeline.receiveExtension('ok')).not.toThrow();
    expect(() => timeline.receiveExtension({ status: 'ok', posts: 'nope' })).not.toThrow();
    expect(() => timeline.receiveExtension({ status: 'ok', posts: [null, 5, { id: {} }] })).not.toThrow();
  });

  it('ignores reads before start() and after stop()', () => {
    const { timeline, changes, sent } = setupExt();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    expect(changes).toEqual([]);
    timeline.start();
    timeline.stop();
    expect(sent()).toEqual([{ type: 'start' }, { type: 'stop' }]);
    const count = changes.length;
    timeline.receiveExtension({ status: 'ok', posts: [raw('2')] });
    expect(changes.length).toBe(count);
    expect(timeline.state().posts).toEqual([]);
  });

  it('turns ok into extensionOffline after an offline tick, keeping posts, and a later read brings ok back', () => {
    const { timeline, ext } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    ext.isOnline = false;
    vi.advanceTimersByTime(10_000);
    vi.advanceTimersByTime(10_000);
    expect(timeline.state().status).toBe('extensionOffline');
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1']);
    timeline.receiveExtension({ status: 'ok', posts: [raw('2')] });
    expect(timeline.state().status).toBe('ok');
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1', '2']);
  });

  it('goes from extensionOffline to loading when the extension comes online with no read', () => {
    const { timeline, ext } = setupExt({ online: false });
    timeline.start();
    vi.advanceTimersByTime(20_000);
    expect(timeline.state().status).toBe('extensionOffline');
    ext.isOnline = true;
    vi.advanceTimersByTime(10_000);
    expect(timeline.state().status).toBe('loading');
  });

  it('keeps posts on a signedOut read', () => {
    const { timeline } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    timeline.receiveExtension({ status: 'signedOut', posts: [] });
    expect(timeline.state().status).toBe('signedOut');
    expect(timeline.state().posts.map((p) => p.id)).toEqual(['1']);
  });

  it('shows an unreadable read as loading until 12 s after start, then unreadable', () => {
    const { timeline } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'unreadable', posts: [] });
    expect(timeline.state().status).toBe('loading');
    vi.advanceTimersByTime(11_000);
    timeline.receiveExtension({ status: 'unreadable', posts: [] });
    expect(timeline.state().status).toBe('loading');
    vi.advanceTimersByTime(1_000);
    expect(timeline.state().status).toBe('unreadable');
  });

  it('refresh() sends refresh', () => {
    const { timeline, sent } = setupExt();
    timeline.start();
    timeline.refresh();
    expect(sent()).toEqual([{ type: 'start' }, { type: 'refresh' }]);
  });

  it('openAction() sends openWindow, or opens the URL externally when the extension cannot take it', () => {
    const t = setupExt();
    expect(t.timeline.openAction('like', '123')).toBe(true);
    expect(t.sent()).toEqual([{ type: 'openWindow', url: 'https://x.com/intent/like?tweet_id=123', kind: 'like' }]);
    expect(t.openExternal).not.toHaveBeenCalled();
    expect(t.windows).toHaveLength(0);
    const offline = setupExt({ sendOk: false });
    expect(offline.timeline.openAction('like', '123')).toBe(true);
    expect(offline.openExternal).toHaveBeenCalledWith('https://x.com/intent/like?tweet_id=123');
    expect(offline.windows).toHaveLength(0);
  });

  it('openAction() carries draft text to the intent page, in the extension and in a window', () => {
    const ext = setupExt();
    expect(ext.timeline.openAction('compose', null, 'hi')).toBe(true);
    expect(ext.sent()).toEqual([{ type: 'openWindow', url: 'https://x.com/intent/post?text=hi', kind: 'compose' }]);
    const win = setup();
    expect(win.timeline.openAction('compose', null, 'hi')).toBe(true);
    expect(win.windows[0].url).toBe('https://x.com/intent/post?text=hi');
    expect(win.timeline.openAction('notifications')).toBe(true);
    expect(win.windows[1].url).toBe('https://x.com/notifications');
  });

  it('openAction() with a bad id returns false and sends nothing', () => {
    const { timeline, send, openExternal } = setupExt();
    expect(timeline.openAction('like', '1/../x')).toBe(false);
    expect(send).not.toHaveBeenCalled();
    expect(openExternal).not.toHaveBeenCalled();
  });

  it('openLogin() sends openWindow for X home and opens no window or cookie lookup', async () => {
    const { timeline, sent, windows, session } = setupExt();
    await timeline.openLogin();
    expect(sent()).toEqual([{ type: 'openWindow', url: 'https://x.com/home', kind: 'open' }]);
    expect(windows).toHaveLength(0);
    expect(session.cookies.get).not.toHaveBeenCalled();
  });

  it('enable() does nothing', async () => {
    const { timeline, windows, send, session } = setupExt();
    await timeline.enable();
    expect(windows).toHaveLength(0);
    expect(send).not.toHaveBeenCalled();
    expect(session.cookies.get).not.toHaveBeenCalled();
  });

  it('disable() sends stop, wipes the X partition, and no onChange follows later ticks', async () => {
    const { timeline, sent, changes, session, ext } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    await timeline.disable();
    expect(sent().at(-1)).toEqual({ type: 'stop' });
    expect(session.clearStorageData).toHaveBeenCalledTimes(1);
    expect(timeline.state()).toEqual({ status: 'off', posts: [], unread: 0 });
    const count = changes.length;
    ext.isOnline = false;
    vi.advanceTimersByTime(60_000);
    timeline.receiveExtension({ status: 'ok', posts: [raw('2')] });
    expect(changes.length).toBe(count);
  });

  it('restart() after the source flips from window to extension destroys the reader and sends start', () => {
    const { timeline, readers, sent, ext } = setupExt({ source: 'window' });
    timeline.start();
    expect(readers).toHaveLength(1);
    ext.source = 'extension';
    timeline.restart();
    expect(readers[0].destroyed).toBe(true);
    expect(readers).toHaveLength(1);
    expect(sent()).toEqual([{ type: 'start' }]);
  });

  it('restart() does nothing when not started', () => {
    const { timeline, send, readers } = setupExt();
    timeline.restart();
    expect(send).not.toHaveBeenCalled();
    expect(readers).toHaveLength(0);
  });

  it('re-sends start once when the extension comes online after an offline start', () => {
    const { timeline, ext, sent } = setupExt({ online: false });
    timeline.start();
    vi.advanceTimersByTime(20_000);
    expect(sent()).toEqual([{ type: 'start' }]);
    ext.isOnline = true;
    vi.advanceTimersByTime(10_000);
    const again = [{ type: 'start' }, { type: 'start' }, { type: 'stopNotifications' }];
    expect(sent()).toEqual(again);
    vi.advanceTimersByTime(60_000);
    expect(sent()).toEqual(again);
  });

  it('sends no extra start while the extension stays online', () => {
    const { timeline, sent } = setupExt();
    timeline.start();
    vi.advanceTimersByTime(4 * 60_000);
    expect(sent()).toEqual([{ type: 'start' }]);
  });

  it('extensionHello() re-sends start only while started in extension mode', () => {
    const t = setupExt();
    t.timeline.extensionHello();
    expect(t.send).not.toHaveBeenCalled();
    t.timeline.start();
    t.timeline.extensionHello();
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'start' }, { type: 'stopNotifications' }]);
    t.timeline.stop();
    t.send.mockClear();
    t.timeline.extensionHello();
    expect(t.send).not.toHaveBeenCalled();
    const w = setupExt({ source: 'window' });
    w.timeline.start();
    w.timeline.extensionHello();
    expect(w.send).not.toHaveBeenCalled();
  });

  it('sends refresh every 5 minutes while started, and none after stop()', () => {
    const { timeline, sent } = setupExt();
    timeline.start();
    const refreshes = () => sent().filter((c) => c.type === 'refresh').length;
    vi.advanceTimersByTime(5 * 60_000 - 1);
    expect(refreshes()).toBe(0);
    vi.advanceTimersByTime(1);
    expect(refreshes()).toBe(1);
    vi.advanceTimersByTime(5 * 60_000);
    expect(refreshes()).toBe(2);
    timeline.stop();
    vi.advanceTimersByTime(20 * 60_000);
    expect(refreshes()).toBe(2);
  });

  it('sends no refresh after disable() or dispose()', async () => {
    const a = setupExt();
    a.timeline.start();
    await a.timeline.disable();
    a.send.mockClear();
    vi.advanceTimersByTime(20 * 60_000);
    expect(a.send).not.toHaveBeenCalled();
    const b = setupExt();
    b.timeline.start();
    b.timeline.dispose();
    b.send.mockClear();
    vi.advanceTimersByTime(20 * 60_000);
    expect(b.send).not.toHaveBeenCalled();
  });

  it('restart() after the source flips from extension to window sends stop and creates the reader', () => {
    const { timeline, readers, sent, ext } = setupExt();
    timeline.start();
    ext.source = 'window';
    timeline.restart();
    expect(sent()).toEqual([{ type: 'start' }, { type: 'stop' }]);
    expect(readers).toHaveLength(1);
    expect(readers[0].destroyed).toBe(false);
    expect(readers[0].loads).toEqual(['https://x.com/home']);
  });

  it('dispose() clears the online timer: no ticks change anything afterwards', () => {
    const { timeline, ext, changes, send } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    timeline.dispose();
    const count = changes.length;
    send.mockClear();
    ext.isOnline = false;
    vi.advanceTimersByTime(30_000);
    ext.isOnline = true;
    vi.advanceTimersByTime(30_000);
    expect(changes.length).toBe(count);
    expect(send).not.toHaveBeenCalled();
  });

  it('disable() sends stop even when never started in extension mode', async () => {
    const { timeline, sent } = setupExt();
    await timeline.disable();
    expect(sent()).toEqual([{ type: 'stop' }]);
  });
});

const rawNote = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  kind: 'like',
  text: 'liked your post',
  actors: [{ name: 'Ann', handle: 'ann', avatar: null }],
  time: '2026-12-01T10:00:00Z',
  postId: '123',
  ...extra,
});

describe('XTimeline: unread count', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('sets unread from notificationCount on ok reads, floored and clamped to 0..999', () => {
    const { timeline, changes } = setupExt();
    timeline.start();
    expect(timeline.state().unread).toBe(0);
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 7 });
    expect(timeline.state().unread).toBe(7);
    expect(changes.at(-1)?.unread).toBe(7);
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 5000 });
    expect(timeline.state().unread).toBe(999);
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 3.9 });
    expect(timeline.state().unread).toBe(3);
    for (const bad of [-3, 'x', Number.NaN, Infinity, null]) {
      timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 4 });
      timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: bad });
      expect(timeline.state().unread).toBe(0);
    }
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 4 });
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    expect(timeline.state().unread).toBe(0);
  });

  it('only an ok read updates it, and disable() resets it', async () => {
    const { timeline } = setupExt();
    timeline.start();
    timeline.receiveExtension({ status: 'ok', posts: [raw('1')], notificationCount: 7 });
    timeline.receiveExtension({ status: 'signedOut', posts: [], notificationCount: 2 });
    expect(timeline.state().unread).toBe(7);
    await timeline.disable();
    expect(timeline.state().unread).toBe(0);
  });
});

describe('XTimeline: notifications', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const started = (opts: Parameters<typeof setupExt>[0] = {}) => {
    const t = setupExt(opts);
    t.timeline.start();
    t.send.mockClear();
    return t;
  };

  it('starts off, supported only on the extension source', () => {
    const t = setupExt();
    expect(t.timeline.notificationsState()).toEqual({ supported: true, status: 'off', items: [] });
    t.ext.source = 'window';
    expect(t.timeline.notificationsState().supported).toBe(false);
  });

  it('startNotifications sends the command and goes loading, or extensionOffline when offline', () => {
    const on = started();
    on.timeline.startNotifications();
    expect(on.sent()).toEqual([{ type: 'startNotifications' }]);
    expect(on.timeline.notificationsState().status).toBe('loading');
    expect(on.notifChanges.at(-1)?.status).toBe('loading');
    on.timeline.startNotifications();
    expect(on.sent()).toHaveLength(1);
    const off = started({ online: false });
    off.timeline.startNotifications();
    expect(off.timeline.notificationsState().status).toBe('extensionOffline');
  });

  it('startNotifications does nothing on the window source or before the timeline started', () => {
    const w = setupExt({ source: 'window' });
    w.timeline.start();
    w.timeline.startNotifications();
    expect(w.send).not.toHaveBeenCalled();
    expect(w.timeline.notificationsState()).toEqual({ supported: false, status: 'off', items: [] });
    const n = setupExt();
    n.timeline.startNotifications();
    expect(n.send).not.toHaveBeenCalled();
    expect(n.notifChanges).toEqual([]);
  });

  it('an ok notifications body replaces the items and calls onNotifications', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a'), rawNote('b')] });
    const s = t.timeline.notificationsState();
    expect(s.status).toBe('ok');
    expect(s.items.map((i) => i.id)).toEqual(['a', 'b']);
    expect(t.notifChanges.at(-1)).toEqual(s);
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('c')] });
    expect(t.timeline.notificationsState().items.map((i) => i.id)).toEqual(['c']);
  });

  it('ignores a read that is older than what it already shows (X draws a cached list first after a reload)', () => {
    const t = started();
    t.timeline.startNotifications();
    const fresh = [rawNote('new', { time: '2026-12-01T12:00:00Z' }), rawNote('mid', { time: '2026-12-01T11:00:00Z' })];
    const stale = [rawNote('old', { time: '2026-12-01T05:00:00Z' })];
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: fresh });
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: stale });
    expect(t.timeline.notificationsState().status).toBe('ok');
    expect(t.timeline.notificationsState().items.map((i) => i.id)).toEqual(['new', 'mid']);
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('newer', { time: '2026-12-01T13:00:00Z' }), ...fresh] });
    expect(t.timeline.notificationsState().items.map((i) => i.id)).toEqual(['newer', 'new', 'mid']);
  });

  it('accepts a read without times even after one with times', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a', { time: '2026-12-01T12:00:00Z' })] });
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('b', { time: null })] });
    expect(t.timeline.notificationsState().items.map((i) => i.id)).toEqual(['b']);
  });

  it('never treats a notifications body as a timeline read', () => {
    const t = started();
    t.timeline.startNotifications();
    const before = t.timeline.state();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')], posts: [raw('1')], notificationCount: 9 });
    expect(t.timeline.state()).toEqual(before);
  });

  it('keeps only the valid, bounded entries of a hostile body and never throws', () => {
    const t = started();
    t.timeline.startNotifications();
    const hostile: unknown[] = [null, 5, 'x', [], { id: 1 }, { id: '../x' }];
    for (let i = 0; i < 60; i++) hostile.push(rawNote(`n${i}`, { text: 'y'.repeat(5000) }));
    expect(() => t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: hostile })).not.toThrow();
    const items = t.timeline.notificationsState().items;
    expect(items).toHaveLength(50);
    expect(items.every((i) => i.text.length <= 500)).toBe(true);
    expect(() => t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: { length: 3 } })).not.toThrow();
  });

  it('an ok with no valid entries is unreadable and keeps the previous items', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(12_000);
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [{ id: '!' }] });
    const s = t.timeline.notificationsState();
    expect(s.status).toBe('unreadable');
    expect(s.items.map((i) => i.id)).toEqual(['a']);
  });

  it('signedOut and unreadable keep the old items; an unknown status is ignored', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    t.timeline.receiveExtension({ kind: 'notifications', status: 'signedOut', items: [] });
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'signedOut', items: [{ id: 'a' }] });
    vi.advanceTimersByTime(12_000);
    t.timeline.receiveExtension({ kind: 'notifications', status: 'unreadable' });
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'unreadable', items: [{ id: 'a' }] });
    const count = t.notifChanges.length;
    t.timeline.receiveExtension({ kind: 'notifications', status: 'weird', items: [rawNote('z')] });
    expect(t.notifChanges).toHaveLength(count);
    expect(t.timeline.notificationsState().status).toBe('unreadable');
  });

  it('ignores notifications bodies unless the timeline and notifications are started on the extension', () => {
    const body = { kind: 'notifications', status: 'ok', items: [rawNote('a')] };
    const a = setupExt();
    a.timeline.receiveExtension(body);
    expect(a.notifChanges).toEqual([]);
    const b = started();
    b.timeline.receiveExtension(body);
    expect(b.timeline.notificationsState().items).toEqual([]);
    expect(b.notifChanges).toEqual([]);
    const w = setupExt({ source: 'window' });
    w.timeline.start();
    w.timeline.receiveExtension(body);
    expect(w.notifChanges).toEqual([]);
  });

  it('a notifications body counts as a read for the online check', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ status: 'ok', posts: [raw('1')] });
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(10_000);
    t.ext.isOnline = false;
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(10_000);
    expect(t.timeline.state().status).toBe('ok');
  });

  it('shows an unreadable notifications read as loading until 12 s after startNotifications', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'unreadable', items: [] });
    expect(t.timeline.notificationsState().status).toBe('loading');
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [] });
    expect(t.timeline.notificationsState().status).toBe('loading');
    vi.advanceTimersByTime(12_000);
    expect(t.timeline.notificationsState().status).toBe('unreadable');
  });

  it('reports notifications unreadable 12 s after start when no read came, but not after an ok read', () => {
    const none = started();
    none.timeline.startNotifications();
    vi.advanceTimersByTime(11_999);
    expect(none.timeline.notificationsState().status).toBe('loading');
    vi.advanceTimersByTime(1);
    expect(none.timeline.notificationsState().status).toBe('unreadable');
    const ok = started();
    ok.timeline.startNotifications();
    ok.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(20_000);
    expect(ok.timeline.notificationsState().status).toBe('ok');
  });

  it('refresh() starts the notifications grace again', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(60_000);
    t.timeline.refresh();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'unreadable', items: [] });
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'loading', items: [{ id: 'a' }] });
    vi.advanceTimersByTime(12_000);
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'unreadable', items: [{ id: 'a' }] });
  });

  it('the notifications grace does nothing once they are stopped', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.stopNotifications();
    vi.advanceTimersByTime(20_000);
    expect(t.timeline.notificationsState().status).toBe('off');
  });

  it('stopNotifications sends the command and keeps the items', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    t.send.mockClear();
    t.timeline.stopNotifications();
    expect(t.sent()).toEqual([{ type: 'stopNotifications' }]);
    expect(t.timeline.notificationsState().items).toHaveLength(1);
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('b')] });
    expect(t.timeline.notificationsState().items.map((i) => i.id)).toEqual(['a']);
  });

  it('re-sends startNotifications when the extension comes back or says hello, only while started', () => {
    const t = setupExt({ online: false });
    t.timeline.start();
    t.timeline.startNotifications();
    t.send.mockClear();
    t.ext.isOnline = true;
    vi.advanceTimersByTime(10_000);
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'startNotifications' }]);
    t.send.mockClear();
    t.timeline.extensionHello();
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'startNotifications' }]);
    t.timeline.stopNotifications();
    t.send.mockClear();
    t.timeline.extensionHello();
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'stopNotifications' }]);
  });

  it('sends stopNotifications once per come-back while notifications are not started', () => {
    const t = setupExt({ online: false });
    t.timeline.start();
    t.send.mockClear();
    t.ext.isOnline = true;
    vi.advanceTimersByTime(10_000);
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'stopNotifications' }]);
    t.send.mockClear();
    vi.advanceTimersByTime(30_000);
    expect(t.sent()).toEqual([]);
    t.timeline.extensionHello();
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'stopNotifications' }]);
  });

  it('notifications follow the extension going offline and coming back while started', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    vi.advanceTimersByTime(10_000);
    t.ext.isOnline = false;
    vi.advanceTimersByTime(10_000);
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'extensionOffline', items: [{ id: 'a' }] });
    expect(t.notifChanges.at(-1)?.status).toBe('extensionOffline');
    t.ext.isOnline = true;
    vi.advanceTimersByTime(10_000);
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'loading', items: [{ id: 'a' }] });
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('b')] });
    expect(t.timeline.notificationsState().status).toBe('ok');
  });

  it('notifications that are not started stay off when the extension drops', () => {
    const t = started();
    vi.advanceTimersByTime(10_000);
    t.ext.isOnline = false;
    vi.advanceTimersByTime(10_000);
    expect(t.timeline.notificationsState().status).toBe('off');
  });

  it('stop() sends stopNotifications once, after stop, and clears the items', () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    t.send.mockClear();
    t.timeline.stop();
    t.timeline.stop();
    expect(t.sent()).toEqual([{ type: 'stop' }, { type: 'stopNotifications' }]);
    expect(t.timeline.notificationsState()).toMatchObject({ status: 'off', items: [] });
    expect(t.notifChanges.at(-1)).toMatchObject({ status: 'off', items: [] });
  });

  it('stop() sends no stopNotifications when they were never started', () => {
    const t = started();
    t.timeline.stop();
    expect(t.sent()).toEqual([{ type: 'stop' }]);
  });

  it('honours a startNotifications that came before the timeline started, once the extension timeline starts', () => {
    const t = setupExt();
    t.timeline.startNotifications();
    expect(t.send).not.toHaveBeenCalled();
    t.timeline.start();
    expect(t.sent()).toEqual([{ type: 'start' }, { type: 'startNotifications' }]);
    expect(t.timeline.notificationsState().status).toBe('loading');
  });

  it('forgets an early startNotifications after stopNotifications, stop() or disable()', async () => {
    const a = setupExt();
    a.timeline.startNotifications();
    a.timeline.stopNotifications();
    a.timeline.start();
    expect(a.sent()).toEqual([{ type: 'start' }]);
    const b = setupExt();
    b.timeline.startNotifications();
    b.timeline.stop();
    b.timeline.start();
    expect(b.sent()).toEqual([{ type: 'start' }]);
    const c = setupExt();
    c.timeline.startNotifications();
    await c.timeline.disable();
    c.send.mockClear();
    c.timeline.start();
    expect(c.sent()).toEqual([{ type: 'start' }]);
  });

  it('restart() keeps notifications that were wanted and starts them again', () => {
    const t = started();
    t.timeline.startNotifications();
    t.send.mockClear();
    t.timeline.restart();
    expect(t.sent()).toEqual([{ type: 'stop' }, { type: 'stopNotifications' }, { type: 'start' }, { type: 'startNotifications' }]);
    expect(t.timeline.notificationsState().status).toBe('loading');
  });

  it('emits a change when only supported flips (the source changed)', () => {
    const t = setupExt({ source: 'window' });
    t.timeline.start();
    t.ext.source = 'extension';
    t.timeline.restart();
    expect(t.notifChanges.at(-1)).toEqual({ supported: true, status: 'off', items: [] });
  });

  it('disable() sends stopNotifications and clears the items', async () => {
    const t = started();
    t.timeline.startNotifications();
    t.timeline.receiveExtension({ kind: 'notifications', status: 'ok', items: [rawNote('a')] });
    t.send.mockClear();
    await t.timeline.disable();
    expect(t.sent()).toEqual([{ type: 'stop' }, { type: 'stopNotifications' }]);
    expect(t.timeline.notificationsState().items).toEqual([]);
  });
});
