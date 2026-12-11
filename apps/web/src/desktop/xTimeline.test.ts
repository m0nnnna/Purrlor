import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type Listener = (data: unknown) => void;
const state = vi.hoisted(() => ({
  bridge: null as null | {
    request: ReturnType<typeof vi.fn>;
    on: ReturnType<typeof vi.fn>;
  },
  listeners: new Map<string, Set<(d: unknown) => void>>(),
}));

vi.mock('./desktopBridge', () => ({ desktopBridge: () => state.bridge }));

import {
  clearXCache,
  openXDraft,
  readXNotifications,
  readXPairing,
  readXPosts,
  useXEnabled,
  useXNotifications,
  useXSource,
  useXTimeline,
} from './xTimeline';

function fakeBridge(info: unknown = { settings: { xTimeline: true } }, xState: unknown = { enabled: true, status: 'loading', posts: [] }) {
  state.listeners = new Map();
  state.bridge = {
    request: vi.fn(async (method: string) => {
      if (method === 'xGetState') return xState;
      if (method === 'getInfo') return info;
      return null;
    }),
    on: vi.fn((event: string, l: Listener) => {
      let set = state.listeners.get(event);
      if (!set) state.listeners.set(event, (set = new Set()));
      set.add(l);
      return () => set.delete(l);
    }),
  };
}
function emit(event: string, data: unknown) {
  state.listeners.get(event)?.forEach((l) => l(data));
}
function calls(method: string) {
  return state.bridge!.request.mock.calls.filter((c) => c[0] === method).length;
}

const rawPost = { id: '123', url: 'https://evil.example/x', text: 'hi', time: '2026-01-01T00:00:00Z', images: ['http://a/1.png', 'https://a/2.png'] };

afterEach(cleanup);
beforeEach(() => {
  state.bridge = null;
  clearXCache();
});

describe('readXPosts', () => {
  it('drops http images and bad ids and rebuilds the url', () => {
    const out = readXPosts([rawPost, { ...rawPost, id: 'abc' }, 5, null]);
    expect(out).toHaveLength(1);
    expect(out[0]!.url).toBe('https://x.com/i/web/status/123');
    expect(out[0]!.images).toEqual(['https://a/2.png']);
    expect(out[0]!.time).toBe('2026-01-01T00:00:00Z');
  });
  it('caps, cleans and defaults', () => {
    const many = Array.from({ length: 80 }, (_, i) => ({ id: String(i), text: 'x'.repeat(2000), author: { handle: '@me' }, counts: { likes: -3, reposts: 2.7 }, time: 'nope' }));
    const out = readXPosts(many);
    expect(out).toHaveLength(50);
    expect(out[0]!.text).toHaveLength(1000);
    expect(out[0]!.author.handle).toBe('me');
    expect(out[0]!.counts).toEqual({ replies: 0, reposts: 2, likes: 0 });
    expect(out[0]!.time).toBeNull();
    expect(readXPosts('x')).toEqual([]);
  });
  it('nulls an overlong time', () => {
    const long = `Dec 1 2026 (${'a'.repeat(100)})`;
    expect(Number.isFinite(Date.parse(long))).toBe(true);
    expect(readXPosts([{ ...rawPost, time: long }])[0]!.time).toBeNull();
  });
  it('keeps at most 4 images and drops urls over 2048 characters', () => {
    const images = Array.from({ length: 6 }, (_, i) => `https://a.example/${i}.png`);
    expect(readXPosts([{ ...rawPost, images }])[0]!.images).toEqual(images.slice(0, 4));
    const long = 'https://a.example/' + 'a'.repeat(2048);
    const [p] = readXPosts([{ ...rawPost, images: [long], author: { avatar: long } }]);
    expect(p!.images).toEqual([]);
    expect(p!.author.avatar).toBeNull();
  });
  it('caps the name and handle and keeps only an https avatar', () => {
    const [p] = readXPosts([{ ...rawPost, author: { name: 'n'.repeat(300), handle: '@' + 'h'.repeat(300), avatar: 'http://a/x.png' } }]);
    expect(p!.author.name).toHaveLength(100);
    expect(p!.author.handle).toHaveLength(50);
    expect(p!.author.avatar).toBeNull();
    expect(readXPosts([{ ...rawPost, author: { avatar: 'https://a/x.png' } }])[0]!.author.avatar).toBe('https://a/x.png');
  });
});

describe('useXTimeline', () => {
  it('does nothing without a bridge', () => {
    const { result } = renderHook(() => useXTimeline(true));
    expect(result.current.status).toBe('off');
    expect(result.current.posts).toEqual([]);
    act(() => result.current.refresh());
  });

  it('does nothing when disabled', () => {
    fakeBridge();
    const { result } = renderHook(() => useXTimeline(false));
    expect(result.current.status).toBe('off');
    expect(state.bridge!.request).not.toHaveBeenCalled();
  });

  it('sends xStart once on mount and xStop on unmount', async () => {
    fakeBridge();
    const { unmount } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(calls('xGetState')).toBe(1));
    expect(calls('xStart')).toBe(1);
    expect(calls('xStop')).toBe(0);
    unmount();
    expect(calls('xStop')).toBe(1);
  });

  it('keeps start and stop paired under StrictMode', async () => {
    fakeBridge();
    const { unmount } = renderHook(() => useXTimeline(true), { wrapper: StrictMode });
    await waitFor(() => expect(calls('xStart')).toBe(2));
    expect(calls('xStop')).toBe(1);
    unmount();
    expect(calls('xStop')).toBe(2);
  });

  it('updates from xPosts events and the state', async () => {
    fakeBridge(undefined, { enabled: true, status: 'ok', posts: [rawPost] });
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(result.current.status).toBe('ok'));
    expect(result.current.posts).toHaveLength(1);
    act(() => emit('xPosts', { status: 'ok', posts: [rawPost, { ...rawPost, id: '9' }] }));
    expect(result.current.posts.map((p) => p.id)).toEqual(['123', '9']);
    act(() => emit('xPosts', { status: 'signedOut', posts: [] }));
    expect(result.current.status).toBe('signedOut');
  });

  it('sends actions', async () => {
    fakeBridge();
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(calls('xGetState')).toBe(1));
    act(() => {
      result.current.refresh();
      result.current.openLogin();
      result.current.openAction('like', '5');
      result.current.openAction('compose');
    });
    expect(calls('xRefresh')).toBe(1);
    expect(calls('xOpenLogin')).toBe(1);
    expect(state.bridge!.request).toHaveBeenCalledWith('xOpenAction', { kind: 'like', id: '5' });
    expect(state.bridge!.request).toHaveBeenCalledWith('xOpenAction', { kind: 'compose', id: null });
  });

  it('sends draft text only when it is a string', async () => {
    fakeBridge();
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(calls('xGetState')).toBe(1));
    act(() => {
      result.current.openAction('compose', undefined, 'hello');
      result.current.openAction('notifications');
    });
    expect(state.bridge!.request).toHaveBeenCalledWith('xOpenAction', { kind: 'compose', id: null, text: 'hello' });
    expect(state.bridge!.request).toHaveBeenCalledWith('xOpenAction', { kind: 'notifications', id: null });
  });

  it('openXDraft resolves from the bridge answer, and false without a bridge or on error', async () => {
    fakeBridge();
    state.bridge!.request.mockResolvedValueOnce({ opened: true });
    await expect(openXDraft('hi')).resolves.toBe(true);
    expect(state.bridge!.request).toHaveBeenCalledWith('xOpenAction', { kind: 'compose', id: null, text: 'hi' });
    state.bridge!.request.mockResolvedValueOnce({ opened: false });
    await expect(openXDraft('hi')).resolves.toBe(false);
    state.bridge!.request.mockRejectedValueOnce(new Error('x'));
    await expect(openXDraft('hi')).resolves.toBe(false);
    state.bridge = null;
    await expect(openXDraft('hi')).resolves.toBe(false);
  });

  it('openXDraft sends at most the 1000 code points X gets, so a long text never hits the bridge limit', async () => {
    fakeBridge();
    state.bridge!.request.mockResolvedValue({ opened: true });
    await expect(openXDraft('a'.repeat(6000))).resolves.toBe(true);
    expect(state.bridge!.request).toHaveBeenLastCalledWith('xOpenAction', { kind: 'compose', id: null, text: 'a'.repeat(1000) });
    await openXDraft('😺'.repeat(1200));
    const calls = state.bridge!.request.mock.calls;
    const sent = (calls[calls.length - 1][1] as { text: string }).text;
    expect(Array.from(sent)).toHaveLength(1000);
    expect(sent).toBe('😺'.repeat(1000));
  });

  it('shows cached posts on remount and clearXCache empties them', async () => {
    fakeBridge(undefined, { enabled: true, status: 'ok', posts: [rawPost] });
    const first = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(first.result.current.posts).toHaveLength(1));
    first.unmount();
    fakeBridge(undefined, { enabled: true, status: 'loading', posts: [] });
    const second = renderHook(() => useXTimeline(true));
    expect(second.result.current.posts).toHaveLength(1);
    second.unmount();
    clearXCache();
    const third = renderHook(() => useXTimeline(true));
    expect(third.result.current.posts).toEqual([]);
  });
});

describe('useXEnabled', () => {
  it('is false without a bridge', () => {
    expect(renderHook(() => useXEnabled()).result.current).toBe(false);
  });
  it('is null until getInfo answers', async () => {
    fakeBridge({ settings: { xTimeline: false } });
    const { result } = renderHook(() => useXEnabled());
    expect(result.current).toBeNull();
    await waitFor(() => expect(result.current).toBe(false));
  });
  it('reads getInfo and follows settings events', async () => {
    fakeBridge({ settings: { xTimeline: true } });
    const { result } = renderHook(() => useXEnabled());
    await waitFor(() => expect(result.current).toBe(true));
    act(() => emit('settings', { xTimeline: false }));
    expect(result.current).toBe(false);
  });
});

const realCode = (port = 47819, token = 'ab'.repeat(32)) => `purrlor-pair:${port}:${token}`;

describe('extensionOffline and pairing', () => {
  it('accepts the extensionOffline status', async () => {
    fakeBridge(undefined, { status: 'extensionOffline', posts: [] });
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(result.current.status).toBe('extensionOffline'));
  });

  it('still maps unknown statuses to unreadable', async () => {
    fakeBridge(undefined, { status: 'bogus', posts: [] });
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(result.current.status).toBe('unreadable'));
  });

  it('readXPairing checks the shape and falls back safely', () => {
    expect(readXPairing(null)).toBeNull();
    expect(readXPairing([])).toBeNull();
    expect(readXPairing({ source: 'extension', code: realCode(), connected: true, portBusy: false })).toEqual({
      source: 'extension',
      code: realCode(),
      connected: true,
      portBusy: false,
    });
    expect(readXPairing({ source: 'weird', code: 5, connected: 'yes', portBusy: 1 })).toEqual({
      source: 'window',
      code: null,
      connected: false,
      portBusy: false,
    });
  });

  it('readXPairing keeps only a code in the real format', () => {
    const code = (c: unknown) => readXPairing({ source: 'extension', code: c, connected: false, portBusy: false })!.code;
    expect(code(realCode())).toBe(realCode());
    expect(code(realCode(1))).toBe(realCode(1));
    expect(code('K7QX-93MA')).toBeNull();
    expect(code(realCode(47819, 'ab'.repeat(31)))).toBeNull();
    expect(code(realCode(47819, 'ab'.repeat(33)))).toBeNull();
    expect(code(realCode(47819, 'AB'.repeat(32)))).toBeNull();
    expect(code(realCode() + 'x')).toBeNull();
    expect(code(realCode() + '\n')).toBeNull();
    expect(code(realCode(123456))).toBeNull();
    expect(code('x' + realCode())).toBeNull();
  });

  it('useXSource reads the source once, null until known and in a browser', async () => {
    state.bridge = null;
    expect(renderHook(() => useXSource()).result.current).toBeNull();
    fakeBridge();
    state.bridge!.request = vi.fn(async () => ({ source: 'extension', code: realCode(), connected: false, portBusy: false }));
    const { result } = renderHook(() => useXSource());
    expect(result.current).toBeNull();
    await waitFor(() => expect(result.current).toBe('extension'));
    expect(state.bridge!.request).toHaveBeenCalledTimes(1);
  });

  it('useXSource falls back to the window source when the read fails or the reply is not an object', async () => {
    fakeBridge();
    let fail!: (e: Error) => void;
    state.bridge!.request = vi.fn(() => new Promise((_, reject) => (fail = reject)));
    const { result } = renderHook(() => useXSource());
    // Still unknown while the request is out.
    expect(result.current).toBeNull();
    fail(new Error('Unknown method'));
    await waitFor(() => expect(result.current).toBe('window'));

    fakeBridge();
    state.bridge!.request = vi.fn(async () => 'nope');
    const second = renderHook(() => useXSource());
    await waitFor(() => expect(second.result.current).toBe('window'));
  });
});

const rawNote = {
  id: 'n-1',
  kind: 'like',
  text: 'liked your post',
  actors: [{ name: 'Luna', handle: '@luna', avatar: 'https://a/1.png' }],
  time: '2026-01-01T00:00:00Z',
  postId: '77',
};

describe('readXNotifications', () => {
  it('rebuilds items and drops hostile entries', () => {
    const out = readXNotifications([
      rawNote,
      { ...rawNote, id: 'bad id!' },
      { ...rawNote, id: 'n-2', postId: 'abc', kind: 'weird', actors: [{ name: 'A', avatar: 'http://a/1.png' }, 5, null] },
      5,
      null,
    ]);
    expect(out).toHaveLength(2);
    expect(out[0]).toMatchObject({ id: 'n-1', kind: 'like', postId: '77', url: 'https://x.com/i/web/status/77' });
    expect(out[0]!.actors[0]).toEqual({ name: 'Luna', handle: 'luna', avatar: 'https://a/1.png' });
    expect(out[1]).toMatchObject({ kind: 'other', postId: null, url: 'https://x.com/notifications' });
    expect(out[1]!.actors).toEqual([{ name: 'A', handle: '', avatar: null }]);
  });
  it('keeps the first of duplicate ids', () => {
    const out = readXNotifications([rawNote, { ...rawNote, text: 'second' }, { ...rawNote, id: 'n-9' }]);
    expect(out.map((n) => n.id)).toEqual(['n-1', 'n-9']);
    expect(out[0]!.text).toBe('liked your post');
  });
  it('caps counts and lengths, and non-arrays give []', () => {
    const many = Array.from({ length: 60 }, (_, i) => ({
      id: `n${i}`,
      text: 'x'.repeat(2000),
      time: 'nope',
      actors: Array.from({ length: 9 }, () => ({ name: 'n'.repeat(300) })),
    }));
    const out = readXNotifications(many);
    expect(out).toHaveLength(50);
    expect(out[0]!.text).toHaveLength(500);
    expect(out[0]!.actors).toHaveLength(5);
    expect(out[0]!.actors[0]!.name).toHaveLength(100);
    expect(out[0]!.time).toBeNull();
    expect(readXNotifications('x')).toEqual([]);
    expect(readXNotifications({})).toEqual([]);
  });
});

describe('useXTimeline unread', () => {
  it('comes from the state and the events, clamped to 0..999', async () => {
    fakeBridge(undefined, { enabled: true, status: 'ok', posts: [], unread: 3 });
    const { result } = renderHook(() => useXTimeline(true));
    await waitFor(() => expect(result.current.unread).toBe(3));
    act(() => emit('xPosts', { status: 'ok', posts: [], unread: 1e9 }));
    expect(result.current.unread).toBe(999);
    for (const bad of ['5', -4, Number.NaN, null, undefined]) {
      act(() => emit('xPosts', { status: 'ok', posts: [], unread: bad }));
      expect(result.current.unread).toBe(0);
    }
    act(() => emit('xPosts', { status: 'ok', posts: [], unread: 7.9 }));
    expect(result.current.unread).toBe(7);
  });
  it('is 0 in a browser', () => {
    state.bridge = null;
    expect(renderHook(() => useXTimeline(true)).result.current.unread).toBe(0);
  });
});

describe('useXNotifications', () => {
  function notifBridge(
    timeline: unknown = { status: 'ok', posts: [], unread: 0 },
    notes: unknown = { supported: true, status: 'loading', items: [] }
  ) {
    fakeBridge();
    state.bridge!.request = vi.fn(async (method: string) => {
      if (method === 'xGetNotifications') return notes;
      if (method === 'xGetState') return timeline;
      return null;
    });
  }
  it('is unsupported in a browser and openItem does not throw', () => {
    state.bridge = null;
    const { result } = renderHook(() => useXNotifications(true));
    expect(result.current).toMatchObject({ supported: false, status: 'off', items: [] });
    result.current.openItem({ id: 'a', kind: 'like', text: '', actors: [], time: null, postId: null, url: '' });
  });
  it('sends nothing while disabled', async () => {
    notifBridge();
    const { result } = renderHook(() => useXNotifications(false));
    expect(result.current.status).toBe('off');
    expect(calls('xStartNotifications')).toBe(0);
    expect(calls('xGetNotifications')).toBe(0);
  });
  it('starts on mount, reads state and events, and stops on unmount', async () => {
    notifBridge(undefined, { supported: true, status: 'ok', items: [rawNote] });
    const { result, unmount } = renderHook(() => useXNotifications(true));
    expect(calls('xStartNotifications')).toBe(1);
    await waitFor(() => expect(result.current.items).toHaveLength(1));
    expect(result.current.status).toBe('ok');
    act(() => emit('xNotifications', { supported: true, status: 'signedOut', items: [] }));
    expect(result.current.status).toBe('signedOut');
    expect(result.current.items).toEqual([]);
    unmount();
    expect(calls('xStopNotifications')).toBe(1);
  });
  it('stops when enabled flips false and starts again when it flips true', async () => {
    notifBridge();
    const { rerender } = renderHook(({ on }) => useXNotifications(on), { initialProps: { on: true } });
    rerender({ on: false });
    expect(calls('xStopNotifications')).toBe(1);
    rerender({ on: true });
    expect(calls('xStartNotifications')).toBe(2);
  });
  it('maps a bad payload to unreadable with no items, and removes its listeners on unmount', async () => {
    notifBridge();
    const { result, unmount } = renderHook(() => useXNotifications(true));
    act(() => emit('xNotifications', { supported: true, status: 'bogus', items: 'nope' }));
    expect(result.current.status).toBe('unreadable');
    expect(result.current.items).toEqual([]);
    unmount();
    expect(state.listeners.get('xNotifications')?.size ?? 0).toBe(0);
  });
  it('restarts once after an off event while the timeline is not off, never in a loop', async () => {
    notifBridge({ status: 'ok', posts: [], unread: 0 });
    renderHook(() => useXNotifications(true));
    await waitFor(() => expect(calls('xGetState')).toBe(1));
    await act(async () => undefined);
    act(() => emit('xNotifications', { supported: true, status: 'off', items: [] }));
    expect(calls('xStartNotifications')).toBe(2);
    act(() => emit('xNotifications', { supported: true, status: 'off', items: [] }));
    expect(calls('xStartNotifications')).toBe(2);
    act(() => emit('xNotifications', { supported: true, status: 'loading', items: [] }));
    act(() => emit('xNotifications', { supported: true, status: 'off', items: [] }));
    expect(calls('xStartNotifications')).toBe(3);
  });
  it('does not restart when the timeline itself is off', async () => {
    notifBridge({ status: 'off', posts: [], unread: 0 });
    renderHook(() => useXNotifications(true));
    await waitFor(() => expect(calls('xGetState')).toBe(1));
    await act(async () => undefined);
    act(() => emit('xNotifications', { supported: true, status: 'off', items: [] }));
    expect(calls('xStartNotifications')).toBe(1);
    act(() => emit('xPosts', { status: 'loading', posts: [], unread: 0 }));
    act(() => emit('xNotifications', { supported: true, status: 'off', items: [] }));
    expect(calls('xStartNotifications')).toBe(2);
  });
  it('sends the right request for a post item, a follow item and refresh', async () => {
    notifBridge();
    const { result } = renderHook(() => useXNotifications(true));
    const base = { id: 'a', kind: 'like' as const, text: '', actors: [], time: null, url: '' };
    result.current.openItem({ ...base, postId: '77' });
    result.current.openItem({ ...base, kind: 'follow', postId: null });
    result.current.refresh();
    const sent = state.bridge!.request.mock.calls;
    expect(sent).toContainEqual(['xOpenAction', { kind: 'open', id: '77' }]);
    expect(sent).toContainEqual(['xOpenAction', { kind: 'notifications', id: null }]);
    expect(calls('xRefresh')).toBe(1);
  });
});
