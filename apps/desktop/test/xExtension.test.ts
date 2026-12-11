import { describe, expect, it, vi } from 'vitest';
import { authorize, CommandQueue, EXT_OPEN_WINDOW_MAX_AGE_MS, formatPairing, makeToken, parsePairing } from '../src/shared/xExtension';

const ID1 = 'a'.repeat(32);
const ID2 = 'b'.repeat(32);
const token = 'ab'.repeat(32);
const state = (pinnedOrigin: string | null = null) => ({ token, port: 47819, pinnedOrigin });
const input = (over: Record<string, string | undefined> = {}) => ({
  authorization: `Bearer ${token}`,
  host: '127.0.0.1:47819',
  origin: `chrome-extension://${ID1}`,
  ...over,
});

describe('makeToken and pairing', () => {
  it('makes 64 lowercase hex characters, different each time', () => {
    const a = makeToken();
    expect(a).toMatch(/^[0-9a-f]{64}$/);
    expect(makeToken()).not.toBe(a);
  });

  it('round-trips', () => {
    const t = makeToken();
    expect(parsePairing(formatPairing(47819, t))).toEqual({ port: 47819, token: t });
    expect(parsePairing(`  ${formatPairing(47819, t)}\n`)).toEqual({ port: 47819, token: t });
  });

  it('rejects malformed text', () => {
    expect(parsePairing(`purrlor-pair:80:${token}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:70000:${token}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token.slice(1)}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token.toUpperCase()}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token}:x`)).toBeNull();
    expect(parsePairing(`47819:${token}`)).toBeNull();
  });
});

describe('authorize', () => {
  it('accepts a valid request', () => {
    expect(authorize(input(), state())).toEqual({ ok: true, origin: `chrome-extension://${ID1}` });
  });

  it('refuses a wrong host with 403', () => {
    expect(authorize(input({ host: 'localhost:47819' }), state())).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ host: '127.0.0.1:47820' }), state())).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ host: undefined }), state())).toEqual({ ok: false, status: 403 });
  });

  it('refuses a missing or wrong token with 401', () => {
    expect(authorize(input({ authorization: undefined }), state())).toEqual({ ok: false, status: 401 });
    expect(authorize(input({ authorization: `Bearer ${'cd'.repeat(32)}` }), state())).toEqual({ ok: false, status: 401 });
    expect(authorize(input({ authorization: 'Bearer short' }), state())).toEqual({ ok: false, status: 401 });
  });

  it('refuses an empty or malformed stored token with 401', () => {
    const empty = { token: '', port: 47819, pinnedOrigin: null };
    expect(authorize(input({ authorization: undefined }), empty)).toEqual({ ok: false, status: 401 });
    expect(authorize(input({ authorization: 'Bearer ' }), empty)).toEqual({ ok: false, status: 401 });
    const short = { token: 'abcdef0123', port: 47819, pinnedOrigin: null };
    expect(authorize(input({ authorization: 'Bearer abcdef0123' }), short)).toEqual({ ok: false, status: 401 });
    expect(authorize(input({ host: 'localhost:1', authorization: undefined }), empty)).toEqual({ ok: false, status: 403 });
  });

  it('checks the host before the token', () => {
    expect(authorize(input({ host: 'localhost:1', authorization: 'Bearer nope' }), state())).toEqual({ ok: false, status: 403 });
  });

  it('refuses a bad origin with 403', () => {
    expect(authorize(input({ origin: 'https://evil.com' }), state())).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: `chrome-extension://${'a'.repeat(31)}` }), state())).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: undefined }), state())).toEqual({ ok: false, status: 403 });
  });

  it('lets a pinned extension poll with a GET that has no Origin (Chrome omits it there)', () => {
    const pinned = state(`chrome-extension://${ID1}`);
    expect(authorize(input({ origin: undefined, method: 'GET' }), pinned)).toEqual({ ok: true, origin: `chrome-extension://${ID1}` });
  });

  it('still refuses a missing Origin before pinning, on a POST, or with a bad host or token', () => {
    expect(authorize(input({ origin: undefined, method: 'GET' }), state())).toEqual({ ok: false, status: 403 });
    const pinned = state(`chrome-extension://${ID1}`);
    expect(authorize(input({ origin: undefined, method: 'POST' }), pinned)).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: undefined }), pinned)).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: undefined, method: 'GET', host: 'localhost:47819' }), pinned)).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: undefined, method: 'GET', authorization: `Bearer ${'cd'.repeat(32)}` }), pinned)).toEqual({ ok: false, status: 401 });
    expect(authorize(input({ origin: 'null', method: 'GET' }), pinned)).toEqual({ ok: false, status: 403 });
    expect(authorize(input({ origin: '', method: 'GET' }), pinned)).toEqual({ ok: false, status: 403 });
  });

  it('refuses a second extension once one is pinned', () => {
    const pinned = state(`chrome-extension://${ID1}`);
    expect(authorize(input(), pinned)).toEqual({ ok: true, origin: `chrome-extension://${ID1}` });
    expect(authorize(input({ origin: `chrome-extension://${ID2}` }), pinned)).toEqual({ ok: false, status: 403 });
  });
});

describe('CommandQueue', () => {
  const clock = () => {
    let t = 1000;
    return { now: () => t, advance: (ms: number) => (t += ms) };
  };

  it('refuses pushes until the extension has polled, and goes offline after 60 s', () => {
    const c = clock();
    const q = new CommandQueue(c.now);
    expect(q.online()).toBe(false);
    expect(q.push({ type: 'start' })).toBe(false);
    q.markPoll();
    expect(q.push({ type: 'start' })).toBe(true);
    c.advance(60_000);
    expect(q.online()).toBe(true);
    c.advance(1);
    expect(q.online()).toBe(false);
    expect(q.push({ type: 'stop' })).toBe(false);
  });

  it('queues the notification commands like any other', () => {
    const q = new CommandQueue(() => 0);
    expect(q.push({ type: 'startNotifications' })).toBe(false);
    q.markPoll();
    expect(q.push({ type: 'startNotifications' })).toBe(true);
    expect(q.push({ type: 'stopNotifications' })).toBe(true);
    expect(q.take()).toEqual([{ type: 'startNotifications' }, { type: 'stopNotifications' }]);
  });

  it('drains in order', () => {
    const q = new CommandQueue(() => 0);
    q.markPoll();
    q.push({ type: 'start' });
    q.push({ type: 'refresh' });
    expect(q.take()).toEqual([{ type: 'start' }, { type: 'refresh' }]);
    expect(q.take()).toEqual([]);
  });

  it('keeps the newest 20', () => {
    const q = new CommandQueue(() => 0);
    q.markPoll();
    for (let i = 0; i < 21; i++) q.push({ type: 'openWindow', url: `https://x.com/${i}`, kind: 'open' });
    const got = q.take();
    expect(got).toHaveLength(20);
    expect(got[0]).toMatchObject({ url: 'https://x.com/1' });
    expect(got[19]).toMatchObject({ url: 'https://x.com/20' });
  });

  it('refuses openWindow URLs that are not X', () => {
    const q = new CommandQueue(() => 0);
    q.markPoll();
    for (const url of ['javascript:alert(1)', 'http://x.com/home', 'https://x.com.evil.com/']) {
      expect(q.push({ type: 'openWindow', url, kind: 'open' })).toBe(false);
    }
    expect(q.take()).toEqual([]);
  });

  it('clears and notifies on push', () => {
    const q = new CommandQueue(() => 0);
    const cb = vi.fn();
    q.onPush(cb);
    q.push({ type: 'start' });
    expect(cb).not.toHaveBeenCalled();
    q.markPoll();
    q.push({ type: 'start' });
    expect(cb).toHaveBeenCalledTimes(1);
    q.clear();
    expect(q.take()).toEqual([]);
  });

  it('drops openWindow commands older than 30 s when taken, but keeps the others', () => {
    const c = clock();
    const q = new CommandQueue(c.now);
    q.markPoll();
    q.push({ type: 'openWindow', url: 'https://x.com/old', kind: 'like' });
    q.push({ type: 'refresh' });
    c.advance(EXT_OPEN_WINDOW_MAX_AGE_MS);
    q.push({ type: 'openWindow', url: 'https://x.com/new', kind: 'like' });
    c.advance(1);
    expect(q.take()).toEqual([{ type: 'refresh' }, { type: 'openWindow', url: 'https://x.com/new', kind: 'like' }]);
  });

  it('keeps an openWindow command exactly 30 s old', () => {
    const c = clock();
    const q = new CommandQueue(c.now);
    q.markPoll();
    q.push({ type: 'openWindow', url: 'https://x.com/a', kind: 'open' });
    c.advance(30_000);
    expect(q.take()).toHaveLength(1);
  });

  it('uses a monotonic clock by default, so a wall-clock change cannot keep it online', () => {
    const q = new CommandQueue();
    q.markPoll();
    const spy = vi.spyOn(Date, 'now').mockReturnValue(0);
    try {
      expect(q.online()).toBe(true);
      spy.mockReturnValue(Number.MAX_SAFE_INTEGER);
      expect(q.online()).toBe(true);
    } finally {
      spy.mockRestore();
    }
    const perf = vi.spyOn(performance, 'now').mockReturnValue(performance.now() + 61_000);
    try {
      expect(q.online()).toBe(false);
    } finally {
      perf.mockRestore();
    }
  });

  it('forget() empties the queue and makes it offline until the next poll', () => {
    const q = new CommandQueue(() => 0);
    q.markPoll();
    q.push({ type: 'start' });
    expect(q.online()).toBe(true);
    q.forget();
    expect(q.online()).toBe(false);
    expect(q.take()).toEqual([]);
    expect(q.push({ type: 'refresh' })).toBe(false);
    expect(q.take()).toEqual([]);
    q.markPoll();
    expect(q.online()).toBe(true);
    expect(q.push({ type: 'refresh' })).toBe(true);
  });
});
