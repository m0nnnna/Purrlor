/**
 * The user's own X timeline, read from a hidden x.com page in its own session (persist:x).
 *
 * The reader page (preload-x.js) only reads the DOM and sends `x:read`; signing in, liking,
 * replying and posting happen in visible x.com windows the user drives themselves, with no script
 * of ours in them. Everything Electron-specific comes in through `deps`, so app.ts does the wiring
 * and this stays testable.
 *
 * The other source is the Chrome extension (`deps.source() === 'extension'`): it reads x.com in the
 * user's own browser and sends the same reads through `receiveExtension`; commands go back to it
 * through `deps.extension.send`, and nothing here opens a window or touches persist:x's cookies.
 */
import {
  actionUrl,
  intentDone,
  isXUrl,
  parseXNotifications,
  parseXPosts,
  X_PARTITION,
  type XActionKind,
  type XNotification,
  type XPost,
  type XStatus,
} from '../shared/x';
import type { ExtCommand } from '../shared/xExtension';

export const X_HOME = 'https://x.com/home';
export const X_LOGIN = 'https://x.com/i/flow/login';
const REFRESH_MS = 5 * 60_000;
/** X's page can look unreadable until its single-page app has rendered. */
const UNREADABLE_GRACE_MS = 12_000;
const MAX_POSTS = 50;
/** How often the extension's online state is looked at again. */
const ONLINE_CHECK_MS = 10_000;
const LOGIN_SIZE = { width: 480, height: 720 };
const ACTION_SIZE = { width: 520, height: 700 };
/** How long an intent window stays after the action before it closes itself. */
const ACTION_CLOSE_DELAY_MS = 1200;

/** The hidden reader page. `sender` is compared with the IPC sender to accept only its messages. */
export type ReaderHandle = {
  readonly sender: unknown;
  load(url: string): void;
  destroy(): void;
  onFinishLoad(cb: () => void): void;
  /** Every main-frame navigation the reader's page completed. */
  onNavigated(cb: (url: string) => void): void;
  /** A main-frame load that failed, with Chromium's error code (-3 is ERR_ABORTED). */
  onFailed(cb: (code: number) => void): void;
};

/** A visible x.com window (login or an action). */
export type WindowHandle = {
  close(): void;
  focus(): void;
  onClosed(cb: () => void): void;
  /** Every navigation, including in-page ones (X's app moves with pushState). */
  onNavigate(cb: (url: string) => void): void;
};

/** The parts of Electron's Session this uses. */
export type XSession = {
  clearStorageData(): Promise<void>;
  clearCache(): Promise<void>;
  cookies: { get(filter: { domain?: string; name?: string }): Promise<{ name: string }[]> };
};

/** `unread` is X's notification badge, 0 to 999; 0 when off or unknown. */
export type XState = { status: XStatus; posts: XPost[]; unread: number };

export type XNotificationsState = { supported: boolean; status: XStatus; items: XNotification[] };

const MAX_UNREAD = 999;

/** The badge count from a timeline read: a finite number, floored and clamped; anything else is 0. */
function clampUnread(v: unknown): number {
  return typeof v === 'number' && Number.isFinite(v) ? Math.min(MAX_UNREAD, Math.max(0, Math.floor(v))) : 0;
}

export type XTimelineDeps = {
  session: (partition: string) => XSession;
  createReader: () => ReaderHandle;
  createWindow: (url: string, size: { width: number; height: number }) => WindowHandle;
  onChange: (state: XState) => void;
  onNotifications: (state: XNotificationsState) => void;
  /** Which source reads the timeline; read live on every call, so restart() picks up a change. */
  source: () => 'window' | 'extension';
  extension: {
    online(): boolean;
    /** False when the command could not be queued (the extension is offline). */
    send(cmd: ExtCommand): boolean;
    openExternal(url: string): void;
  };
};

export class XTimeline {
  private reader: ReaderHandle | null = null;
  private refreshTimer: ReturnType<typeof setInterval> | null = null;
  private graceTimer: ReturnType<typeof setTimeout> | null = null;
  private finishedAt: number | null = null;
  private lastRead: XStatus | null = null;
  private login: WindowHandle | null = null;
  private action: WindowHandle | null = null;
  /** Whether `action` opened on a compose page or a draft, which another action never closes. */
  private actionIsDraft = false;
  /** Compose and draft windows another action opened beside; closed only by disable() and dispose(). */
  private drafts = new Set<WindowHandle>();
  private status: XStatus = 'off';
  private posts: XPost[] = [];
  /** This page load's posts, in order of first appearance across its reads. */
  private loadPosts: XPost[] = [];
  /** The posts shown when this page load began; they follow this load's posts. */
  private earlier: XPost[] = [];
  /** Bumped by disable(), so an enable() that was waiting on a lookup opens nothing afterwards. */
  private generation = 0;
  private disabling: Promise<void> | null = null;
  /** Non-zero while started with the extension as source; a new value for each start. */
  private extRun = 0;
  private extRuns = 0;
  private onlineTimer: ReturnType<typeof setInterval> | null = null;
  /** A read came from the extension since the last online check, so it is there whatever online() says. */
  private readSinceCheck = false;
  /** online() at the last check, to re-send `start` when the extension comes back. */
  private wasOnline = false;
  private unread = 0;
  /** The notifications page is being read by the extension (only ever true while extRun is non-zero). */
  private notifStarted = false;
  private notifStatus: XStatus = 'off';
  private notifItems: XNotification[] = [];
  /** `supported` as last reported through onNotifications, so a change of source alone is reported. */
  private notifSupported: boolean;
  /**
   * The notifications view asked for them and has not stopped them: a start that came before the
   * timeline started (the view's effect can run before the timeline's) is sent once it starts.
   */
  private notifWanted = false;
  /** The notifications read's own grace: when it began, the last read since, and its timer. */
  private notifGraceFrom: number | null = null;
  private notifLastRead: XStatus | null = null;
  private notifGraceTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(private readonly deps: XTimelineDeps) {
    this.notifSupported = deps.source() === 'extension';
  }

  state(): XState {
    return { status: this.status, posts: this.posts, unread: this.unread };
  }

  notificationsState(): XNotificationsState {
    return { supported: this.deps.source() === 'extension', status: this.notifStatus, items: this.notifItems };
  }

  /**
   * Asks the extension to read the notifications page; only while the timeline runs on the extension.
   * Called before the timeline has started, it is remembered and sent when the timeline starts.
   */
  startNotifications(): void {
    this.notifWanted = true;
    this.beginNotifications();
  }

  private beginNotifications(): void {
    if (this.deps.source() !== 'extension' || !this.extRun || this.notifStarted) return;
    this.notifStarted = true;
    // Dropped by the queue while offline; checkOnline() and extensionHello() send it again.
    this.deps.extension.send({ type: 'startNotifications' });
    this.startNotifGrace();
    this.setNotifications(this.deps.extension.online() ? 'loading' : 'extensionOffline', this.notifItems);
  }

  /**
   * X's notifications page, like its home, can look unreadable until it has rendered: for 12 s an
   * unreadable read shows as loading, and with no ok read by then it reports unreadable.
   */
  private startNotifGrace(): void {
    this.clearNotifGrace();
    this.notifGraceFrom = Date.now();
    this.notifLastRead = null;
    const run = this.extRun;
    this.notifGraceTimer = setTimeout(() => {
      this.notifGraceTimer = null;
      if (!this.notifStarted || this.extRun !== run || this.notifStatus === 'extensionOffline') return;
      if (this.notifLastRead === null || this.notifLastRead === 'unreadable') this.setNotifications('unreadable', this.notifItems);
    }, UNREADABLE_GRACE_MS);
  }

  private clearNotifGrace(): void {
    if (this.notifGraceTimer) clearTimeout(this.notifGraceTimer);
    this.notifGraceTimer = null;
  }

  /** Stops reading them but keeps the last items. */
  stopNotifications(): void {
    this.notifWanted = false;
    if (!this.notifStarted) return;
    this.notifStarted = false;
    this.clearNotifGrace();
    this.deps.extension.send({ type: 'stopNotifications' });
    this.setNotifications('off', this.notifItems);
  }

  /** Started in either mode. */
  private get started(): boolean {
    return this.reader !== null || this.extRun !== 0;
  }

  start(): void {
    if (this.started) return;
    if (this.deps.source() === 'extension') {
      this.startExtension();
      return;
    }
    const reader = this.deps.createReader();
    this.reader = reader;
    reader.onFinishLoad(() => {
      if (this.reader !== reader) return;
      this.finishedAt = Date.now();
      this.startGrace();
    });
    reader.onFailed((code) => {
      if (this.reader !== reader || code === -3) return;
      this.clearGrace();
      this.lastRead = 'unreadable';
      this.set('unreadable', this.posts);
    });
    reader.onNavigated((url) => {
      if (this.reader !== reader || isXUrl(url)) return;
      this.lastRead = 'unreadable';
      this.set('unreadable', this.posts);
    });
    this.refreshTimer = setInterval(() => this.refresh(), REFRESH_MS);
    this.set('loading', this.posts);
    this.load();
  }

  private startExtension(): void {
    this.extRun = ++this.extRuns;
    this.readSinceCheck = false;
    // Dropped by the queue while offline; checkOnline() and extensionHello() send it again.
    this.deps.extension.send({ type: 'start' });
    this.onlineTimer = setInterval(() => this.checkOnline(), ONLINE_CHECK_MS);
    // Its own re-reads don't reload the page, and X adds no new posts to a loaded home page.
    this.refreshTimer = setInterval(() => this.refresh(), REFRESH_MS);
    this.beginLoad();
    // The extension's reads have no page-finished event, so the grace runs from start().
    this.finishedAt = Date.now();
    this.wasOnline = this.deps.extension.online();
    this.set(this.wasOnline ? 'loading' : 'extensionOffline', this.posts);
    if (this.notifWanted) this.beginNotifications();
  }

  /**
   * The extension said hello (its worker started, perhaps with Chrome restarting inside the online
   * window): it reads only after a `start`, so send one again while started on it.
   */
  extensionHello(): void {
    if (!this.extRun) return;
    this.deps.extension.send({ type: 'start' });
    this.resendNotifications();
  }

  /**
   * After the extension came back: startNotifications again while they are started, otherwise a
   * stopNotifications, so a worker that missed the stop cannot keep a hidden notifications tab reading.
   */
  private resendNotifications(): void {
    this.deps.extension.send({ type: this.notifStarted ? 'startNotifications' : 'stopNotifications' });
  }

  /** Every 10 s: an extension that stopped polling (and sent no read since) is shown as offline. */
  private checkOnline(): void {
    if (!this.extRun) return;
    const fresh = this.readSinceCheck;
    this.readSinceCheck = false;
    const online = this.deps.extension.online();
    const cameBack = online && !this.wasOnline;
    this.wasOnline = online;
    if (cameBack) {
      this.deps.extension.send({ type: 'start' });
      this.resendNotifications();
    }
    if (online) {
      if (this.status === 'extensionOffline') {
        this.lastRead = null;
        this.finishedAt = Date.now();
        this.startGrace();
        this.set('loading', this.posts);
      }
      // Replaced by the next notifications read.
      if (this.notifStarted && this.notifStatus === 'extensionOffline') {
        this.startNotifGrace();
        this.setNotifications('loading', this.notifItems);
      }
    } else if (!fresh) {
      this.set('extensionOffline', this.posts);
      if (this.notifStarted) this.setNotifications('extensionOffline', this.notifItems);
    }
  }

  /** Stops, then starts again if it was started, so a change of source takes effect. */
  restart(): void {
    const was = this.started;
    const wanted = this.notifWanted;
    this.stop();
    this.notifWanted = wanted;
    if (was) this.start();
  }

  stop(): void {
    if (this.refreshTimer) clearInterval(this.refreshTimer);
    this.refreshTimer = null;
    if (this.onlineTimer) clearInterval(this.onlineTimer);
    this.onlineTimer = null;
    this.clearGrace();
    if (this.extRun) {
      this.extRun = 0;
      this.deps.extension.send({ type: 'stop' });
      if (this.notifStarted) this.deps.extension.send({ type: 'stopNotifications' });
    }
    this.notifStarted = false;
    this.notifWanted = false;
    this.clearNotifGrace();
    this.setNotifications('off', []);
    const reader = this.reader;
    this.reader = null;
    this.finishedAt = null;
    this.lastRead = null;
    reader?.destroy();
  }

  refresh(): void {
    if (this.reader) this.load();
    else if (this.extRun) {
      this.beginLoad();
      this.finishedAt = Date.now();
      this.deps.extension.send({ type: 'refresh' });
      // The refresh reloads the notifications tab too.
      if (this.notifStarted) this.startNotifGrace();
    }
  }

  /** A message on `x:read`: accepted only from the reader's own page, and only while that page is on X. */
  receive(sender: unknown, frameUrl: string | undefined, payload: unknown): void {
    if (!this.reader || sender !== this.reader.sender || !frameUrl || !isXUrl(frameUrl)) return;
    this.applyRead(payload);
  }

  /** A read from the extension (already authenticated by the local server): only while started on it. */
  receiveExtension(payload: unknown): void {
    if (!this.extRun) return;
    const kind = payload !== null && typeof payload === 'object' ? (payload as Record<string, unknown>).kind : undefined;
    if (kind === 'notifications') {
      if (this.applyNotifications(payload as Record<string, unknown>)) this.readSinceCheck = true;
    } else if (kind === undefined && this.applyRead(payload)) this.readSinceCheck = true;
  }

  /** A notifications read: only while they are started; false when it was not a valid one. */
  private applyNotifications(p: Record<string, unknown>): boolean {
    if (!this.notifStarted) return false;
    const items = p.status === 'ok' ? parseXNotifications(p.items) : [];
    if (items.length > 0) {
      this.notifLastRead = 'ok';
      // After a reload X first draws a cached, older list: a read whose newest item is older than the
      // newest one already shown is that stale draw, so keep what we have.
      const newest = (list: readonly { time: string | null }[]) =>
        Math.max(...list.map((i) => (i.time ? Date.parse(i.time) : NaN)).filter(Number.isFinite), -Infinity);
      const [incoming, held] = [newest(items), newest(this.notifItems)];
      const stale = Number.isFinite(incoming) && Number.isFinite(held) && incoming < held;
      this.setNotifications('ok', stale ? this.notifItems : items);
    } else if (p.status === 'signedOut') {
      this.notifLastRead = 'signedOut';
      this.setNotifications('signedOut', this.notifItems);
    } else if (p.status === 'ok' || p.status === 'unreadable') {
      // An ok with no valid entries is an unreadable read.
      this.notifLastRead = 'unreadable';
      const settled = this.notifGraceFrom !== null && Date.now() - this.notifGraceFrom >= UNREADABLE_GRACE_MS;
      this.setNotifications(settled ? 'unreadable' : 'loading', this.notifItems);
    } else return false;
    return true;
  }

  /** A `{status, posts}` read from either source; false when it was not one. */
  private applyRead(payload: unknown): boolean {
    const p = payload !== null && typeof payload === 'object' ? (payload as Record<string, unknown>) : null;
    if (!p) return false;
    const status = p.status;
    if (status === 'ok') {
      this.lastRead = 'ok';
      this.loadPosts = merge(this.loadPosts, parseXPosts(p.posts));
      this.set('ok', shown(this.loadPosts, this.earlier), clampUnread(p.notificationCount));
    } else if (status === 'signedOut') {
      this.lastRead = 'signedOut';
      this.set('signedOut', this.posts);
    } else if (status === 'unreadable') {
      this.lastRead = 'unreadable';
      const settled = this.finishedAt !== null && Date.now() - this.finishedAt >= UNREADABLE_GRACE_MS;
      this.set(settled ? 'unreadable' : 'loading', this.posts);
    } else return false;
    return true;
  }

  /** Turning the timeline on: asks the user to sign in to X unless the partition already has. */
  async enable(): Promise<void> {
    // The extension uses the browser's own X sign-in.
    if (this.deps.source() === 'extension') return;
    // A disable() still clearing the partition would otherwise show the old sign-in.
    while (this.disabling) await this.disabling;
    const generation = this.generation;
    const signedIn = await this.signedIn();
    if (generation !== this.generation) return;
    if (!signedIn) this.openLoginFlow();
  }

  async signedIn(): Promise<boolean> {
    const cookies = await this.deps.session(X_PARTITION).cookies.get({ domain: '.x.com', name: 'auth_token' });
    return cookies.some((c) => c.name === 'auth_token');
  }

  /**
   * "Open X": the sign-in flow when the partition isn't signed in (closing itself once X reaches
   * /home), otherwise X's home in a normal window the user closes, as after an action.
   */
  async openLogin(): Promise<void> {
    if (this.deps.source() === 'extension') {
      this.openViaExtension(X_HOME, 'open');
      return;
    }
    if (this.login) {
      this.login.focus();
      return;
    }
    const generation = this.generation;
    const signedIn = await this.signedIn();
    if (generation !== this.generation || this.login) return;
    if (signedIn) this.openHome();
    else this.openLoginFlow();
  }

  private openHome(): void {
    const win = this.deps.createWindow(X_HOME, LOGIN_SIZE);
    this.login = win;
    win.onClosed(() => {
      if (this.login !== win) return;
      this.login = null;
      this.refresh();
    });
  }

  private openLoginFlow(): void {
    if (this.login) {
      this.login.focus();
      return;
    }
    const win = this.deps.createWindow(X_LOGIN, LOGIN_SIZE);
    this.login = win;
    win.onNavigate((url) => {
      if (isHome(url)) win.close();
    });
    win.onClosed(() => {
      if (this.login !== win) return;
      this.login = null;
      this.refresh();
    });
  }

  openAction(kind: XActionKind, id?: string | null, text?: string): boolean {
    const url = actionUrl(kind, id ?? undefined, text);
    if (!url) return false;
    if (this.deps.source() === 'extension') {
      this.openViaExtension(url, kind);
      return true;
    }
    const previous = this.action;
    this.action = null;
    // A compose window or draft the user may still be writing in is kept and the new one opens beside it.
    if (previous && this.actionIsDraft) this.drafts.add(previous);
    else previous?.close();
    const win = this.deps.createWindow(url, ACTION_SIZE);
    this.action = win;
    this.actionIsDraft = isDraftUrl(url);
    // An intent window closes itself shortly after the user's action takes it off the intent page.
    let closing = false;
    win.onNavigate((to) => {
      if (closing || !intentDone(url, to)) return;
      closing = true;
      setTimeout(() => win.close(), ACTION_CLOSE_DELAY_MS);
    });
    win.onClosed(() => {
      if (this.drafts.delete(win)) {
        this.refresh();
        return;
      }
      if (this.action !== win) return;
      this.action = null;
      this.refresh();
    });
    return true;
  }

  /** In the user's browser: a window the extension opens, or the default browser when it is offline. */
  private openViaExtension(url: string, kind: XActionKind): void {
    if (!this.deps.extension.send({ type: 'openWindow', url, kind })) this.deps.extension.openExternal(url);
  }

  /** Turning the timeline off: everything closes and X's session is wiped. */
  async disable(): Promise<void> {
    this.generation++;
    const wasExtension = this.extRun !== 0;
    this.stop();
    // Tell the extension even if it was never started here (it may still be reading from before).
    if (!wasExtension && this.deps.source() === 'extension') this.deps.extension.send({ type: 'stop' });
    this.closeWindows();
    this.set('off', [], 0);
    const s = this.deps.session(X_PARTITION);
    const clearing = Promise.all([s.clearStorageData(), s.clearCache()]).then(() => undefined);
    this.disabling = clearing;
    try {
      await clearing;
    } finally {
      if (this.disabling === clearing) this.disabling = null;
    }
  }

  dispose(): void {
    this.generation++;
    this.stop();
    this.closeWindows();
  }

  private closeWindows(): void {
    const login = this.login;
    const action = this.action;
    const drafts = [...this.drafts];
    this.login = null;
    this.action = null;
    this.drafts.clear();
    login?.close();
    action?.close();
    for (const d of drafts) d.close();
  }

  private load(): void {
    this.beginLoad();
    this.reader?.load(X_HOME);
  }

  /** A new page load, in either source: its reads merge afresh, ahead of the posts shown so far. */
  private beginLoad(): void {
    this.finishedAt = null;
    this.lastRead = null;
    this.loadPosts = [];
    this.earlier = this.posts;
    // A load that never finishes, or a page that never sends a read, must not stay 'loading'.
    this.startGrace();
  }

  /** After the grace period, a load with no read or only unreadable reads reports unreadable. */
  private startGrace(): void {
    const reader = this.reader;
    const run = this.extRun;
    this.clearGrace();
    if (!reader && !run) return;
    this.graceTimer = setTimeout(() => {
      this.graceTimer = null;
      if (this.reader !== reader || this.extRun !== run) return;
      // An offline extension stays 'extensionOffline'; the grace starts again when it comes back.
      if (run && this.status === 'extensionOffline') return;
      if (this.lastRead === null || this.lastRead === 'unreadable') {
        this.lastRead = 'unreadable';
        this.set('unreadable', this.posts);
      }
    }, UNREADABLE_GRACE_MS);
  }

  private clearGrace(): void {
    if (this.graceTimer) clearTimeout(this.graceTimer);
    this.graceTimer = null;
  }

  private set(status: XStatus, posts: XPost[], unread = this.unread): void {
    const changed = status !== this.status || unread !== this.unread || JSON.stringify(posts) !== JSON.stringify(this.posts);
    this.status = status;
    this.posts = posts;
    this.unread = unread;
    if (changed) this.deps.onChange(this.state());
  }

  private setNotifications(status: XStatus, items: XNotification[]): void {
    const supported = this.deps.source() === 'extension';
    const changed =
      status !== this.notifStatus || supported !== this.notifSupported || JSON.stringify(items) !== JSON.stringify(this.notifItems);
    this.notifStatus = status;
    this.notifItems = items;
    if (!changed) return;
    this.notifSupported = supported;
    this.deps.onNotifications(this.notificationsState());
  }
}

/**
 * One page load's reads, merged: X drops scrolled-away posts from the DOM, so each read overlaps
 * the last one further down. Posts keep the place they first appeared at (with the newest data),
 * and posts not seen before go after them.
 */
function merge(current: XPost[], incoming: XPost[]): XPost[] {
  const out = [...current];
  const index = new Map(out.map((p, i) => [p.id, i]));
  for (const p of incoming) {
    const i = index.get(p.id);
    if (i !== undefined) out[i] = p;
    else if (out.length < MAX_POSTS) {
      index.set(p.id, out.length);
      out.push(p);
    }
  }
  return out;
}

/** What is shown: this load's posts, then those of previous loads it didn't see, capped. */
function shown(load: XPost[], earlier: XPost[]): XPost[] {
  const ids = new Set(load.map((p) => p.id));
  return [...load, ...earlier.filter((p) => !ids.has(p.id))].slice(0, MAX_POSTS);
}

/** A compose page or a draft with text: never closed for another action. */
function isDraftUrl(url: string): boolean {
  const u = new URL(url);
  return u.pathname.startsWith('/compose/') || (u.pathname === '/intent/post' && u.searchParams.has('text'));
}

function isHome(url: string): boolean {
  return isXUrl(url) && new URL(url).pathname.startsWith('/home');
}
