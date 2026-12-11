// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { parseXNotifications, parseXPosts } from '../src/shared/x';
import { readNotificationCount, readNotifications, readTimeline } from '../src/shared/xDom';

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

const html = (body: string): Document => new DOMParser().parseFromString(body, 'text/html');

const NOTIFICATIONS = `<div data-testid="primaryColumn">
  <article data-testid="notification">
    <a href="/bob"><img src="https://pbs.twimg.com/profile_images/b.jpg" alt="Bob"></a>
    <div><a href="/bob"><span>Bob</span></a> <span>liked your post</span></div>
    <div data-testid="tweetText"><span>my cat replied to your post</span></div>
    <a href="/me/status/555"><time datetime="2026-12-01T10:00:00.000Z">Dec 1</time></a>
  </article>
  <article data-testid="notification">
    <a href="/cy"><img src="https://pbs.twimg.com/profile_images/c.jpg" alt="Cy"></a>
    <div><a href="/cy"><span>Cy</span></a> <span>followed you</span></div>
    <time datetime="2026-12-02T10:00:00.000Z">Dec 2</time>
  </article>
  <article data-testid="notification">
    <a href="/dee"><img src="https://pbs.twimg.com/profile_images/d.jpg" alt="Dee"></a>
    <div><a href="/dee"><span>Dee</span></a> <span>replied to your post</span></div>
    <a href="/dee/status/777"><time datetime="2026-12-03T10:00:00.000Z">Dec 3</time></a>
  </article>
</div>`;

describe('readNotifications', () => {
  it('reads like, follow and reply notifications', () => {
    const r = readNotifications(html(NOTIFICATIONS), { pathname: '/notifications' });
    expect(r.status).toBe('ok');
    const items = parseXNotifications(r.items);
    expect(items.map((n) => n.kind)).toEqual(['like', 'follow', 'reply']);
    expect(items.map((n) => n.postId)).toEqual(['555', null, '777']);
    expect(items.map((n) => n.actors[0].handle)).toEqual(['bob', 'cy', 'dee']);
    expect(items[0].actors).toEqual([{ name: 'Bob', handle: 'bob', avatar: 'https://pbs.twimg.com/profile_images/b.jpg' }]);
    expect(items[0].time).toBe('2026-12-01T10:00:00.000Z');
    expect(items[1].url).toBe('https://x.com/cy');
    expect(new Set(items.map((n) => n.id)).size).toBe(3);
  });

  it('infers the kind from the summary, not from the quoted post text', () => {
    const [n] = parseXNotifications(readNotifications(html(NOTIFICATIONS), { pathname: '/notifications' }).items);
    expect(n.kind).toBe('like');
  });

  it('never counts a handle mentioned in the quoted post text as an actor', () => {
    const doc = html(`<div data-testid="primaryColumn"><article data-testid="notification">
      <a href="/bob"><img src="https://pbs.twimg.com/profile_images/b.jpg" alt="Bob"></a>
      <div><a href="/bob"><span>Bob</span></a> <span>liked your post</span></div>
      <div data-testid="tweetText">thanks <a href="/mallory">@mallory</a> and <a href="/eve/">@eve</a></div>
      <a href="/me/status/555"><time datetime="2026-12-01T10:00:00.000Z">Dec 1</time></a>
    </article></div>`);
    const [n] = parseXNotifications(readNotifications(doc, { pathname: '/notifications' }).items);
    expect(n.actors.map((a) => a.handle)).toEqual(['bob']);
    expect(n.text).toContain('@mallory');
  });

  it('gives the same id on a second read', () => {
    const a = readNotifications(html(NOTIFICATIONS), { pathname: '/notifications' }).items;
    const b = readNotifications(html(NOTIFICATIONS), { pathname: '/notifications' }).items;
    expect(a).toEqual(b);
  });

  it('takes an avatar from X\'s avatar container when the picture is not inside a profile link', () => {
    const doc = html(`<div data-testid="primaryColumn"><article data-testid="notification">
      <div data-testid="UserAvatar-Container-luna_cat"><img src="https://pbs.twimg.com/profile_images/1/a.jpg"></div>
      <a href="/luna_cat"><span>Luna</span></a> liked your post
      <time datetime="2026-12-10T10:00:00.000Z"></time>
    </article></div>`);
    const [n] = parseXNotifications(readNotifications(doc, { pathname: '/notifications' }).items);
    expect(n?.actors).toEqual([{ name: 'Luna', handle: 'luna_cat', avatar: 'https://pbs.twimg.com/profile_images/1/a.jpg' }]);
  });

  it('lists an actor that only has an avatar container, and still caps actors at five', () => {
    const avatars = Array.from({ length: 8 }, (_, i) => `<div data-testid="UserAvatar-Container-user${i}"><img src="https://pbs.twimg.com/p/${i}.jpg"></div>`).join('');
    const doc = html(`<div data-testid="primaryColumn"><article data-testid="notification">${avatars} liked your post
      <time datetime="2026-12-10T10:00:00.000Z"></time></article></div>`);
    const [n] = parseXNotifications(readNotifications(doc, { pathname: '/notifications' }).items);
    expect(n?.actors.map((a) => a.handle)).toEqual(['user0', 'user1', 'user2', 'user3', 'user4']);
  });

  it('assigns profile pictures found anywhere in the notification, in order, to actors without one', () => {
    const doc = html(`<div data-testid="primaryColumn"><article data-testid="notification">
      <div><img src="https://pbs.twimg.com/profile_images/111/a_bigger.jpg"><img src="https://pbs.twimg.com/profile_images/222/b_bigger.jpg"></div>
      <a href="/luna_cat"><span>Luna</span></a> and <a href="/mo_x"><span>Mo</span></a> liked your post
      <img src="https://pbs.twimg.com/media/not-a-profile.jpg"><img src="https://abs-0.twimg.com/emoji/v2/svg/1f600.svg">
      <time datetime="2026-12-10T10:00:00.000Z"></time></article></div>`);
    const [n] = parseXNotifications(readNotifications(doc, { pathname: '/notifications' }).items);
    expect(n?.actors).toEqual([
      { name: 'Luna', handle: 'luna_cat', avatar: 'https://pbs.twimg.com/profile_images/111/a_bigger.jpg' },
      { name: 'Mo', handle: 'mo_x', avatar: 'https://pbs.twimg.com/profile_images/222/b_bigger.jpg' },
    ]);
  });

  it('reads a profile picture drawn as a CSS background image', () => {
    const doc = html(`<div data-testid="primaryColumn"><article data-testid="notification">
      <div style="background-image: url(&quot;https://pbs.twimg.com/profile_images/333/c_bigger.jpg&quot;)"></div>
      <a href="/luna_cat"><span>Luna</span></a> followed you
      <time datetime="2026-12-10T10:00:00.000Z"></time></article></div>`);
    const [n] = parseXNotifications(readNotifications(doc, { pathname: '/notifications' }).items);
    expect(n?.actors[0]?.avatar).toBe('https://pbs.twimg.com/profile_images/333/c_bigger.jpg');
  });

  it('is unreadable without notifications or without the column', () => {
    expect(readNotifications(html('<div data-testid="primaryColumn"><p>Nothing</p></div>'), { pathname: '/notifications' })).toEqual({
      status: 'unreadable',
      items: [],
    });
    expect(readNotifications(html('<p>hi</p>'), { pathname: '/notifications' }).status).toBe('unreadable');
  });

  it('is signed out on the login path or with a login link', () => {
    expect(readNotifications(html(''), { pathname: '/i/flow/login' })).toEqual({ status: 'signedOut', items: [] });
    expect(readNotifications(html('<a href="/login">Log in</a>'), { pathname: '/notifications' }).status).toBe('signedOut');
  });
});

describe('readNotificationCount', () => {
  const link = (inner: string) => `<a data-testid="AppTabBar_Notifications_Link" href="/notifications">${inner}</a>`;
  it('reads the unread badge', () => {
    expect(readNotificationCount(html(link('<div aria-label="3 unread items">3</div>')))).toBe(3);
    expect(readNotificationCount(html(link('<div aria-label="99+ unread items">99+</div>')))).toBe(99);
    expect(readNotificationCount(html(`<a data-testid="AppTabBar_Notifications_Link" aria-label="3 unread items"></a>`))).toBe(3);
  });
  it('is 0 without a badge or link, and capped at 999', () => {
    expect(readNotificationCount(html(link('<span>Notifications</span>')))).toBe(0);
    expect(readNotificationCount(html('<p>x</p>'))).toBe(0);
    expect(readNotificationCount(html(link('<div aria-label="5000 unread items"></div>')))).toBe(999);
  });
  it('rides along on a timeline read', () => {
    const doc = load('x-home.html');
    expect(readTimeline(doc, { pathname: '/home' }).notificationCount).toBe(0);
    const badge = doc.createElement('div');
    badge.innerHTML = link('<div aria-label="7 unread items">7</div>');
    doc.body.appendChild(badge);
    expect(readTimeline(doc, { pathname: '/home' }).notificationCount).toBe(7);
  });
});
