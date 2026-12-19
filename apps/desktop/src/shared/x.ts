export type XPost = {
  id: string;
  url: string;
  time: string | null;
  text: string;
  author: { name: string; handle: string; avatar: string | null };
  images: string[];
  counts: { replies: number; reposts: number; likes: number };
  promoted: boolean;
};

export type XStatus = 'off' | 'loading' | 'ok' | 'signedOut' | 'unreadable' | 'extensionOffline';

export type XActionKind = 'like' | 'reply' | 'repost' | 'open' | 'compose' | 'notifications';

/** The most draft text, in code points, put into a compose link; X's own limit is lower for most accounts. */
export const X_DRAFT_MAX = 1000;

export const X_PARTITION = 'persist:x';

const X_HOSTS = new Set(['x.com', 'www.x.com', 'twitter.com', 'www.twitter.com']);
const MAX_POSTS = 50;
const MAX_TEXT = 1000;
const MAX_IMAGES = 4;
const MAX_URL = 2048;
/** An ISO timestamp is about 24 characters; anything longer is not parsed at all. */
const MAX_TIME = 64;

export function isStatusId(v: unknown): v is string {
  return typeof v === 'string' && /^\d{1,25}$/.test(v);
}

export function isXUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && X_HOSTS.has(u.hostname);
  } catch {
    return false;
  }
}

/** Lone surrogates become U+FFFD so `encodeURIComponent` can never throw. */
function wellFormed(s: string): string {
  return s.replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, '\uFFFD');
}

/**
 * X's web intent pages: one confirm button for the action, no timeline around it. The user still
 * presses X's own button; Purrlor only opens the page. `open` keeps the full post.
 */
export function actionUrl(kind: XActionKind, id?: string, text?: string): string | null {
  if (kind === 'compose') {
    if (typeof text === 'string' && text.trim() !== '') {
      return `https://x.com/intent/post?text=${encodeURIComponent(wellFormed(Array.from(text).slice(0, X_DRAFT_MAX).join('')))}`;
    }
    return 'https://x.com/compose/post';
  }
  if (kind === 'notifications') return 'https://x.com/notifications';
  if (!isStatusId(id)) return null;
  switch (kind) {
    case 'like':
      return `https://x.com/intent/like?tweet_id=${id}`;
    case 'repost':
      return `https://x.com/intent/retweet?tweet_id=${id}`;
    case 'reply':
      return `https://x.com/intent/post?in_reply_to=${id}`;
    case 'open':
      return `https://x.com/i/web/status/${id}`;
    default:
      return null;
  }
}

/** Pages a sign-in can pass through; leaving the intent page for these is not "the action is done". */
const SIGN_IN_PREFIXES = ['/i/flow', '/login', '/account', '/logout'];

/**
 * True once an action window that opened on an intent page has navigated somewhere that means the
 * user acted: another X page that is neither the intent flow nor a sign-in page. Windows opened on
 * anything else (compose, a post) are never closed this way.
 */
export function intentDone(startUrl: string, toUrl: string): boolean {
  if (!isXUrl(startUrl) || !isXUrl(toUrl)) return false;
  const start = new URL(startUrl);
  if (!start.pathname.startsWith('/intent/') || start.searchParams.has('text')) return false;
  const to = new URL(toUrl).pathname;
  return !to.startsWith('/intent/') && !SIGN_IN_PREFIXES.some((p) => to === p || to.startsWith(`${p}/`));
}

function obj(v: unknown): Record<string, unknown> | null {
  return v !== null && typeof v === 'object' && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function str(v: unknown, max: number): string {
  return typeof v === 'string' ? v.slice(0, max) : '';
}

function count(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? Math.floor(v) : 0;
}

function httpsUrl(v: unknown): string | null {
  if (typeof v !== 'string' || v.length > MAX_URL) return null;
  try {
    return new URL(v).protocol === 'https:' ? v : null;
  } catch {
    return null;
  }
}

export function parseXPosts(raw: unknown): XPost[] {
  if (!Array.isArray(raw)) return [];
  const out: XPost[] = [];
  for (const entry of raw) {
    if (out.length >= MAX_POSTS) break;
    const e = obj(entry);
    if (!e || !isStatusId(e.id)) continue;
    const author = obj(e.author);
    const counts = obj(e.counts);
    const images: string[] = [];
    if (Array.isArray(e.images)) {
      for (const img of e.images) {
        if (images.length >= MAX_IMAGES) break;
        const ok = httpsUrl(img);
        if (ok) images.push(ok);
      }
    }
    const time = typeof e.time === 'string' && e.time.length <= MAX_TIME && Number.isFinite(Date.parse(e.time)) ? e.time : null;
    out.push({
      id: e.id,
      url: `https://x.com/i/web/status/${e.id}`,
      time,
      text: str(e.text, MAX_TEXT),
      author: {
        name: str(author?.name, 100),
        handle: str(author?.handle, 51).replace(/^@/, '').slice(0, 50),
        avatar: httpsUrl(author?.avatar),
      },
      images,
      counts: { replies: count(counts?.replies), reposts: count(counts?.reposts), likes: count(counts?.likes) },
      promoted: e.promoted === true,
    });
  }
  return out;
}

export type XNotificationKind = 'like' | 'repost' | 'reply' | 'mention' | 'follow' | 'quote' | 'other';

export type XNotification = {
  id: string;
  kind: XNotificationKind;
  text: string;
  actors: { name: string; handle: string; avatar: string | null }[];
  time: string | null;
  postId: string | null;
  url: string;
};

export const MAX_NOTIFICATIONS = 50;
export const MAX_ACTORS = 5;
const MAX_NOTIFICATION_TEXT = 500;
const NOTIFICATION_KINDS: readonly string[] = ['like', 'repost', 'reply', 'mention', 'follow', 'quote', 'other'];

/** Everything here came from X's page, so it is bounded and rebuilt rather than trusted. Never throws. */
export function parseXNotifications(raw: unknown): XNotification[] {
  if (!Array.isArray(raw)) return [];
  const out: XNotification[] = [];
  for (const entry of raw) {
    if (out.length >= MAX_NOTIFICATIONS) break;
    const e = obj(entry);
    if (!e || typeof e.id !== 'string' || !/^[\w-]{1,64}$/.test(e.id)) continue;
    const actors: XNotification['actors'] = [];
    if (Array.isArray(e.actors)) {
      for (const a of e.actors) {
        if (actors.length >= MAX_ACTORS) break;
        const o = obj(a);
        if (!o) continue;
        actors.push({
          name: str(o.name, 100),
          handle: str(o.handle, 51).replace(/^@/, '').slice(0, 50),
          avatar: httpsUrl(o.avatar),
        });
      }
    }
    const time = typeof e.time === 'string' && e.time.length <= MAX_TIME && Number.isFinite(Date.parse(e.time)) ? e.time : null;
    const postId = isStatusId(e.postId) ? e.postId : null;
    const handle = actors[0]?.handle ?? '';
    const url = postId
      ? `https://x.com/i/web/status/${postId}`
      : /^[A-Za-z0-9_]{1,15}$/.test(handle)
        ? `https://x.com/${handle}`
        : 'https://x.com/notifications';
    out.push({
      id: e.id,
      kind: typeof e.kind === 'string' && NOTIFICATION_KINDS.includes(e.kind) ? (e.kind as XNotificationKind) : 'other',
      text: str(e.text, MAX_NOTIFICATION_TEXT),
      actors,
      time,
      postId,
      url,
    });
  }
  return out;
}
