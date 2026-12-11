import { useCallback, useEffect, useState } from 'react';
import { desktopBridge, type DesktopInfo, type DesktopSettings, type XPairing, type XSource } from './desktopBridge';

/**
 * Your own X timeline, read by the desktop app (apps/desktop, src/shared/x.ts) and handed over the
 * bridge. Web and desktop share no code, so the types and the checks of `parseXPosts` are repeated
 * here: whatever the bridge sends is checked again before it is shown.
 */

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

const MAX_POSTS = 50;
const MAX_TEXT = 1000;
const MAX_IMAGES = 4;
const MAX_URL = 2048;
/** An ISO timestamp is about 24 characters; anything longer is not parsed at all. */
const MAX_TIME = 64;
const MAX_NOTIFICATIONS = 50;
const MAX_ACTORS = 5;
const MAX_NOTIFICATION_TEXT = 500;
const MAX_UNREAD = 999;
const NOTIFICATION_KINDS: readonly string[] = ['like', 'repost', 'reply', 'mention', 'follow', 'quote', 'other'];
const STATUSES: readonly XStatus[] = ['off', 'loading', 'ok', 'signedOut', 'unreadable', 'extensionOffline'];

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

export function readXPosts(raw: unknown): XPost[] {
  if (!Array.isArray(raw)) return [];
  const out: XPost[] = [];
  for (const entry of raw) {
    if (out.length >= MAX_POSTS) break;
    const e = obj(entry);
    if (!e || typeof e.id !== 'string' || !/^\d{1,25}$/.test(e.id)) continue;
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

/** One item of X's notifications page. Plain text only; `postId` is a checked status id or null. */
export type XNotification = {
  id: string;
  kind: XNotificationKind;
  text: string;
  actors: { name: string; handle: string; avatar: string | null }[];
  time: string | null;
  postId: string | null;
  url: string;
};

export type XNotificationsState = { supported: boolean; status: XStatus; items: XNotification[] };

/** The same bounds and checks as the desktop's parseXNotifications; never throws. */
export function readXNotifications(raw: unknown): XNotification[] {
  if (!Array.isArray(raw)) return [];
  const out: XNotification[] = [];
  const seen = new Set<string>();
  for (const entry of raw) {
    if (out.length >= MAX_NOTIFICATIONS) break;
    const e = obj(entry);
    if (!e || typeof e.id !== 'string' || !/^[\w-]{1,64}$/.test(e.id) || seen.has(e.id)) continue;
    seen.add(e.id);
    const actors: XNotification['actors'] = [];
    if (Array.isArray(e.actors)) {
      for (const a of e.actors) {
        if (actors.length >= MAX_ACTORS) break;
        const o = obj(a);
        if (!o) continue;
        actors.push({ name: str(o.name, 100), handle: str(o.handle, 51).replace(/^@/, '').slice(0, 50), avatar: httpsUrl(o.avatar) });
      }
    }
    const time = typeof e.time === 'string' && e.time.length <= MAX_TIME && Number.isFinite(Date.parse(e.time)) ? e.time : null;
    const postId = typeof e.postId === 'string' && /^\d{1,25}$/.test(e.postId) ? e.postId : null;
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

/** The unread badge: a finite number, floored into 0..999; anything else is 0. */
function readUnread(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) ? Math.min(MAX_UNREAD, Math.max(0, Math.floor(v))) : 0;
}

function readStatus(v: unknown): XStatus | null {
  return typeof v === 'string' && (STATUSES as readonly string[]).includes(v) ? (v as XStatus) : null;
}

/** What the desktop app's formatPairing makes: the local port and a 256-bit token in lowercase hex. */
const PAIRING_CODE = /^purrlor-pair:\d{1,5}:[0-9a-f]{64}$/;

/** Checks the reply to `xGetPairing`; null when it isn't an object. Unknown values fall back safely. */
export function readXPairing(raw: unknown): XPairing | null {
  const d = obj(raw);
  if (!d) return null;
  const code = typeof d.code === 'string' && PAIRING_CODE.test(d.code) ? d.code : null;
  return {
    source: d.source === 'extension' ? 'extension' : 'window',
    code,
    connected: d.connected === true,
    portBusy: d.portBusy === true,
  };
}

/** The last posts and status seen this session. In memory only, never in localStorage. */
let cache: { status: XStatus; posts: XPost[]; unread: number } | null = null;

export function clearXCache(): void {
  cache = null;
}

export function useXTimeline(enabled: boolean): {
  status: XStatus;
  posts: XPost[];
  unread: number;
  refresh(): void;
  openAction(kind: XActionKind, id?: string, text?: string): void;
  openLogin(): void;
} {
  const bridge = desktopBridge();
  const active = bridge !== null && enabled;
  const [seen, setSeen] = useState<{ status: XStatus; posts: XPost[]; unread: number }>(
    () => cache ?? { status: 'loading', posts: [], unread: 0 }
  );

  useEffect(() => {
    if (!bridge || !enabled) return;
    let live = true;
    const apply = (status: unknown, posts: unknown, unread: unknown) => {
      if (!live) return;
      const next = { status: readStatus(status) ?? 'unreadable', posts: readXPosts(posts), unread: readUnread(unread) };
      cache = next;
      setSeen(next);
    };
    const off = bridge.on('xPosts', (data) => {
      const d = obj(data);
      if (d) apply(d.status, d.posts, d.unread);
    });
    bridge.request('xStart').catch(() => undefined);
    bridge
      .request<unknown>('xGetState')
      .then((data) => {
        const d = obj(data);
        if (d) apply(d.status, d.posts, d.unread);
      })
      .catch(() => undefined);
    return () => {
      live = false;
      off();
      bridge.request('xStop').catch(() => undefined);
    };
  }, [bridge, enabled]);

  const refresh = useCallback(() => {
    if (active) bridge.request('xRefresh').catch(() => undefined);
  }, [active, bridge]);
  const openAction = useCallback(
    (kind: XActionKind, id?: string, text?: string) => {
      if (active) bridge.request('xOpenAction', { kind, id: id ?? null, ...(typeof text === 'string' ? { text } : {}) }).catch(() => undefined);
    },
    [active, bridge]
  );
  const openLogin = useCallback(() => {
    if (active) bridge.request('xOpenLogin').catch(() => undefined);
  }, [active, bridge]);

  if (!active) return { status: 'off', posts: [], unread: 0, refresh, openAction, openLogin };
  return { status: seen.status, posts: seen.posts, unread: seen.unread, refresh, openAction, openLogin };
}

function readNotificationsState(raw: unknown): XNotificationsState | null {
  const d = obj(raw);
  if (!d) return null;
  return { supported: d.supported === true, status: readStatus(d.status) ?? 'unreadable', items: readXNotifications(d.items) };
}

/**
 * X's notifications, read by the desktop app through the Chrome extension's second tab. It runs only
 * while `enabled` (the view is showing), so leaving the view stops that tab. In a browser, or on the
 * built-in window source, `supported` is false.
 */
export function useXNotifications(enabled: boolean): {
  supported: boolean;
  status: XStatus;
  items: XNotification[];
  refresh(): void;
  openItem(item: XNotification): void;
} {
  const bridge = desktopBridge();
  const active = bridge !== null && enabled;
  const [seen, setSeen] = useState<XNotificationsState>({ supported: true, status: 'loading', items: [] });

  useEffect(() => {
    if (!bridge || !enabled) return;
    let live = true;
    // The timeline's own status, to tell "the desktop cleared the state on a restart" from "the timeline is off".
    let timelineOff = false;
    // One restart per run of `off` events, so a persistent `off` can never loop.
    let restarted = false;
    const start = () => bridge.request('xStartNotifications').catch(() => undefined);
    const apply = (raw: unknown) => {
      if (!live) return;
      const next = readNotificationsState(raw);
      if (!next) return;
      setSeen(next);
      if (next.status !== 'off') {
        restarted = false;
      } else if (next.supported && !timelineOff && !restarted) {
        restarted = true;
        start();
      }
    };
    const offNotes = bridge.on('xNotifications', apply);
    const offPosts = bridge.on('xPosts', (data) => {
      const d = obj(data);
      if (d) timelineOff = readStatus(d.status) === 'off';
    });
    start();
    // Through `apply` like an event: a reply of `off` (the desktop dropped a start that came before
    // the timeline's own) restarts once, the same as an `off` event.
    bridge
      .request<unknown>('xGetNotifications')
      .then(apply)
      .catch(() => undefined);
    bridge
      .request<unknown>('xGetState')
      .then((raw) => {
        const d = obj(raw);
        if (live && d) timelineOff = readStatus(d.status) === 'off';
      })
      .catch(() => undefined);
    return () => {
      live = false;
      offNotes();
      offPosts();
      bridge.request('xStopNotifications').catch(() => undefined);
    };
  }, [bridge, enabled]);

  const refresh = useCallback(() => {
    if (active) bridge.request('xRefresh').catch(() => undefined);
  }, [active, bridge]);
  const openItem = useCallback(
    (item: XNotification) => {
      if (!active) return;
      const open = item.postId !== null && /^\d{1,25}$/.test(item.postId);
      bridge.request('xOpenAction', open ? { kind: 'open', id: item.postId } : { kind: 'notifications', id: null }).catch(() => undefined);
    },
    [active, bridge]
  );

  if (!bridge) return { supported: false, status: 'off', items: [], refresh, openItem };
  if (!enabled) return { supported: seen.supported, status: 'off', items: [], refresh, openItem };
  return { supported: seen.supported, status: seen.status, items: seen.items, refresh, openItem };
}

/** The desktop puts at most this many code points of text into X's draft (its X_DRAFT_MAX). */
const X_DRAFT_MAX = 1000;

/**
 * Ask the desktop app to open an X compose draft with this text. True only when it opened one.
 * Only the 1000 code points the draft can take are sent, so a long text never runs into the
 * bridge's own size limit.
 */
export async function openXDraft(text: string): Promise<boolean> {
  const bridge = desktopBridge();
  if (!bridge) return false;
  const draft = Array.from(text).slice(0, X_DRAFT_MAX).join('');
  try {
    const res = await bridge.request<{ opened?: boolean } | null>('xOpenAction', { kind: 'compose', id: null, text: draft });
    return res?.opened === true;
  } catch {
    return false;
  }
}

/**
 * Whether the desktop app's "X timeline" setting is on: null until the app has answered, false in a
 * browser. Callers show the X tab only when it is true, and forget an X selection only when false.
 */
export function useXEnabled(): boolean | null {
  const bridge = desktopBridge();
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    if (!bridge) return;
    let live = true;
    bridge
      .request<DesktopInfo>('getInfo')
      .then((info) => {
        if (live) setOn(info.settings.xTimeline === true);
      })
      .catch(() => undefined);
    const off = bridge.on('settings', (data) => setOn((data as DesktopSettings | null)?.xTimeline === true));
    return () => {
      live = false;
      off();
    };
  }, [bridge]);
  return bridge ? on : false;
}

/**
 * Where the timeline comes from, asked of the app once: null while the answer is out (and in a
 * browser). A failed read or a reply that isn't an object counts as the built-in window, the only
 * source of a desktop app too old to answer, so the signed-out notice is not hidden for good.
 */
export function useXSource(): XSource | null {
  const bridge = desktopBridge();
  const [source, setSource] = useState<XSource | null>(null);
  useEffect(() => {
    if (!bridge) return;
    let live = true;
    bridge
      .request<unknown>('xGetPairing')
      .then(
        (raw) => readXPairing(raw)?.source ?? 'window',
        () => 'window' as const
      )
      .then((next) => {
        if (live) setSource(next);
      });
    return () => {
      live = false;
    };
  }, [bridge]);
  return bridge ? source : null;
}
