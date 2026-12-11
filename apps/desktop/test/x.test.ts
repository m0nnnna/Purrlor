import { describe, expect, it } from 'vitest';
import {
  actionUrl,
  intentDone,
  isStatusId,
  isXUrl,
  MAX_ACTORS,
  MAX_NOTIFICATIONS,
  parseXNotifications,
  parseXPosts,
  X_DRAFT_MAX,
  X_PARTITION,
} from '../src/shared/x';

const post = (over: Record<string, unknown> = {}) => ({
  id: '123',
  url: 'https://evil.example/',
  time: '2026-12-01T10:00:00Z',
  text: 'hello',
  author: { name: 'Ann', handle: '@ann', avatar: 'https://pbs.twimg.com/a.jpg' },
  images: [],
  counts: { replies: 1, reposts: 2, likes: 3 },
  promoted: false,
  ...over,
});

describe('parseXPosts', () => {
  it('keeps a valid post and rebuilds its url', () => {
    const [p] = parseXPosts([post()]);
    expect(p.url).toBe('https://x.com/i/web/status/123');
    expect(p.author.handle).toBe('ann');
    expect(p.counts).toEqual({ replies: 1, reposts: 2, likes: 3 });
    expect(p.time).toBe('2026-12-01T10:00:00Z');
  });

  it('drops entries with a bad id or that are not objects', () => {
    expect(parseXPosts([post({ id: '12a' }), null, 5, 'x', post({ id: '9' })]).map((p) => p.id)).toEqual(['9']);
  });

  it('only keeps https images', () => {
    const [p] = parseXPosts([post({ images: ['javascript:alert(1)', 'http://a.example/i.png', 'https://a.example/i.png'] })]);
    expect(p.images).toEqual(['https://a.example/i.png']);
  });

  it('truncates text and caps the number of posts', () => {
    expect(parseXPosts([post({ text: 'a'.repeat(5000) })])[0].text).toHaveLength(1000);
    const many = Array.from({ length: 80 }, (_, i) => post({ id: String(i) }));
    expect(parseXPosts(many)).toHaveLength(50);
  });

  it('coerces counts and promoted', () => {
    const [p] = parseXPosts([post({ counts: { replies: 1, reposts: 2, likes: -3 }, promoted: 'yes' })]);
    expect(p.counts.likes).toBe(0);
    expect(p.promoted).toBe(false);
    expect(parseXPosts([post({ counts: { likes: '7' } })])[0].counts.likes).toBe(0);
    expect(parseXPosts([post({ promoted: true })])[0].promoted).toBe(true);
  });

  it('nulls a bad time', () => {
    expect(parseXPosts([post({ time: 'nope' })])[0].time).toBeNull();
  });

  it('nulls an overlong time', () => {
    // V8 skips a parenthesised comment, so this parses unless the string is bounded first.
    const long = `Dec 1 2026 (${'a'.repeat(100)})`;
    expect(Number.isFinite(Date.parse(long))).toBe(true);
    expect(parseXPosts([post({ time: long })])[0].time).toBeNull();
  });

  it('keeps at most 4 images', () => {
    const images = Array.from({ length: 6 }, (_, i) => `https://a.example/${i}.png`);
    expect(parseXPosts([post({ images })])[0].images).toEqual(images.slice(0, 4));
  });

  it('drops urls longer than 2048 characters', () => {
    const long = 'https://a.example/' + 'a'.repeat(2048);
    const [p] = parseXPosts([post({ images: [long], author: { name: 'Ann', handle: 'ann', avatar: long } })]);
    expect(p.images).toEqual([]);
    expect(p.author.avatar).toBeNull();
  });

  it('caps the name and handle', () => {
    const [p] = parseXPosts([post({ author: { name: 'n'.repeat(300), handle: '@' + 'h'.repeat(300), avatar: null } })]);
    expect(p.author.name).toHaveLength(100);
    expect(p.author.handle).toHaveLength(50);
    expect(p.author.handle.startsWith('@')).toBe(false);
  });

  it('only keeps an https avatar', () => {
    const avatar = (a: unknown) => parseXPosts([post({ author: { name: 'Ann', handle: 'ann', avatar: a } })])[0].author.avatar;
    expect(avatar('http://pbs.twimg.com/a.jpg')).toBeNull();
    expect(avatar('javascript:alert(1)')).toBeNull();
    expect(avatar('https://pbs.twimg.com/a.jpg')).toBe('https://pbs.twimg.com/a.jpg');
  });

  it('returns [] for non-arrays', () => {
    expect(parseXPosts({ id: '1' })).toEqual([]);
    expect(parseXPosts(null)).toEqual([]);
  });

  it('does not pollute prototypes', () => {
    const raw = JSON.parse('[{"id":"1","__proto__":{"polluted":true},"counts":{"__proto__":{"polluted":true}}}]');
    const out = parseXPosts(raw);
    expect(out).toHaveLength(1);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    expect((out[0] as unknown as Record<string, unknown>).polluted).toBeUndefined();
  });
});

describe('isStatusId', () => {
  it('accepts digits only', () => {
    expect(isStatusId('123')).toBe(true);
    expect(isStatusId('12a')).toBe(false);
    expect(isStatusId(123)).toBe(false);
    expect(isStatusId('1'.repeat(26))).toBe(false);
  });
});

describe('isXUrl', () => {
  it('accepts X hosts over https', () => {
    expect(isXUrl('https://x.com/home')).toBe(true);
    expect(isXUrl('https://twitter.com/x')).toBe(true);
    expect(isXUrl('https://www.x.com/')).toBe(true);
  });
  it('rejects everything else', () => {
    for (const u of ['http://x.com/', 'https://x.com.evil.com/', 'https://evil.com/x.com', '//x.com', 'javascript:1']) {
      expect(isXUrl(u)).toBe(false);
    }
  });
});

describe('actionUrl drafts and notifications', () => {
  it('puts compose text into the intent page, encoded', () => {
    expect(actionUrl('compose', undefined, 'a&b #c 100%\nnew')).toBe('https://x.com/intent/post?text=a%26b%20%23c%20100%25%0Anew');
  });
  it('keeps the plain compose page for blank or missing text', () => {
    expect(actionUrl('compose', undefined, '   ')).toBe('https://x.com/compose/post');
    expect(actionUrl('compose')).toBe('https://x.com/compose/post');
  });
  it('cuts the text to X_DRAFT_MAX before encoding', () => {
    expect(actionUrl('compose', undefined, 'a'.repeat(1500))).toBe(`https://x.com/intent/post?text=${'a'.repeat(X_DRAFT_MAX)}`);
  });
  it('ignores text for every other kind', () => {
    expect(actionUrl('like', '1', 'ignored')).toBe('https://x.com/intent/like?tweet_id=1');
    expect(actionUrl('reply', '1', 'ignored')).toBe('https://x.com/intent/post?in_reply_to=1');
  });
  it('opens the notifications page without an id', () => {
    expect(actionUrl('notifications')).toBe('https://x.com/notifications');
  });
  it('always yields an X url whose only parameter is text', () => {
    const url = actionUrl('compose', undefined, 'hi &x=1 #tag')!;
    expect(isXUrl(url)).toBe(true);
    expect([...new URL(url).searchParams.keys()]).toEqual(['text']);
    expect(new URL(url).searchParams.get('text')).toBe('hi &x=1 #tag');
    expect(isXUrl(actionUrl('notifications')!)).toBe(true);
  });
});

describe('actionUrl', () => {
  it('builds intent urls for like, repost and reply, the post for open, and compose', () => {
    expect(actionUrl('like', '123')).toBe('https://x.com/intent/like?tweet_id=123');
    expect(actionUrl('repost', '123')).toBe('https://x.com/intent/retweet?tweet_id=123');
    expect(actionUrl('reply', '123')).toBe('https://x.com/intent/post?in_reply_to=123');
    expect(actionUrl('open', '123')).toBe('https://x.com/i/web/status/123');
    expect(actionUrl('compose')).toBe('https://x.com/compose/post');
  });
  it('every action url is an X url', () => {
    for (const k of ['like', 'repost', 'reply', 'open'] as const) expect(isXUrl(actionUrl(k, '9')!)).toBe(true);
  });
  it('refuses bad input', () => {
    expect(actionUrl('like', '123/../../logout')).toBeNull();
    expect(actionUrl('repost', '1&x=2')).toBeNull();
    expect(actionUrl('reply', '1#frag')).toBeNull();
    expect(actionUrl('reply')).toBeNull();
    expect(actionUrl('bogus' as never, '1')).toBeNull();
  });
  it('exports the partition', () => {
    expect(X_PARTITION).toBe('persist:x');
  });
});

describe('actionUrl code points', () => {
  const noLone = (u: string) => expect(u).not.toMatch(/%ED%[AB]/i);
  it('never splits a surrogate pair at the cap', () => {
    for (const n of [999, 1000]) {
      const url = actionUrl('compose', undefined, 'a'.repeat(n) + '\u{1F600}')!;
      noLone(url);
      expect(new URL(url).searchParams.get('text')).toBe('a'.repeat(n) + (n === 999 ? '\u{1F600}' : ''));
    }
  });
  it('round-trips an emoji in a short draft', () => {
    const url = actionUrl('compose', undefined, 'hi \u{1F600} there')!;
    expect(new URL(url).searchParams.get('text')).toBe('hi \u{1F600} there');
  });
  it('does not throw on a lone surrogate', () => {
    const url = actionUrl('compose', undefined, 'a\uD83D b')!;
    noLone(url);
    expect(new URL(url).searchParams.get('text')).toBe('a\uFFFD b');
  });
  it('cuts CJK text at 1000 code points', () => {
    const url = actionUrl('compose', undefined, '\u4E2D'.repeat(1500))!;
    expect(Array.from(new URL(url).searchParams.get('text')!)).toHaveLength(X_DRAFT_MAX);
  });
});

describe('intentDone', () => {
  it('never closes a compose draft', () => {
    expect(intentDone('https://x.com/intent/post?text=hi', 'https://x.com/home')).toBe(false);
  });
  const start = 'https://x.com/intent/like?tweet_id=1';
  it('is true once an intent window lands on another X page', () => {
    expect(intentDone(start, 'https://x.com/home')).toBe(true);
    expect(intentDone(start, 'https://x.com/someone/status/1')).toBe(true);
    expect(intentDone('https://x.com/intent/post?in_reply_to=1', 'https://x.com/i/web/status/1')).toBe(true);
  });
  it('is false while still in the intent flow or signing in', () => {
    expect(intentDone(start, 'https://x.com/intent/like?tweet_id=1')).toBe(false);
    expect(intentDone(start, 'https://x.com/intent/like/success')).toBe(false);
    expect(intentDone(start, 'https://x.com/i/flow/login?redirect_after_login=x')).toBe(false);
    expect(intentDone(start, 'https://x.com/login')).toBe(false);
    expect(intentDone(start, 'https://x.com/account/access')).toBe(false);
    expect(intentDone(start, 'https://x.com/logout')).toBe(false);
  });
  it('is false off X, and for windows that did not start on an intent page', () => {
    expect(intentDone(start, 'https://evil.example/home')).toBe(false);
    expect(intentDone(start, 'about:blank')).toBe(false);
    expect(intentDone('https://x.com/compose/post', 'https://x.com/home')).toBe(false);
    expect(intentDone('https://x.com/i/web/status/1', 'https://x.com/home')).toBe(false);
    expect(intentDone('https://evil.example/intent/like', 'https://x.com/home')).toBe(false);
  });
});

const notif = (over: Record<string, unknown> = {}) => ({
  id: 'n-1',
  kind: 'like',
  text: 'Bob liked your post',
  actors: [{ name: 'Bob', handle: '@bob', avatar: 'https://pbs.twimg.com/b.jpg' }],
  time: '2026-12-01T10:00:00Z',
  postId: '555',
  url: 'https://evil.example/',
  ...over,
});

describe('parseXNotifications', () => {
  it('keeps a valid entry and rebuilds its url', () => {
    expect(parseXNotifications([notif()])).toEqual([
      {
        id: 'n-1',
        kind: 'like',
        text: 'Bob liked your post',
        actors: [{ name: 'Bob', handle: 'bob', avatar: 'https://pbs.twimg.com/b.jpg' }],
        time: '2026-12-01T10:00:00Z',
        postId: '555',
        url: 'https://x.com/i/web/status/555',
      },
    ]);
  });

  it('drops entries with a bad id', () => {
    const bad = ['', 'a b', 'a'.repeat(65), 7].map((id) => notif({ id }));
    expect(parseXNotifications([...bad, notif({ id: 'a'.repeat(64) })]).map((n) => n.id)).toEqual(['a'.repeat(64)]);
  });

  it('turns an unknown kind into other', () => {
    expect(parseXNotifications([notif({ kind: 'poke' }), notif({ id: 'x', kind: 5 })]).map((n) => n.kind)).toEqual(['other', 'other']);
  });

  it('bounds text, actors, names and handles', () => {
    const actors = Array.from({ length: 6 }, (_, i) => ({ name: 'n'.repeat(300), handle: `@${'h'.repeat(80)}${i}`, avatar: null }));
    const [n] = parseXNotifications([notif({ text: 't'.repeat(900), actors })]);
    expect(n.text).toHaveLength(500);
    expect(n.actors).toHaveLength(MAX_ACTORS);
    expect(n.actors[0].name).toHaveLength(100);
    expect(n.actors[0].handle).toHaveLength(50);
  });

  it('only keeps https avatars', () => {
    const [n] = parseXNotifications([notif({ actors: [{ name: 'B', handle: 'bob', avatar: 'javascript:alert(1)' }] })]);
    expect(n.actors[0].avatar).toBeNull();
  });

  it('keeps only a parseable, short time', () => {
    expect(parseXNotifications([notif({ time: 'yesterday' })])[0].time).toBeNull();
    expect(parseXNotifications([notif({ time: '2026-12-01T10:00:00Z' + ' '.repeat(80) })])[0].time).toBeNull();
    expect(parseXNotifications([notif({ time: 5 })])[0].time).toBeNull();
  });

  it('falls back from post url to profile to the notifications page', () => {
    expect(parseXNotifications([notif({ postId: '1/../x' })])[0]).toMatchObject({ postId: null, url: 'https://x.com/bob' });
    expect(
      parseXNotifications([notif({ postId: null, actors: [{ name: 'E', handle: '../evil', avatar: null }] })])[0].url,
    ).toBe('https://x.com/notifications');
    expect(parseXNotifications([notif({ postId: null, actors: [] })])[0].url).toBe('https://x.com/notifications');
  });

  it('caps the number of notifications', () => {
    const many = Array.from({ length: 60 }, (_, i) => notif({ id: `n${i}` }));
    expect(parseXNotifications(many)).toHaveLength(MAX_NOTIFICATIONS);
    expect(MAX_NOTIFICATIONS).toBe(50);
  });

  it('never throws on junk', () => {
    expect(parseXNotifications('x')).toEqual([]);
    expect(parseXNotifications(null)).toEqual([]);
    expect(parseXNotifications([{}])).toEqual([]);
    expect(parseXNotifications([notif({ actors: 'nope' })])[0].actors).toEqual([]);
  });
});
