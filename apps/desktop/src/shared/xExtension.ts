import { randomBytes, timingSafeEqual } from 'node:crypto';
import { isXUrl, type XActionKind } from './x';

export const EXT_DEFAULT_PORT = 47819;
export const EXT_ONLINE_MS = 60_000;
export const EXT_MAX_BODY = 1_000_000;
/** An openWindow (a Like, a Reply…) not picked up within this long is dropped rather than popped up late. */
export const EXT_OPEN_WINDOW_MAX_AGE_MS = 30_000;

const MAX_QUEUE = 20;
const PAIR_PREFIX = 'purrlor-pair:';
const TOKEN_RE = /^[0-9a-f]{64}$/;
const ORIGIN_RE = /^chrome-extension:\/\/[a-p]{32}$/;

export type ExtCommand =
  | { type: 'start' }
  | { type: 'stop' }
  | { type: 'refresh' }
  | { type: 'startNotifications' }
  | { type: 'stopNotifications' }
  | { type: 'openWindow'; url: string; kind: XActionKind };

export function makeToken(): string {
  return randomBytes(32).toString('hex');
}

export function formatPairing(port: number, token: string): string {
  return `${PAIR_PREFIX}${port}:${token}`;
}

export function parsePairing(text: string): { port: number; token: string } | null {
  const m = /^purrlor-pair:(\d{1,5}):([0-9a-f]{64})$/.exec(text.trim());
  if (!m) return null;
  const port = Number(m[1]);
  if (port < 1024 || port > 65535) return null;
  return { port, token: m[2] };
}

export type AuthInput = {
  authorization: string | undefined;
  host: string | undefined;
  origin: string | undefined;
  /** The request method; a GET may omit Origin once the extension is pinned (see authorize). */
  method?: string;
};

export function authorize(
  input: AuthInput,
  state: { token: string; port: number; pinnedOrigin: string | null },
): { ok: true; origin: string } | { ok: false; status: 401 | 403 } {
  if (input.host !== `127.0.0.1:${state.port}`) return { ok: false, status: 403 };
  if (!TOKEN_RE.test(state.token)) return { ok: false, status: 401 };
  const presented = input.authorization?.startsWith('Bearer ') ? input.authorization.slice(7) : '';
  if (!TOKEN_RE.test(presented)) return { ok: false, status: 401 };
  const given = Buffer.from(presented);
  const want = Buffer.from(state.token);
  if (given.length !== want.length || !timingSafeEqual(given, want)) return { ok: false, status: 401 };
  const origin = input.origin;
  // Chrome sends no Origin on the extension's own GET /v1/commands (it does on every POST, so the
  // hello pins the origin first). Without one, only a GET from the already pinned extension is let
  // through, and only with the right Host and token: a web page can't send that token without a
  // preflight, and the server answers every OPTIONS with 405.
  if (origin === undefined) {
    if (input.method === 'GET' && state.pinnedOrigin !== null) return { ok: true, origin: state.pinnedOrigin };
    return { ok: false, status: 403 };
  }
  if (!ORIGIN_RE.test(origin)) return { ok: false, status: 403 };
  if (state.pinnedOrigin !== null && origin !== state.pinnedOrigin) return { ok: false, status: 403 };
  return { ok: true, origin };
}

export class CommandQueue {
  /** Each command with the time it was pushed. */
  private cmds: { cmd: ExtCommand; at: number }[] = [];
  private lastPoll: number | null = null;
  private listener: (() => void) | null = null;

  /** A monotonic clock by default, so a wall-clock change can neither keep the extension online nor age commands. */
  constructor(private readonly now: () => number = () => performance.now()) {}

  markPoll(): void {
    this.lastPoll = this.now();
  }

  online(): boolean {
    return this.lastPoll !== null && this.now() - this.lastPoll <= EXT_ONLINE_MS;
  }

  push(cmd: ExtCommand): boolean {
    if (!this.online()) return false;
    if (cmd.type === 'openWindow' && !isXUrl(cmd.url)) return false;
    this.cmds.push({ cmd, at: this.now() });
    if (this.cmds.length > MAX_QUEUE) this.cmds.splice(0, this.cmds.length - MAX_QUEUE);
    this.listener?.();
    return true;
  }

  /** Drains the queue, dropping openWindow commands that waited more than 30 s. */
  take(): ExtCommand[] {
    const now = this.now();
    const out = this.cmds.filter((c) => c.cmd.type !== 'openWindow' || now - c.at <= EXT_OPEN_WINDOW_MAX_AGE_MS).map((c) => c.cmd);
    this.cmds = [];
    return out;
  }

  clear(): void {
    this.cmds = [];
  }

  /** Empties the queue and treats the extension as offline until it polls again (after a re-pair or a stop). */
  forget(): void {
    this.cmds = [];
    this.lastPoll = null;
  }

  onPush(cb: () => void): void {
    this.listener = cb;
  }
}
