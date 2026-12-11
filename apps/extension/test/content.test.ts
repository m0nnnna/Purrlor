// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createReader, type ReaderDeps } from '../src/content';

const fixtures = join(dirname(fileURLToPath(import.meta.url)), '../../desktop/test/fixtures');

function load(name: string): Document {
  return new DOMParser().parseFromString(readFileSync(join(fixtures, name), 'utf8'), 'text/html');
}

type Sent = { type: 'read'; kind?: string; status: string; posts?: unknown[]; items?: unknown[]; notificationCount?: number };

function setup(over: Partial<ReaderDeps> = {}) {
  const sent: Sent[] = [];
  const scrolls: number[] = [];
  let active = true;
  let ticks = 0;
  const deps: ReaderDeps = {
    doc: load('x-home.html'),
    loc: { pathname: '/home', href: 'https://x.com/home' },
    scrollBy: (y) => scrolls.push(y),
    innerHeight: 800,
    send: (msg) => sent.push(msg),
    isActive: () => {
      ticks++;
      return active;
    },
    ...over,
  };
  const reader = createReader(deps);
  return { reader, sent, scrolls, deps, setActive: (on: boolean) => (active = on), ticks: () => ticks };
}

/** A home timeline with `n` distinct posts, built from the fixture's first post. */
function bigTimeline(n: number): Document {
  const doc = load('x-home.html');
  const section = doc.querySelector('section')!;
  const first = section.querySelector('article')!;
  section.replaceChildren();
  for (let i = 0; i < n; i++) {
    const a = first.cloneNode(true) as Element;
    a.querySelector('a[href*="/status/"]')!.setAttribute('href', `/alice/status/${5000 + i}`);
    section.append(a);
  }
  return doc;
}

const NOTIFICATION = (i: number) => `<article data-testid="notification">
    <a href="/bob"><img src="https://pbs.twimg.com/profile_images/b.jpg" alt="Bob"></a>
    <div><a href="/bob"><span>Bob</span></a> <span>liked your post</span></div>
    <a href="/me/status/${900 + i}"><time datetime="2026-12-01T10:00:00.000Z">Dec 1</time></a>
  </article>`;

/** A notifications page with `n` distinct notifications. */
function notificationsPage(n: number): Document {
  const body = `<div data-testid="primaryColumn">${Array.from({ length: n }, (_, i) => NOTIFICATION(i)).join('')}</div>`;
  return new DOMParser().parseFromString(body, 'text/html');
}

const NOTIF_LOC = { pathname: '/notifications', href: 'https://x.com/notifications' };

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe('createReader', () => {
  it('sends one ok read with the fixture posts and scrolls once', () => {
    const { reader, sent, scrolls } = setup();
    reader.tick();
    expect(sent).toHaveLength(1);
    expect(sent[0].type).toBe('read');
    expect(sent[0].status).toBe('ok');
    expect(sent[0].posts).toHaveLength(3);
    expect(scrolls).toEqual([800]);
  });

  it('sends nothing for an identical second tick', () => {
    const { reader, sent } = setup();
    reader.tick();
    reader.tick();
    expect(sent).toHaveLength(1);
  });

  it('sends the same DOM again after reread()', () => {
    const { reader, sent } = setup();
    reader.tick();
    reader.tick();
    expect(sent).toHaveLength(1);
    reader.reread();
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
    reader.tick();
    expect(sent).toHaveLength(2);
  });

  it('stops scrolling after 3 scrolls', () => {
    const { reader, scrolls } = setup();
    for (let i = 0; i < 6; i++) reader.tick();
    expect(scrolls).toHaveLength(3);
    reader.reread();
    expect(scrolls).toHaveLength(3);
  });

  it('reports signedOut on the login page and never scrolls', () => {
    const { reader, sent, scrolls } = setup({
      doc: load('x-login.html'),
      loc: { pathname: '/i/flow/login', href: 'https://x.com/i/flow/login' },
    });
    reader.tick();
    reader.tick();
    expect(sent).toEqual([{ type: 'read', status: 'signedOut', posts: [] }]);
    expect(scrolls).toEqual([]);
  });

  it('does nothing while not active', () => {
    const { reader, sent, scrolls, setActive } = setup();
    setActive(false);
    reader.tick();
    reader.reread();
    expect(sent).toEqual([]);
    expect(scrolls).toEqual([]);
    setActive(true);
    reader.tick();
    expect(sent).toHaveLength(1);
  });

  it('never sends from a page that is not an allowed X url', () => {
    const { reader, sent, scrolls } = setup({ loc: { pathname: '/home', href: 'https://x.com.evil.com/home' } });
    reader.tick();
    reader.reread();
    expect(sent).toEqual([]);
    expect(scrolls).toEqual([]);
  });

  it('sends at most 50 posts, the first ones on the page', () => {
    const { reader, sent } = setup({ doc: bigTimeline(60) });
    reader.tick();
    expect(sent[0].posts).toHaveLength(50);
    expect((sent[0].posts![0] as { id: string }).id).toBe('5000');
    expect((sent[0].posts![49] as { id: string }).id).toBe('5049');
  });

  it('swallows an error inside readTimeline and works on the next tick', () => {
    const doc = load('x-home.html');
    const spy = vi.spyOn(doc, 'querySelector').mockImplementationOnce(() => {
      throw new Error('markup changed');
    });
    const { reader, sent } = setup({ doc });
    expect(() => reader.tick()).not.toThrow();
    expect(sent).toEqual([]);
    spy.mockRestore();
    reader.tick();
    expect(sent).toHaveLength(1);
    expect(sent[0].status).toBe('ok');
  });

  it('never clicks or dispatches events', () => {
    const click = vi.spyOn(HTMLElement.prototype, 'click');
    const dispatch = vi.spyOn(EventTarget.prototype, 'dispatchEvent');
    const { reader } = setup();
    for (let i = 0; i < 5; i++) reader.tick();
    reader.reread();
    expect(click).not.toHaveBeenCalled();
    expect(dispatch).not.toHaveBeenCalled();
  });

  it('only reads the home timeline: other X pages send nothing and never scroll', () => {
    for (const path of ['/alice', '/search', '/alice/status/1001', '/explore', '/homepage', '/i/bookmarks', '/notificationsfoo']) {
      const { reader, sent, scrolls } = setup({ loc: { pathname: path, href: `https://x.com${path}?q=cats` } });
      reader.tick();
      reader.reread();
      expect(sent, path).toEqual([]);
      expect(scrolls, path).toEqual([]);
    }
  });

  it('still reads /home and the signed-out paths', () => {
    const home = setup();
    home.reader.tick();
    expect(home.sent[0].status).toBe('ok');
    expect(home.scrolls).toEqual([800]);
    for (const path of ['/i/flow/login', '/login', '/i/flow/signup']) {
      const { reader, sent } = setup({ doc: load('x-login.html'), loc: { pathname: path, href: `https://x.com${path}` } });
      reader.tick();
      expect(sent, path).toEqual([{ type: 'read', status: 'signedOut', posts: [] }]);
    }
  });
});

describe('notifications page', () => {
  it('sends one notifications read, once for the same page, and never scrolls without the worker\'s reread', () => {
    const { reader, sent, scrolls } = setup({ doc: notificationsPage(3), loc: NOTIF_LOC });
    reader.tick();
    reader.tick();
    reader.tick();
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: 'read', kind: 'notifications', status: 'ok' });
    expect(sent[0].items).toHaveLength(3);
    expect(sent[0].posts).toBeUndefined();
    expect(scrolls).toEqual([]);
  });

  it('a plain reread (sent to the timeline tab) does not allow scrolling the notifications page', () => {
    const { reader, scrolls } = setup({ doc: notificationsPage(3), loc: NOTIF_LOC });
    reader.reread();
    reader.tick();
    expect(scrolls).toEqual([]);
  });

  it('scrolls the notifications page once the worker sent it its notifications reread', () => {
    const { reader, sent, scrolls } = setup({ doc: notificationsPage(3), loc: NOTIF_LOC });
    reader.tick();
    expect(scrolls).toEqual([]);
    reader.reread({ notifications: true });
    expect(sent).toHaveLength(2);
    expect(scrolls).toEqual([800]);
    reader.tick();
    expect(scrolls).toEqual([800, 800]);
  });

  it('forgets the notifications reread once the page leaves /notifications', () => {
    const loc = { ...NOTIF_LOC };
    const { reader, scrolls } = setup({ doc: notificationsPage(3), loc });
    reader.reread({ notifications: true });
    expect(scrolls).toHaveLength(1);
    loc.pathname = '/settings';
    loc.href = 'https://x.com/settings';
    reader.tick();
    loc.pathname = '/notifications';
    loc.href = 'https://x.com/notifications';
    reader.tick();
    expect(scrolls).toHaveLength(1);
  });

  it('reads the /notifications sub-tabs too', () => {
    for (const path of ['/notifications/mentions', '/notifications/verified']) {
      const { reader, sent } = setup({ doc: notificationsPage(2), loc: { pathname: path, href: `https://x.com${path}` } });
      reader.tick();
      expect(sent, path).toHaveLength(1);
      expect(sent[0].kind, path).toBe('notifications');
    }
  });

  it('sends at most 50 notifications', () => {
    const { reader, sent } = setup({ doc: notificationsPage(60), loc: NOTIF_LOC });
    reader.tick();
    expect(sent[0].items).toHaveLength(50);
  });

  it('never scrolls more than 3 times', () => {
    const { reader, scrolls } = setup({ doc: notificationsPage(3), loc: NOTIF_LOC });
    reader.reread({ notifications: true });
    for (let i = 0; i < 6; i++) reader.tick();
    reader.reread({ notifications: true });
    expect(scrolls).toHaveLength(3);
  });

  it('sends nothing while not active or off X', () => {
    const off = setup({ doc: notificationsPage(3), loc: NOTIF_LOC });
    off.setActive(false);
    off.reader.tick();
    const evil = setup({ doc: notificationsPage(3), loc: { pathname: '/notifications', href: 'https://evil.com/notifications' } });
    evil.reader.tick();
    expect(off.sent).toEqual([]);
    expect(evil.sent).toEqual([]);
  });

  it('the timeline read on /home carries the unread notification count', () => {
    const doc = load('x-home.html');
    const link = doc.createElement('a');
    link.setAttribute('data-testid', 'AppTabBar_Notifications_Link');
    link.setAttribute('aria-label', 'Notifications (3 unread items)');
    doc.body.append(link);
    const { reader, sent } = setup({ doc });
    reader.tick();
    expect(sent[0]).toMatchObject({ type: 'read', status: 'ok', notificationCount: 3 });
    expect(sent[0].kind).toBeUndefined();
    const plain = setup();
    plain.reader.tick();
    expect(plain.sent[0].notificationCount).toBe(0);
  });
});

describe('reader cadence', () => {
  it('ticks every 2 s for 15 s after start, then every 60 s', () => {
    vi.useFakeTimers();
    const { reader, ticks } = setup();
    reader.start();
    expect(ticks()).toBe(1);
    vi.advanceTimersByTime(15_000);
    expect(ticks()).toBe(1 + 7);
    vi.advanceTimersByTime(44_000);
    expect(ticks()).toBe(8);
    vi.advanceTimersByTime(16_000);
    expect(ticks()).toBe(9);
  });

  it('restarts the fast window on reread', () => {
    vi.useFakeTimers();
    const { reader, ticks } = setup();
    reader.start();
    vi.advanceTimersByTime(20_000);
    const before = ticks();
    reader.reread();
    expect(ticks()).toBe(before + 1);
    vi.advanceTimersByTime(15_000);
    expect(ticks()).toBe(before + 1 + 7);
    vi.advanceTimersByTime(30_000);
    expect(ticks()).toBe(before + 8);
  });
});

