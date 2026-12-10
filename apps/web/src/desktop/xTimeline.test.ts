import { act, renderHook, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

type Listener = (data: unknown) => void;
const state = vi.hoisted(() => ({
  bridge: null as null | {
    request: ReturnType<typeof vi.fn>;
    on: ReturnType<typeof vi.fn>;
  },
  listeners: new Map<string, Set<(d: unknown) => void>>(),
}));

vi.mock('./desktopBridge', () => ({ desktopBridge: () => state.bridge }));

import { clearXCache, openXDraft, readXPairing, readXPosts, useXEnabled, useXSource, useXTimeline } from './xTimeline';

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
