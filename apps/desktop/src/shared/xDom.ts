import { parseXPosts } from './x';

/** Every selector the reader depends on, in one place so a change in X's markup is a one-file fix. */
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
  loginLink: 'a[href*="/login"], a[href*="/i/flow/login"]',
} as const;

export type TimelineRead = { status: 'ok' | 'signedOut' | 'unreadable'; posts: unknown[] };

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
  return { status: 'ok', posts };
}
