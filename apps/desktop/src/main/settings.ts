import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { EXT_DEFAULT_PORT } from '../shared/xExtension';

export type Bounds = { x: number; y: number; width: number; height: number };

export type Settings = {
  serverUrl: string | null;
  bounds: Bounds | null;
  maximized: boolean;
  /** Start in the tray when you sign in to the computer. The bridge calls it startWithWindows. */
  startOnLogin: boolean;
  /** The close button hides Purrlor in the tray (true) or quits it. */
  closeToTray: boolean;
  autoUpdate: boolean;
  trayHintShown: boolean;
  /** Came from the 1.x app, whose sign-ins stayed in WebView2: say so once. */
  migrationNoticePending: boolean;
  /** Show the user's own X timeline in the feed (off until they turn it on). */
  xTimeline: boolean;
  /** Where the X timeline is read: the Chrome extension, or Purrlor's own X window. */
  xSource: 'extension' | 'window';
  /** The extension's pairing secret; made the first time the local server starts. */
  xExtensionToken: string;
  /** The local server's port (moves up from EXT_DEFAULT_PORT when that one is taken). */
  xExtensionPort: number;
  /** The extension's chrome-extension:// origin, pinned on its first good request. */
  xExtensionOrigin: string | null;
};

export const defaults: Settings = {
  serverUrl: null,
  bounds: null,
  maximized: false,
  startOnLogin: false,
  closeToTray: true,
  autoUpdate: true,
  trayHintShown: false,
  migrationNoticePending: false,
  xTimeline: false,
  xSource: 'extension',
  xExtensionToken: '',
  xExtensionPort: EXT_DEFAULT_PORT,
  xExtensionOrigin: null,
};

const bool = (v: unknown, fallback: boolean) => (typeof v === 'boolean' ? v : fallback);
const TOKEN_RE = /^[0-9a-f]{64}$/;
const ORIGIN_RE = /^chrome-extension:\/\/[a-p]{32}$/;
const port = (v: unknown) => (typeof v === 'number' && Number.isInteger(v) && v >= 1024 && v <= 65535 ? v : EXT_DEFAULT_PORT);

function bounds(v: unknown): Bounds | null {
  if (!v || typeof v !== 'object') return null;
  const o = v as Record<string, unknown>;
  // The 1.x app wrote .NET's Rectangle: X, Y, Width, Height.
  const pick = (a: string, b: string) => (typeof o[a] === 'number' ? o[a] : o[b]) as unknown;
  const [x, y, width, height] = [pick('x', 'X'), pick('y', 'Y'), pick('width', 'Width'), pick('height', 'Height')];
  if (![x, y, width, height].every((n) => typeof n === 'number' && Number.isFinite(n))) return null;
  return { x: x as number, y: y as number, width: width as number, height: height as number };
}

/**
 * Reads settings.json. A file from the 1.x app (PascalCase: ServerUrl, StartWithWindows…) reads
 * the same, and marks that its sign-ins need doing again.
 */
export function parseSettings(text: string | null): Settings {
  if (!text) return { ...defaults };
  let raw: Record<string, unknown>;
  try {
    const parsed: unknown = JSON.parse(text);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return { ...defaults };
    raw = parsed as Record<string, unknown>;
  } catch {
    return { ...defaults };
  }
  const legacy = !('version' in raw) && ('ServerUrl' in raw || 'CloseToTray' in raw || 'StartWithWindows' in raw);
  const get = (camel: string, pascal: string) => (camel in raw ? raw[camel] : raw[pascal]);
  const server = get('serverUrl', 'ServerUrl');
  const xTimeline = bool(get('xTimeline', 'XTimeline'), defaults.xTimeline);
  // Anyone who turned the timeline on before the extension existed keeps the window they had.
  const xSource = raw.xSource === 'extension' || raw.xSource === 'window' ? raw.xSource : xTimeline ? 'window' : 'extension';
  return {
    serverUrl: typeof server === 'string' && server ? server : null,
    bounds: bounds(get('bounds', 'Bounds')),
    maximized: bool(get('maximized', 'Maximized'), defaults.maximized),
    startOnLogin: bool(get('startOnLogin', 'StartWithWindows'), defaults.startOnLogin),
    closeToTray: bool(get('closeToTray', 'CloseToTray'), defaults.closeToTray),
    autoUpdate: bool(get('autoUpdate', 'AutoUpdate'), defaults.autoUpdate),
    trayHintShown: bool(get('trayHintShown', 'TrayHintShown'), defaults.trayHintShown),
    migrationNoticePending: legacy ? true : bool(raw.migrationNoticePending, false),
    xTimeline,
    xSource,
    xExtensionToken: typeof raw.xExtensionToken === 'string' && TOKEN_RE.test(raw.xExtensionToken) ? raw.xExtensionToken : defaults.xExtensionToken,
    xExtensionPort: port(raw.xExtensionPort),
    xExtensionOrigin: typeof raw.xExtensionOrigin === 'string' && ORIGIN_RE.test(raw.xExtensionOrigin) ? raw.xExtensionOrigin : null,
  };
}

export class SettingsStore {
  private value: Settings;

  constructor(private readonly file: string) {
    let text: string | null = null;
    try {
      if (existsSync(file)) text = readFileSync(file, 'utf8');
    } catch {
      text = null;
    }
    this.value = parseSettings(text);
  }

  get(): Readonly<Settings> {
    return this.value;
  }

  update(change: Partial<Settings>): Readonly<Settings> {
    this.value = { ...this.value, ...change };
    this.save();
    return this.value;
  }

  save(): void {
    try {
      mkdirSync(dirname(this.file), { recursive: true });
      // Written beside and renamed over, so a crash mid-write can't leave half a file. Owner-only
      // (0600): it holds the extension's pairing token. The chmod covers a temp file left by a crash.
      const temp = `${this.file}.tmp`;
      writeFileSync(temp, JSON.stringify({ version: 2, ...this.value }, null, 2), { mode: 0o600 });
      chmodSync(temp, 0o600);
      renameSync(temp, this.file);
    } catch {
      // A read-only profile: settings just don't stick.
    }
  }
}
