import { parseXNotifications, parseXPosts } from './x';

/**
 * Every selector the reader depends on, in one place so a change in X's markup is a one-file fix.
 * `notification` and `notificationsLink` are a best guess at X's current markup: nobody has seen the
 * real notifications page yet, so correct them here from a real page dump.
 */
export const SELECTORS = {
  primaryColumn: '[data-testid="primaryColumn"]',
  tweet: 'article[data-testid="tweet"]',
  text: '[data-testid="tweetText"]',
  userName: '[data-testid="User-Name"]',
  avatar: '[data-testid="Tweet-User-Avatar"] img',
  photos: '[data-testid="tweetPhoto"] img',
  reply: '[data-testid="reply"]',
  retweet: '[data-testid="retweet"]',
  like: '[data-testid="like"]',
  time: 'time',
  statusLink: 'a[href*="/status/"]',
  notification: 'article[data-testid="notification"]',
  notificationsLink: 'a[data-testid="AppTabBar_Notifications_Link"]',
  loginLink: 'a[href*="/login"], a[href*="/i/flow/login"]',
} as const;

export type TimelineRead = { status: 'ok' | 'signedOut' | 'unreadable'; posts: unknown[]; notificationCount?: number };

const SIGNED_OUT_PATHS = ['/i/flow/login', '/login', '/i/flow/signup'];

/** The login and signup pages, which readTimeline reports as signed out. */
export function isSignedOutPath(pathname: string): boolean {
  return SIGNED_OUT_PATHS.some((p) => pathname.startsWith(p));
}

function statusId(href: string | null): string | null {
  const m = href ? /\/status\/(\d+)/.exec(href) : null;
  return m ? m[1] : null;
}

function countFrom(el: Element | null): number {
  const label = el?.getAttribute('aria-label') ?? '';
  const m = /^\s*(\d[\d,.]*)/.exec(label);
  if (!m) return 0;
  const n = Number(m[1].replace(/[,.]/g, ''));
  return Number.isFinite(n) ? n : 0;
}

/**
 * Promoted posts carry no timestamp, whatever the language; the English label is a second sign.
 * Spans inside the post's own text don't count, so a post that just says "Ad" isn't one.
 */
function isPromoted(article: Element): boolean {
  if (!article.querySelector(SELECTORS.time)) return true;
  for (const span of article.querySelectorAll('span')) {
    if (span.children.length > 0 || span.closest(SELECTORS.text)) continue;
    const t = span.textContent?.trim();
    if (t === 'Ad' || t === 'Promoted') return true;
  }
  return false;
}

function readArticle(article: Element): Record<string, unknown> | null {
  const promoted = isPromoted(article);
  const timeEl = article.querySelector(SELECTORS.time);
  let id = statusId(timeEl?.closest(SELECTORS.statusLink)?.getAttribute('href') ?? null);
  if (!id && promoted) {
    for (const a of article.querySelectorAll(SELECTORS.statusLink)) {
      id = statusId(a.getAttribute('href'));
      if (id) break;
    }
  }
  if (!id) return null;

  const nameBlock = article.querySelector(SELECTORS.userName);
  let name = '';
  let handle = '';
  if (nameBlock) {
    for (const a of nameBlock.querySelectorAll('a')) {
      const t = a.textContent?.trim() ?? '';
      if (!t) continue;
      if (t.startsWith('@')) {
        if (!handle) handle = t;
      } else if (!name) name = t;
    }
  }

  return {
    id,
    time: timeEl?.getAttribute('datetime') ?? null,
    text: article.querySelector(SELECTORS.text)?.textContent?.trim() ?? '',
    author: { name, handle, avatar: article.querySelector(SELECTORS.avatar)?.getAttribute('src') ?? null },
    images: [...article.querySelectorAll(SELECTORS.photos)].map((i) => i.getAttribute('src') ?? ''),
    counts: {
      replies: countFrom(article.querySelector(SELECTORS.reply)),
      reposts: countFrom(article.querySelector(SELECTORS.retweet)),
      likes: countFrom(article.querySelector(SELECTORS.like)),
    },
    promoted,
  };
}

/** Reads the timeline out of X's DOM. Read-only: never clicks or dispatches anything. */
export function readTimeline(doc: Document, loc: { pathname: string }): TimelineRead {
  if (isSignedOutPath(loc.pathname)) return { status: 'signedOut', posts: [] };
  const column = doc.querySelector(SELECTORS.primaryColumn);
  if (!column) {
    return doc.querySelector(SELECTORS.loginLink)
      ? { status: 'signedOut', posts: [] }
      : { status: 'unreadable', posts: [] };
  }
  const posts: unknown[] = [];
  for (const article of doc.querySelectorAll(SELECTORS.tweet)) {
    const p = readArticle(article);
    if (p) posts.push(p);
  }
  if (parseXPosts(posts).length === 0) return { status: 'unreadable', posts: [] };
  return { status: 'ok', posts, notificationCount: readNotificationCount(doc) };
}

const MAX_BADGE = 999;

/** The unread badge on the sidebar's Notifications link: 0 to 999, 0 when absent or unreadable. */
export function readNotificationCount(doc: Document): number {
  const link = doc.querySelector(SELECTORS.notificationsLink);
  if (!link) return 0;
  const labelled = [link, ...link.querySelectorAll('[aria-label]')];
  for (const el of labelled) {
    const m = /(\d[\d,]*)/.exec(el.getAttribute('aria-label') ?? '');
    if (!m) continue;
    const n = Number(m[1].replace(/,/g, ''));
    if (Number.isFinite(n)) return Math.min(Math.max(Math.floor(n), 0), MAX_BADGE);
  }
  return 0;
}

const KIND_PATTERNS: [string, RegExp][] = [
  ['follow', /\bfollowed you\b/i],
  ['quote', /\bquoted\b/i],
  ['repost', /\b(reposted|retweeted)\b/i],
  ['like', /\bliked\b/i],
  ['mention', /\bmentioned you\b/i],
  ['reply', /\breplied\b/i],
];

function collapse(s: string | null | undefined): string {
  return (s ?? '').replace(/\s+/g, ' ').trim();
}

/** A short stable hash (FNV-1a) for notifications that carry neither a post nor a time. */
function shortHash(s: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(36);
}

const PROFILE_PICTURE = /https:\/\/pbs\.twimg\.com\/profile_images\/[^\s"')&]+/g;

/** Profile picture URLs inside an element, in page order, from images and CSS backgrounds. */
function profilePictures(root: Element): string[] {
  const found: string[] = [];
  for (const el of root.querySelectorAll('img, [style*="background-image"]')) {
    const raw = el.tagName === 'IMG' ? (el.getAttribute('src') ?? '') : (el.getAttribute('style') ?? '').replaceAll('&quot;', '"');
    for (const m of raw.match(PROFILE_PICTURE) ?? []) if (!found.includes(m)) found.push(m);
  }
  return found;
}

function readNotification(article: Element): Record<string, unknown> | null {
  // The summary line is everything except the quoted post, so a post saying "liked" doesn't decide the kind.
  const clone = article.cloneNode(true) as Element;
  for (const t of clone.querySelectorAll(SELECTORS.text)) t.remove();
  const summary = collapse(clone.textContent);
  const quoted = collapse(article.querySelector(SELECTORS.text)?.textContent);
  const text = collapse(`${summary} ${quoted}`);
  if (!text) return null;
  const kind = KIND_PATTERNS.find(([, re]) => re.test(summary))?.[0] ?? 'other';

  const actors: { name: string; handle: string; avatar: string | null }[] = [];
  for (const a of article.querySelectorAll('a[href^="/"]')) {
    // A handle mentioned in the quoted post's text is not someone who acted.
    if (a.closest(SELECTORS.text)) continue;
    const m = /^\/([A-Za-z0-9_]{1,15})\/?$/.exec(a.getAttribute('href') ?? '');
    if (!m) continue;
    let actor = actors.find((x) => x.handle === m[1]);
    if (!actor) {
      if (actors.length >= 5) continue;
      actor = { name: '', handle: m[1], avatar: null };
      actors.push(actor);
    }
    const img = a.querySelector('img');
    if (img && !actor.avatar) actor.avatar = img.getAttribute('src');
    if (!actor.name) actor.name = collapse(a.textContent) || collapse(img?.getAttribute('alt'));
  }
  // X's avatars are often not inside a profile link: take them from the avatar container, named by handle.
  for (const box of article.querySelectorAll('[data-testid^="UserAvatar-Container-"]')) {
    const handle = (box.getAttribute('data-testid') ?? '').slice('UserAvatar-Container-'.length);
    if (!/^[A-Za-z0-9_]{1,15}$/.test(handle)) continue;
    let actor = actors.find((x) => x.handle === handle);
    if (!actor) {
      if (actors.length >= 5) continue;
      actor = { name: '', handle, avatar: null };
      actors.push(actor);
    }
    const src = box.querySelector('img')?.getAttribute('src');
    if (src && !actor.avatar) actor.avatar = src;
  }

  // Last resort for pictures X does not tie to a link or an avatar container: any profile picture in the
  // item (an <img> or a CSS background), in page order, goes to the next actor still without one.
  const pictures = profilePictures(article);
  for (const actor of actors) {
    if (actor.avatar) continue;
    const next = pictures.find((u) => !actors.some((x) => x.avatar === u));
    if (next) actor.avatar = next;
  }

  let postId: string | null = null;
  for (const a of article.querySelectorAll(SELECTORS.statusLink)) {
    postId = statusId(a.getAttribute('href'));
    if (postId) break;
  }
  const time = article.querySelector(SELECTORS.time)?.getAttribute('datetime') ?? null;
  const ms = time ? Date.parse(time) : NaN;
  const parts = postId || Number.isFinite(ms) ? [postId, kind, Number.isFinite(ms) ? String(ms) : null] : [];
  const id = parts.length ? parts.filter(Boolean).join('-') : `h${shortHash(text)}`;
  return { id, kind, text, actors, time, postId };
}

/** Reads the notifications page out of X's DOM. Read-only: never clicks or dispatches anything. */
export function readNotifications(
  doc: Document,
  loc: { pathname: string },
): { status: 'ok' | 'signedOut' | 'unreadable'; items: unknown[] } {
  if (isSignedOutPath(loc.pathname)) return { status: 'signedOut', items: [] };
  if (!doc.querySelector(SELECTORS.primaryColumn)) {
    return doc.querySelector(SELECTORS.loginLink)
      ? { status: 'signedOut', items: [] }
      : { status: 'unreadable', items: [] };
  }
  const items: unknown[] = [];
  for (const article of doc.querySelectorAll(SELECTORS.notification)) {
    const n = readNotification(article);
    if (n) items.push(n);
  }
  if (parseXNotifications(items).length === 0) return { status: 'unreadable', items: [] };
  return { status: 'ok', items };
}
