/**
 * The user's own X timeline, read from a hidden x.com page in its own session (persist:x).
 *
 * The reader page (preload-x.js) only reads the DOM and sends `x:read`; signing in, liking,
 * replying and posting happen in visible x.com windows the user drives themselves, with no script
 * of ours in them. Everything Electron-specific comes in through `deps`, so app.ts does the wiring
 * and this stays testable.
 */
import { actionUrl, isXUrl, parseXPosts, X_PARTITION, type XActionKind, type XPost, type XStatus } from '../shared/x';

export const X_HOME = 'https://x.com/home';
export const X_LOGIN = 'https://x.com/i/flow/login';
const REFRESH_MS = 5 * 60_000;
/** X's page can look unreadable until its single-page app has rendered. */
const UNREADABLE_GRACE_MS = 12_000;
const MAX_POSTS = 50;
const LOGIN_SIZE = { width: 480, height: 720 };
const ACTION_SIZE = { width: 520, height: 700 };

/** The hidden reader page. `sender` is compared with the IPC sender to accept only its messages. */
export type ReaderHandle = {
  readonly sender: unknown;
  load(url: string): void;
  destroy(): void;
  onFinishLoad(cb: () => void): void;
  /** Every main-frame navigation the reader's page completed. */
  onNavigated(cb: (url: string) => void): void;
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

export type XState = { status: XStatus; posts: XPost[] };

export type XTimelineDeps = {
  session: (partition: string) => XSession;
  createReader: () => ReaderHandle;
  createWindow: (url: string, size: { width: number; height: number }) => WindowHandle;
  onChange: (state: XState) => void;
};

export class XTimeline {
  private reader: ReaderHandle | null = null;
  private refreshTimer: ReturnType<typeof setInterval> | null = null;
  private graceTimer: ReturnType<typeof setTimeout> | null = null;
  private finishedAt: number | null = null;
  private lastRead: XStatus | null = null;
  private login: WindowHandle | null = null;
  private action: WindowHandle | null = null;
  private status: XStatus = 'off';
  private posts: XPost[] = [];
  /** Bumped by disable(), so an enable() that was waiting on a lookup opens nothing afterwards. */
  private generation = 0;
  private disabling: Promise<void> | null = null;

  constructor(private readonly deps: XTimelineDeps) {}

  state(): XState {
    return { status: this.status, posts: this.posts };
  }

  start(): void {
    if (this.reader) return;
    const reader = this.deps.createReader();
    this.reader = reader;
    reader.onFinishLoad(() => {
      if (this.reader !== reader) return;
      this.finishedAt = Date.now();
      this.clearGrace();
      this.graceTimer = setTimeout(() => {
        this.graceTimer = null;
        if (this.reader === reader && this.lastRead === 'unreadable') this.set('unreadable', this.posts);
      }, UNREADABLE_GRACE_MS);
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

  stop(): void {
    if (this.refreshTimer) clearInterval(this.refreshTimer);
    this.refreshTimer = null;
    this.clearGrace();
    const reader = this.reader;
    this.reader = null;
    this.finishedAt = null;
    this.lastRead = null;
    reader?.destroy();
  }

  refresh(): void {
    if (this.reader) this.load();
  }

  /** A message on `x:read`: accepted only from the reader's own page, and only while that page is on X. */
  receive(sender: unknown, frameUrl: string | undefined, payload: unknown): void {
    if (!this.reader || sender !== this.reader.sender || !frameUrl || !isXUrl(frameUrl)) return;
    const p = payload !== null && typeof payload === 'object' ? (payload as Record<string, unknown>) : null;
    if (!p) return;
    const status = p.status;
    if (status === 'ok') {
      this.lastRead = 'ok';
      this.set('ok', merge(parseXPosts(p.posts), this.posts));
    } else if (status === 'signedOut') {
      this.lastRead = 'signedOut';
      this.set('signedOut', this.posts);
    } else if (status === 'unreadable') {
      this.lastRead = 'unreadable';
      const settled = this.finishedAt !== null && Date.now() - this.finishedAt >= UNREADABLE_GRACE_MS;
      this.set(settled ? 'unreadable' : 'loading', this.posts);
    }
  }

  /** Turning the timeline on: asks the user to sign in to X unless the partition already has. */
  async enable(): Promise<void> {
    // A disable() still clearing the partition would otherwise show the old sign-in.
    while (this.disabling) await this.disabling;
    const generation = this.generation;
    const signedIn = await this.signedIn();
    if (generation !== this.generation) return;
    if (!signedIn) this.openLogin();
  }

  async signedIn(): Promise<boolean> {
    const cookies = await this.deps.session(X_PARTITION).cookies.get({ domain: '.x.com', name: 'auth_token' });
    return cookies.some((c) => c.name === 'auth_token');
  }

  openLogin(): void {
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

  openAction(kind: XActionKind, id?: string | null): boolean {
    const url = actionUrl(kind, id ?? undefined);
    if (!url) return false;
    const previous = this.action;
    this.action = null;
    previous?.close();
    const win = this.deps.createWindow(url, ACTION_SIZE);
    this.action = win;
    win.onClosed(() => {
      if (this.action !== win) return;
      this.action = null;
      this.refresh();
    });
    return true;
  }

  /** Turning the timeline off: everything closes and X's session is wiped. */
  async disable(): Promise<void> {
    this.generation++;
    this.stop();
    this.closeWindows();
    this.set('off', []);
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
    this.login = null;
    this.action = null;
    login?.close();
    action?.close();
  }

  private load(): void {
    this.finishedAt = null;
    this.lastRead = null;
    this.clearGrace();
    this.reader?.load(X_HOME);
  }

  private clearGrace(): void {
    if (this.graceTimer) clearTimeout(this.graceTimer);
    this.graceTimer = null;
  }

  private set(status: XStatus, posts: XPost[]): void {
    const changed = status !== this.status || JSON.stringify(posts) !== JSON.stringify(this.posts);
    this.status = status;
    this.posts = posts;
    if (changed) this.deps.onChange(this.state());
  }
}

/** X drops posts from the DOM as it scrolls: the new read comes first, earlier posts follow. */
function merge(incoming: XPost[], previous: XPost[]): XPost[] {
  const seen = new Set<string>();
  const out: XPost[] = [];
  for (const p of [...incoming, ...previous]) {
    if (out.length >= MAX_POSTS) break;
    if (seen.has(p.id)) continue;
    seen.add(p.id);
    out.push(p);
  }
  return out;
}

function isHome(url: string): boolean {
  return isXUrl(url) && new URL(url).pathname.startsWith('/home');
}
