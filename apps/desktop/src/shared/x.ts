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

export type XActionKind = 'like' | 'reply' | 'repost' | 'open' | 'compose';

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

export function actionUrl(kind: XActionKind, id?: string): string | null {
  if (kind === 'compose') return 'https://x.com/compose/post';
  if (kind === 'like' || kind === 'reply' || kind === 'repost' || kind === 'open') {
    return isStatusId(id) ? `https://x.com/i/web/status/${id}` : null;
  }
  return null;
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
