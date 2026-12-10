import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import {
  CONTENT_INTERVAL_MS,
  CONTENT_MAX_SCROLLS,
  CONTENT_WINDOW_MS,
  EXT_VERSION,
  intentDone,
  isNotificationsPath,
  isSignInPath,
  isAllowedXUrl,
  parsePairing,
  readCommands,
  RECHECK_MS,
} from '../src/lib';

const token = 'ab'.repeat(32);

describe('parsePairing', () => {
  it('accepts a valid code, with surrounding whitespace', () => {
    expect(parsePairing(`purrlor-pair:47819:${token}`)).toEqual({ port: 47819, token });
    expect(parsePairing(`  purrlor-pair:47819:${token}\n`)).toEqual({ port: 47819, token });
  });

  it('rejects the same malformed text as the desktop', () => {
    expect(parsePairing(`purrlor-pair:80:${token}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:70000:${token}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token.slice(1)}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token.toUpperCase()}`)).toBeNull();
    expect(parsePairing(`purrlor-pair:47819:${token}:x`)).toBeNull();
    expect(parsePairing(`47819:${token}`)).toBeNull();
  });
});

describe('isAllowedXUrl', () => {
  it('accepts X hosts over https', () => {
    expect(isAllowedXUrl('https://x.com/home')).toBe(true);
    expect(isAllowedXUrl('https://twitter.com/x')).toBe(true);
    expect(isAllowedXUrl('https://www.x.com/')).toBe(true);
  });

  it('rejects everything else', () => {
    for (const u of ['http://x.com/', 'https://x.com.evil.com/', 'https://evil.com/x.com', '//x.com', 'javascript:1', '']) {
      expect(isAllowedXUrl(u)).toBe(false);
    }
  });
});

describe('intentDone drafts', () => {
  it('never closes a compose draft', () => {
    expect(intentDone('https://x.com/intent/post?text=hi', 'https://x.com/home')).toBe(false);
    expect(intentDone('https://x.com/intent/post?in_reply_to=1', 'https://x.com/home')).toBe(true);
  });
});

describe('readCommands', () => {
  it('keeps a notifications openWindow', () => {
    const open = { type: 'openWindow', url: 'https://x.com/notifications', kind: 'notifications' };
    expect(readCommands([open])).toEqual([open]);
  });

  it('keeps well-formed commands', () => {
    const open = { type: 'openWindow', url: 'https://x.com/i/web/status/1', kind: 'like' };
    expect(readCommands([{ type: 'start' }, { type: 'stop' }, { type: 'refresh' }, open])).toEqual([
      { type: 'start' },
      { type: 'stop' },
      { type: 'refresh' },
      open,
    ]);
  });

  it('drops unknown, malformed and disallowed commands', () => {
    expect(
      readCommands([
        { type: 'nuke' },
        { type: 'openWindow', url: 'https://evil.com/', kind: 'like' },
        { type: 'openWindow', url: 'javascript:alert(1)', kind: 'open' },
        { type: 'openWindow', url: 'https://x.com/home', kind: 'explode' },
        { type: 'openWindow', url: 42, kind: 'open' },
        'start',
        null,
        [],
        { type: 'start' },
      ]),
    ).toEqual([{ type: 'start' }]);
  });

  it('keeps startNotifications and stopNotifications, without extra fields', () => {
    expect(readCommands([{ type: 'startNotifications', x: 1 }, { type: 'stopNotifications' }])).toEqual([
      { type: 'startNotifications' },
      { type: 'stopNotifications' },
    ]);
  });

  it('strips extra fields', () => {
    expect(readCommands([{ type: 'start', extra: 1 }])).toEqual([{ type: 'start' }]);
  });

  it('returns [] for non-array input', () => {
    for (const v of [null, undefined, {}, 'start', 1, { commands: [{ type: 'start' }] }]) {
      expect(readCommands(v)).toEqual([]);
    }
  });
});

describe('isNotificationsPath', () => {
  it('is /notifications and its sub-tabs only', () => {
    expect(isNotificationsPath('/notifications')).toBe(true);
    expect(isNotificationsPath('/notifications/mentions')).toBe(true);
    expect(isNotificationsPath('/notifications/verified')).toBe(true);
    for (const p of ['/notificationsfoo', '/home', '/i/bookmarks', '/alice/notifications', '/', '']) {
      expect(isNotificationsPath(p), p).toBe(false);
    }
  });
});

describe('isSignInPath', () => {
  it('is the login, signup, account and logout flows', () => {
    for (const p of ['/i/flow/login', '/i/flow/signup', '/login', '/account/access', '/logout']) expect(isSignInPath(p), p).toBe(true);
    for (const p of ['/notifications', '/home', '/loginx', '/i/bookmarks']) expect(isSignInPath(p), p).toBe(false);
  });
});

describe('constants', () => {
  it('match the plan', () => {
    expect(EXT_VERSION).toBe('0.1.0');
    expect(CONTENT_WINDOW_MS).toBe(15_000);
    expect(CONTENT_INTERVAL_MS).toBe(2_000);
    expect(CONTENT_MAX_SCROLLS).toBe(3);
    expect(RECHECK_MS).toBe(60_000);
  });
});

describe('manifest.json', () => {
  const manifest = JSON.parse(readFileSync(new URL('../manifest.json', import.meta.url), 'utf8'));

  it('asks for exactly the planned permissions and nothing more', () => {
    expect(manifest.manifest_version).toBe(3);
    expect(manifest.version).toBe(EXT_VERSION);
    expect(manifest.permissions).toEqual(['storage', 'alarms']);
    expect(manifest.host_permissions).toEqual(['https://x.com/*', 'https://twitter.com/*', 'http://127.0.0.1/*']);
    expect(manifest.optional_permissions).toBeUndefined();
    expect(manifest.optional_host_permissions).toBeUndefined();
    expect(manifest.externally_connectable).toBeUndefined();
    expect(manifest.web_accessible_resources).toBeUndefined();
    expect(manifest.content_security_policy).toBeUndefined();
  });

  it('runs one content script on X only', () => {
    expect(manifest.content_scripts).toEqual([
      { matches: ['https://x.com/*', 'https://twitter.com/*'], js: ['content.js'], run_at: 'document_idle' },
    ]);
  });

  it('has the planned worker and options page and no broad patterns', () => {
    expect(manifest.background).toEqual({ service_worker: 'worker.js', type: 'module' });
    expect(manifest.options_ui).toEqual({ page: 'options.html', open_in_tab: true });
    const text = JSON.stringify(manifest);
    for (const bad of ['<all_urls>', '*://*', 'webRequest', 'cookies', 'unsafe-eval', 'scripting', 'debugger']) {
      expect(text).not.toContain(bad);
    }
  });
});

describe('intentDone', () => {
  const start = 'https://x.com/intent/like?tweet_id=1';
  it('is true once an intent popup lands on another X page', () => {
    expect(intentDone(start, 'https://x.com/home')).toBe(true);
    expect(intentDone(start, 'https://x.com/someone/status/1')).toBe(true);
    expect(intentDone('https://x.com/intent/post?in_reply_to=1', 'https://x.com/i/web/status/1')).toBe(true);
  });
  it('is false while in the intent flow or signing in', () => {
    expect(intentDone(start, 'https://x.com/intent/like?tweet_id=1')).toBe(false);
    expect(intentDone(start, 'https://x.com/intent/like/success')).toBe(false);
    expect(intentDone(start, 'https://x.com/i/flow/login?redirect_after_login=x')).toBe(false);
    expect(intentDone(start, 'https://x.com/login')).toBe(false);
    expect(intentDone(start, 'https://x.com/account/access')).toBe(false);
    expect(intentDone(start, 'https://x.com/logout')).toBe(false);
  });
  it('is false off X, and for popups that did not start on an intent page', () => {
    expect(intentDone(start, 'https://evil.example/home')).toBe(false);
    expect(intentDone(start, 'about:blank')).toBe(false);
    expect(intentDone('https://x.com/compose/post', 'https://x.com/home')).toBe(false);
    expect(intentDone('https://x.com/i/web/status/1', 'https://x.com/home')).toBe(false);
    expect(intentDone('https://evil.example/intent/like', 'https://x.com/home')).toBe(false);
  });
});
