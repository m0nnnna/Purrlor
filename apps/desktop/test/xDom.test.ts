// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { parseXPosts } from '../src/shared/x';
import { readTimeline } from '../src/shared/xDom';

function load(name: string): Document {
  const html = readFileSync(join(__dirname, 'fixtures', name), 'utf8');
  return new DOMParser().parseFromString(html, 'text/html');
}

describe('readTimeline', () => {
  it('reads the home fixture', () => {
    const r = readTimeline(load('x-home.html'), { pathname: '/home' });
    expect(r.status).toBe('ok');
    const posts = parseXPosts(r.posts);
    expect(posts.map((p) => p.id)).toEqual(['1001', '1002', '1003']);
    expect(posts[0]).toMatchObject({
      text: 'Hello world',
      time: '2026-12-01T10:00:00.000Z',
      author: { name: 'Alice', handle: 'alice', avatar: 'https://pbs.twimg.com/profile_images/1/a.jpg' },
      images: ['https://pbs.twimg.com/media/one.jpg'],
      counts: { replies: 12, reposts: 3, likes: 1204 },
    });
    expect(posts[1].text).toBe('');
    expect(posts[1].images).toHaveLength(2);
    expect(posts.filter((p) => p.promoted).map((p) => p.id)).toEqual(['1003']);
  });

  it('reports signedOut on the login flow', () => {
    expect(readTimeline(load('x-login.html'), { pathname: '/i/flow/login' }).status).toBe('signedOut');
  });

  it('reports signedOut with no primary column and a login link', () => {
    expect(readTimeline(load('x-login.html'), { pathname: '/home' }).status).toBe('signedOut');
  });

  it('reports unreadable with a primary column and no articles', () => {
    const doc = new DOMParser().parseFromString('<div data-testid="primaryColumn"></div>', 'text/html');
    expect(readTimeline(doc, { pathname: '/home' })).toEqual({ status: 'unreadable', posts: [] });
  });

  it('keeps an article without text', () => {
    const doc = new DOMParser().parseFromString(
      '<div data-testid="primaryColumn"><article data-testid="tweet"><a href="/x/status/7"><time datetime="2026-12-01T10:00:00Z"></time></a></article></div>',
      'text/html',
    );
    const r = readTimeline(doc, { pathname: '/home' });
    expect(r.status).toBe('ok');
    expect(parseXPosts(r.posts)[0]).toMatchObject({ id: '7', text: '' });
  });

  it('drops a promoted article with no status link', () => {
    const doc = new DOMParser().parseFromString(
      '<div data-testid="primaryColumn"><article data-testid="tweet"><span>Promoted</span></article></div>',
      'text/html',
    );
    expect(readTimeline(doc, { pathname: '/home' })).toEqual({ status: 'unreadable', posts: [] });
  });

  it('does not label a post whose text is exactly "Ad" as promoted', () => {
    const doc = new DOMParser().parseFromString(
      '<div data-testid="primaryColumn"><article data-testid="tweet"><a href="/x/status/8"><time datetime="2026-12-01T10:00:00Z"></time></a><div data-testid="tweetText"><span>Ad</span></div></article></div>',
      'text/html',
    );
    const [p] = parseXPosts(readTimeline(doc, { pathname: '/home' }).posts);
    expect(p).toMatchObject({ id: '8', text: 'Ad', promoted: false });
  });

  it('treats an article without a timestamp as promoted in any language, with the id from its status link', () => {
    const doc = new DOMParser().parseFromString(
      '<div data-testid="primaryColumn"><article data-testid="tweet"><div data-testid="tweetText"><span>Kauf was</span></div><div><span>Anzeige</span></div><a href="/brand/status/9">x</a></article></div>',
      'text/html',
    );
    const [p] = parseXPosts(readTimeline(doc, { pathname: '/home' }).posts);
    expect(p).toMatchObject({ id: '9', promoted: true, time: null });
  });

  it('drops an article without a timestamp or status link', () => {
    const doc = new DOMParser().parseFromString(
      '<div data-testid="primaryColumn"><article data-testid="tweet"><span>Anzeige</span><a href="/brand">x</a></article></div>',
      'text/html',
    );
    expect(readTimeline(doc, { pathname: '/home' })).toEqual({ status: 'unreadable', posts: [] });
  });
});
