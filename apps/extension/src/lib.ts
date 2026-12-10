/**
 * Pure helpers shared by the extension's worker, content script and options page. No `chrome`
 * usage, so everything here is unit-tested. The pairing format, the X host rule and the command
 * union mirror apps/desktop/src/shared/xExtension.ts and x.ts; they are copied rather than imported
 * because those modules pull in Node APIs, and the tests pin both to the same examples.
 */

export const EXT_VERSION = '0.1.0';

/** The content script reads every 2 s for the first 15 s after load, then once a minute. */
export const CONTENT_WINDOW_MS = 15_000;
export const CONTENT_INTERVAL_MS = 2_000;
export const CONTENT_MAX_SCROLLS = 3;
export const RECHECK_MS = 60_000;

/** The desktop drops anything past its first 50 posts; never send more than that. */
export const MAX_SEND_POSTS = 50;

const X_HOSTS = new Set(['x.com', 'www.x.com', 'twitter.com', 'www.twitter.com']);

export type XActionKind = 'like' | 'reply' | 'repost' | 'open' | 'compose' | 'notifications';
const ACTION_KINDS = new Set<string>(['like', 'reply', 'repost', 'open', 'compose', 'notifications']);

export type Command =
  | { type: 'start' }
  | { type: 'stop' }
  | { type: 'refresh' }
  | { type: 'startNotifications' }
  | { type: 'stopNotifications' }
  | { type: 'openWindow'; url: string; kind: XActionKind };

/** A read of the home timeline (or a sign-in page), from the content script to the worker. */
export type TimelineMessage = { type: 'read'; status: string; posts: unknown[]; notificationCount?: number };
/** A read of the notifications page, from the content script to the worker. */
export type NotificationsMessage = { type: 'read'; kind: 'notifications'; status: string; items: unknown[] };
export type ReadMessage = TimelineMessage | NotificationsMessage;

/** The unread badge is capped like the desktop's. */
export const MAX_NOTIFICATION_COUNT = 999;

/** X's notifications page and its sub-tabs (/notifications/mentions, ...), and nothing else. */
export function isNotificationsPath(pathname: string): boolean {
  return pathname === '/notifications' || pathname.startsWith('/notifications/');
}

export function parsePairing(text: string): { port: number; token: string } | null {
  const m = /^purrlor-pair:(\d{1,5}):([0-9a-f]{64})$/.exec(text.trim());
  if (!m) return null;
  const port = Number(m[1]);
  if (port < 1024 || port > 65535) return null;
  return { port, token: m[2] };
}

export function isAllowedXUrl(url: string): boolean {
  try {
    const u = new URL(url);
    return u.protocol === 'https:' && X_HOSTS.has(u.hostname);
  } catch {
    return false;
  }
}

const SIGN_IN_PREFIXES = ['/i/flow', '/login', '/account', '/logout'];

/** X's sign-in, sign-up, account and logout flows. */
export function isSignInPath(pathname: string): boolean {
  return SIGN_IN_PREFIXES.some((p) => pathname === p || pathname.startsWith(`${p}/`));
}

/**
 * True once an action popup that opened on an intent page has navigated somewhere that means the
 * user acted: another X page that is neither the intent flow nor a sign-in page. Mirrors
 * `intentDone` in apps/desktop/src/shared/x.ts, and the tests pin both to the same examples.
 */
export function intentDone(startUrl: string, toUrl: string): boolean {
  if (!isAllowedXUrl(startUrl) || !isAllowedXUrl(toUrl)) return false;
  const start = new URL(startUrl);
  if (!start.pathname.startsWith('/intent/') || start.searchParams.has('text')) return false;
  const to = new URL(toUrl).pathname;
  return !to.startsWith('/intent/') && !isSignInPath(to);
}

/** Keeps only well-formed commands, rebuilt without extra fields. */
export function readCommands(json: unknown): Command[] {
  if (!Array.isArray(json)) return [];
  const out: Command[] = [];
  for (const c of json) {
    if (c === null || typeof c !== 'object' || Array.isArray(c)) continue;
    const { type, url, kind } = c as Record<string, unknown>;
    if (
      type === 'start' ||
      type === 'stop' ||
      type === 'refresh' ||
      type === 'startNotifications' ||
      type === 'stopNotifications'
    ) {
      out.push({ type });
    } else if (
      type === 'openWindow' &&
      typeof url === 'string' &&
      isAllowedXUrl(url) &&
      typeof kind === 'string' &&
      ACTION_KINDS.has(kind)
    ) {
      out.push({ type, url, kind: kind as XActionKind });
    }
  }
  return out;
}
