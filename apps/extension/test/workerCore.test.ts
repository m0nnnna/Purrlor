import { describe, expect, it, vi } from 'vitest';
import { EXT_VERSION } from '../src/lib';
import {
  createWorker,
  ERROR_PAUSE_MS,
  MAX_ERROR_PAUSE_MS,
  type Pairing,
  type WorkerEnv,
} from '../src/workerCore';

const TOKEN = 'a'.repeat(64);
const PAIRING: Pairing = { port: 47819, token: TOKEN };
const SELF = 'abcdefghijklmnopabcdefghijklmnop';

type Call = { url: string; init: RequestInit };
type Answer = Response | Error | (() => Response | Promise<Response>);

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

function setup(
  opts: {
    pairing?: Pairing | null;
    owns?: boolean;
    fresh?: boolean;
    chosen?: number | null;
    notif?: number | null;
    answers?: Answer[];
    over?: Partial<WorkerEnv>;
  } = {},
) {
  const log: string[] = [];
  const calls: Call[] = [];
  const sleeps: number[] = [];
  const answers: Answer[] = [...(opts.answers ?? [])];
  let pairing: Pairing | null = opts.pairing === undefined ? PAIRING : opts.pairing;
  let t = 0;
  let notif: number | null = opts.notif ?? null;
  const fetchFake = (async (input: RequestInfo | URL, init?: RequestInit) => {
    calls.push({ url: String(input), init: init ?? {} });
    const a = answers.shift() ?? json({ commands: [] });
    if (a instanceof Error) throw a;
    return typeof a === 'function' ? a() : a;
  }) as typeof fetch;
  const env: WorkerEnv = {
    fetch: fetchFake,
    extensionId: SELF,
    getPairing: async () => pairing,
    clearPairing: async () => {
      log.push('clearPairing');
      pairing = null;
    },
    setActive: async (on) => {
      log.push(`setActive(${on})`);
    },
    ensureTab: async () => {
      log.push('ensureTab');
      return opts.fresh ?? false;
    },
    ownsTab: async () => opts.owns ?? false,
    chosenTabId: async () => (opts.chosen === undefined ? 7 : opts.chosen),
    closeOwnedTab: async () => {
      log.push('closeOwnedTab');
    },
    reloadTab: async () => {
      log.push('reloadTab');
    },
    rereadTab: async () => {
      log.push('rereadTab');
    },
    openPopup: async (url) => {
      log.push(`openPopup(${url})`);
    },
    ensureNotificationsTab: async () => {
      log.push('ensureNotificationsTab');
      notif = 9;
    },
    closeNotificationsTab: async () => {
      log.push('closeNotificationsTab');
      notif = null;
    },
    notificationsTabId: async () => notif,
    storedNotificationsTab: async () => (notif === null ? null : { tabId: notif, windowId: 3 }),
    rereadNotifications: async () => {
      log.push('rereadNotifications');
    },
    reloadNotificationsTab: async () => {
      log.push('reloadNotificationsTab');
    },
    now: () => t,
    sleep: async (ms) => {
      sleeps.push(ms);
      t += ms;
    },
    ...opts.over,
  };
  const worker = createWorker(env);
  return {
    worker,
    log,
    calls,
    sleeps,
    answers,
    setPairing: (p: Pairing | null) => (pairing = p),
    advance: (ms: number) => (t += ms),
  };
}

function headers(c: Call): Record<string, string> {
  return Object.fromEntries(new Headers(c.init.headers).entries());
}

const xTab = { id: 7, url: 'https://x.com/home' };

describe('pollOnce: commands', () => {
  it('start sets active, then makes sure there is a tab, then asks it to reread', async () => {
    const s = setup({ answers: [json({ commands: [{ type: 'start' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['setActive(true)', 'ensureTab', 'rereadTab']);
  });

  it('stop clears active, then closes only the window the extension opened', async () => {
    const s = setup({ answers: [json({ commands: [{ type: 'stop' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
  });

  it('refresh reloads a tab the extension owns, then rereads', async () => {
    const s = setup({ owns: true, answers: [json({ commands: [{ type: 'start' }, { type: 'refresh' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['setActive(true)', 'ensureTab', 'rereadTab', 'ensureTab', 'reloadTab', 'rereadTab']);
  });

  it("refresh never reloads the user's own tab, only rereads it", async () => {
    const s = setup({ owns: false, answers: [json({ commands: [{ type: 'start' }, { type: 'refresh' }] })] });
    await s.worker.pollOnce();
    expect(s.log).not.toContain('reloadTab');
    expect(s.log.slice(-2)).toEqual(['ensureTab', 'rereadTab']);
  });

  it('refresh does not reload a tab that was just opened or sent back to /home', async () => {
    const s = setup({ owns: true, fresh: true, answers: [json({ commands: [{ type: 'start' }, { type: 'refresh' }] })] });
    await s.worker.pollOnce();
    expect(s.log).not.toContain('reloadTab');
    expect(s.log.slice(-2)).toEqual(['ensureTab', 'rereadTab']);
  });

  it('refresh() (a closed popup) does what a refresh command does', async () => {
    const s = setup({ owns: true, answers: [json({ commands: [{ type: 'start' }] })] });
    await s.worker.refresh();
    expect(s.log).toEqual([]);
    await s.worker.pollOnce();
    s.log.length = 0;
    await s.worker.refresh();
    expect(s.log).toEqual(['ensureTab', 'reloadTab', 'rereadTab']);
  });

  it('refresh does nothing while the timeline is not switched on', async () => {
    const s = setup({ owns: true, answers: [json({ commands: [{ type: 'refresh' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual([]);
  });

  it('openWindow opens an X url in a popup', async () => {
    const url = 'https://x.com/i/web/status/1';
    const s = setup({ answers: [json({ commands: [{ type: 'openWindow', url, kind: 'open' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual([`openPopup(${url})`]);
  });

  it('openWindow never opens anything that is not an https X url', async () => {
    const s = setup({
      answers: [
        json({
          commands: [
            { type: 'openWindow', url: 'javascript:alert(1)', kind: 'open' },
            { type: 'openWindow', url: 'https://evil.com/', kind: 'open' },
            { type: 'openWindow', url: 'http://x.com/home', kind: 'open' },
          ],
        }),
      ],
    });
    await s.worker.pollOnce();
    expect(s.log).toEqual([]);
  });

  it('ignores a malformed JSON answer and unknown commands', async () => {
    const s = setup({
      answers: [new Response('{nope', { status: 200 }), json({ commands: [{ type: 'rm -rf' }, 'start', null] })],
    });
    await expect(s.worker.pollOnce()).resolves.toBe('ok');
    await expect(s.worker.pollOnce()).resolves.toBe('ok');
    expect(s.log).toEqual([]);
  });

  it('keeps going when one command fails', async () => {
    const s = setup({
      answers: [json({ commands: [{ type: 'start' }, { type: 'stop' }] })],
      over: {
        ensureTab: async () => {
          throw new Error('No window');
        },
      },
    });
    await expect(s.worker.pollOnce()).resolves.toBe('ok');
    expect(s.log).toEqual(['setActive(true)', 'setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
  });
});

describe('requests', () => {
  it('polls GET /v1/commands on 127.0.0.1 with the bearer token and no cookies', async () => {
    const s = setup();
    await s.worker.pollOnce();
    expect(s.calls).toHaveLength(1);
    const c = s.calls[0];
    expect(c.url).toBe('http://127.0.0.1:47819/v1/commands');
    expect(c.init.method).toBe('GET');
    expect(headers(c)).toEqual({ authorization: `Bearer ${TOKEN}` });
    expect(c.init.credentials).toBe('omit');
    expect(c.init.signal).toBeInstanceOf(AbortSignal);
  });

  it('forwardRead POSTs {status, posts} to /v1/read', async () => {
    const s = setup();
    await s.worker.forwardRead({ status: 'ok', posts: [{ id: '1' }] });
    const c = s.calls[0];
    expect(c.url).toBe('http://127.0.0.1:47819/v1/read');
    expect(c.init.method).toBe('POST');
    expect(headers(c)).toEqual({ authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json' });
    expect(c.init.credentials).toBe('omit');
    expect(JSON.parse(String(c.init.body))).toEqual({ status: 'ok', posts: [{ id: '1' }] });
  });

  it('hello POSTs the extension version to /v1/hello', async () => {
    const s = setup({ answers: [json({ ok: true })] });
    await expect(s.worker.hello()).resolves.toBe('ok');
    const c = s.calls[0];
    expect(c.url).toBe('http://127.0.0.1:47819/v1/hello');
    expect(c.init.method).toBe('POST');
    expect(JSON.parse(String(c.init.body))).toEqual({ version: EXT_VERSION });
  });

  it('does nothing at all without a pairing', async () => {
    const s = setup({ pairing: null });
    await expect(s.worker.pollOnce()).resolves.toBe('unpaired');
    await s.worker.hello();
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    expect(s.calls).toEqual([]);
  });
});

describe('errors', () => {
  it('swallows a thrown fetch and treats the server as gone like a stop', async () => {
    const s = setup({ answers: [json({ commands: [{ type: 'start' }] }), new TypeError('Failed to fetch')] });
    await s.worker.pollOnce();
    s.log.length = 0;
    await expect(s.worker.pollOnce()).resolves.toBe('error');
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
    expect(s.worker.status().connected).toBe(false);
  });

  it('only stops once for a run of errors', async () => {
    const s = setup({ answers: [new TypeError('x'), new TypeError('x'), json({}, 500)] });
    await s.worker.pollOnce();
    await s.worker.pollOnce();
    await s.worker.pollOnce();
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
  });

  it('a non-200 answer is an error, not a crash', async () => {
    const s = setup({ answers: [json({ error: 'internal' }, 500)] });
    await expect(s.worker.pollOnce()).resolves.toBe('error');
  });

  it.each([401, 403])('a %i stops, clears the pairing and makes no more requests', async (status) => {
    const s = setup({ answers: [json({ commands: [{ type: 'start' }] }), json({ error: 'no' }, status)] });
    await s.worker.pollOnce();
    s.log.length = 0;
    await expect(s.worker.pollOnce()).resolves.toBe('rejected');
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab', 'clearPairing']);
    const before = s.calls.length;
    await s.worker.run();
    await s.worker.hello();
    expect(s.calls.length).toBe(before);
  });

  it('a 401 on forwardRead or hello clears the pairing too', async () => {
    const s = setup({ answers: [json({}, 401)] });
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    expect(s.log).toContain('clearPairing');
    const t = setup({ answers: [json({}, 401)] });
    await expect(t.worker.hello()).resolves.toBe('rejected');
    expect(t.log).toContain('clearPairing');
  });
});

describe('run loop', () => {
  it('says hello first, then long-polls, and stops when the pairing goes away', async () => {
    const s = setup({ answers: [json({ ok: true }), json({ commands: [] })] });
    s.answers.push(() => {
      s.setPairing(null);
      return json({ commands: [] });
    });
    await s.worker.run();
    expect(s.calls.map((c) => c.url.replace('http://127.0.0.1:47819', ''))).toEqual([
      '/v1/hello',
      '/v1/commands',
      '/v1/commands',
    ]);
  });

  it('pauses 2 s after an error and backs off up to a cap, then resets after a success', async () => {
    const errs = Array.from({ length: 8 }, () => new TypeError('refused'));
    const s = setup({ answers: [...errs, json({ ok: true })] });
    s.answers.push(() => {
      s.setPairing(null);
      return json({ commands: [] });
    });
    await s.worker.run();
    expect(ERROR_PAUSE_MS).toBe(2_000);
    expect(s.sleeps.slice(0, 8)).toEqual([2_000, 4_000, 8_000, ...Array(5).fill(MAX_ERROR_PAUSE_MS)]);
    // After the errors it reconnects with a hello.
    expect(s.calls.at(-2)?.url).toContain('/v1/hello');
  });

  it('does not spin when the server answers instantly', async () => {
    const s = setup({ answers: [json({ ok: true }), json({ commands: [] }), json({ commands: [] })] });
    s.answers.push(() => {
      s.setPairing(null);
      return json({ commands: [] });
    });
    await s.worker.run();
    expect(s.sleeps.length).toBeGreaterThanOrEqual(2);
  });

  it('runs only one loop at a time', async () => {
    const s = setup({ answers: [json({ ok: true })] });
    s.answers.push(() => {
      s.setPairing(null);
      return json({ commands: [] });
    });
    await Promise.all([s.worker.run(), s.worker.run()]);
    expect(s.calls.filter((c) => c.url.endsWith('/v1/hello'))).toHaveLength(1);
  });

  it('start closes the window again when the pairing changed while the tab was being opened', async () => {
    let worker: ReturnType<typeof createWorker> | null = null;
    const s = setup({
      answers: [json({ commands: [{ type: 'start' }] })],
      over: {
        ensureTab: async () => {
          s.log.push('ensureTab');
          await worker!.pairingChanged();
          return false;
        },
      },
    });
    worker = s.worker;
    await expect(s.worker.pollOnce()).resolves.toBe('stale');
    expect(s.log).toEqual([
      'setActive(true)',
      'ensureTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
    ]);
  });

  it('stops on a pairing change and drops the answer of a poll made with the old pairing', async () => {
    let release: (r: Response) => void = () => {};
    const s = setup({
      answers: [json({ commands: [{ type: 'start' }] }), () => new Promise<Response>((r) => (release = r))],
    });
    await s.worker.pollOnce();
    const pending = s.worker.pollOnce();
    await Promise.resolve();
    s.log.length = 0;
    await s.worker.pairingChanged();
    release(json({ commands: [{ type: 'start' }] }));
    await expect(pending).resolves.toBe('stale');
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
  });
});

describe('serialized tab work', () => {
  function deferred() {
    let release!: () => void;
    const p = new Promise<void>((r) => (release = r));
    return { p, release };
  }

  it('a popup-close refresh and a refresh command never run ensureTab at the same time', async () => {
    let running = 0;
    let most = 0;
    const gates: ReturnType<typeof deferred>[] = [];
    const s = setup({
      owns: true,
      answers: [json({ commands: [{ type: 'start' }] }), json({ commands: [{ type: 'refresh' }] })],
      over: {
        ensureTab: async () => {
          running++;
          most = Math.max(most, running);
          const g = deferred();
          gates.push(g);
          await g.p;
          running--;
          return false;
        },
      },
    });
    const start = s.worker.pollOnce();
    await vi.waitFor(() => expect(gates).toHaveLength(1));
    gates[0].release();
    await start;
    const a = s.worker.refresh();
    const b = s.worker.pollOnce();
    await vi.waitFor(() => expect(gates).toHaveLength(2));
    await new Promise((r) => setTimeout(r, 10));
    expect(gates).toHaveLength(2);
    gates[1].release();
    await vi.waitFor(() => expect(gates).toHaveLength(3));
    gates[2].release();
    await Promise.all([a, b]);
    expect(most).toBe(1);
  });

  it('a start whose tab opened after the timeline went off (server gone) closes that tab again', async () => {
    const gate = deferred();
    const s = setup({
      answers: [json({ commands: [{ type: 'start' }] }), new TypeError('gone')],
      over: {
        ensureTab: async () => {
          s.log.push('ensureTab');
          await gate.p;
          return true;
        },
      },
    });
    const start = s.worker.pollOnce();
    await vi.waitFor(() => expect(s.log).toContain('ensureTab'));
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    gate.release();
    await start;
    expect(s.log).toEqual([
      'setActive(true)',
      'ensureTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
    ]);
  });

  it('a popup-close refresh whose tab opened after a stop closes it again', async () => {
    const gate = deferred();
    let hold = false;
    const s = setup({
      answers: [json({ commands: [{ type: 'start' }] }), new TypeError('gone')],
      over: {
        ensureTab: async () => {
          s.log.push('ensureTab');
          if (hold) await gate.p;
          return true;
        },
      },
    });
    await s.worker.pollOnce();
    hold = true;
    s.log.length = 0;
    const r = s.worker.refresh();
    await vi.waitFor(() => expect(s.log).toContain('ensureTab'));
    await s.worker.pollOnce();
    gate.release();
    await r;
    expect(s.log).toEqual([
      'ensureTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
    ]);
    expect(s.log).not.toContain('rereadTab');
  });
});

describe('needs hello', () => {
  const path = (c: Call) => c.url.replace('http://127.0.0.1:47819', '');

  /** Answers for one more loop run: `n` empty polls, then a poll that removes the pairing so `run` ends. */
  function finish(s: ReturnType<typeof setup>, before: Answer[] = []) {
    s.answers.push(...before, () => {
      s.setPairing(null);
      return json({ commands: [] });
    });
  }

  async function started() {
    const s = setup({ answers: [json({ ok: true }), json({ commands: [{ type: 'start' }] })] });
    await s.worker.hello();
    await s.worker.pollOnce();
    return s;
  }

  it('says hello before the next poll after a failed read, even though a poll succeeded since', async () => {
    const s = await started();
    s.answers.push(new TypeError('reset'));
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    s.answers.push(json({ commands: [] }));
    await s.worker.pollOnce();
    expect(s.worker.status().connected).toBe(true);
    s.calls.length = 0;
    finish(s, [json({ ok: true })]);
    await s.worker.run();
    expect(s.calls.map(path)).toEqual(['/v1/hello', '/v1/commands']);
  });

  it('a timed-out or failed read with a non-200 also needs a hello', async () => {
    const s = await started();
    s.answers.push(json({ error: 'internal' }, 500));
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    s.calls.length = 0;
    finish(s, [json({ ok: true })]);
    await s.worker.run();
    expect(s.calls.map(path)[0]).toBe('/v1/hello');
  });

  it('a stop command does not lead to a hello', async () => {
    const s = await started();
    s.answers.push(json({ commands: [{ type: 'stop' }] }));
    await s.worker.pollOnce();
    s.calls.length = 0;
    finish(s);
    await s.worker.run();
    expect(s.calls.map(path)).toEqual(['/v1/commands']);
  });

  it('a successful hello clears the need, so there is only one hello', async () => {
    const s = setup({ answers: [new TypeError('refused')] });
    await s.worker.pollOnce();
    s.calls.length = 0;
    finish(s, [json({ ok: true }), json({ commands: [] }), json({ commands: [] })]);
    await s.worker.run();
    expect(s.calls.map(path)).toEqual(['/v1/hello', '/v1/commands', '/v1/commands', '/v1/commands']);
  });
});

describe('handleMessage: reads from the chosen tab only', () => {
  async function active(opts: Parameters<typeof setup>[0] = {}) {
    const s = setup({ ...opts, answers: [json({ commands: [{ type: 'start' }] })] });
    await s.worker.pollOnce();
    s.calls.length = 0;
    return s;
  }
  const read = { type: 'read', status: 'ok', posts: [{ id: '1' }] };

  it('forwards a read from the chosen X tab', async () => {
    const s = await active();
    await s.worker.handleMessage(read, { id: SELF, tab: xTab });
    expect(s.calls).toHaveLength(1);
    expect(s.calls[0].url).toBe('http://127.0.0.1:47819/v1/read');
    expect(JSON.parse(String(s.calls[0].init.body))).toEqual({ status: 'ok', posts: [{ id: '1' }] });
  });

  it('drops reads from another tab, another extension, a non-X url, or no tab', async () => {
    const s = await active();
    await s.worker.handleMessage(read, { id: SELF, tab: { id: 8, url: 'https://x.com/home' } });
    await s.worker.handleMessage(read, { id: 'other', tab: xTab });
    await s.worker.handleMessage(read, { id: SELF, tab: { id: 7, url: 'https://evil.com/home' } });
    await s.worker.handleMessage(read, { id: SELF });
    expect(s.calls).toEqual([]);
  });

  it('drops reads when there is no chosen tab or the timeline is off', async () => {
    const s = await active({ chosen: null });
    await s.worker.handleMessage(read, { id: SELF, tab: xTab });
    const t = setup();
    await t.worker.handleMessage(read, { id: SELF, tab: xTab });
    expect(s.calls).toEqual([]);
    expect(t.calls).toEqual([]);
  });

  it('drops malformed messages and caps posts at 50', async () => {
    const s = await active();
    await s.worker.handleMessage({ type: 'read', status: 1, posts: [] }, { id: SELF, tab: xTab });
    await s.worker.handleMessage({ type: 'read', status: 'ok', posts: 'x' }, { id: SELF, tab: xTab });
    await s.worker.handleMessage(null, { id: SELF, tab: xTab });
    expect(s.calls).toEqual([]);
    const posts = Array.from({ length: 60 }, (_, i) => ({ id: String(i) }));
    await s.worker.handleMessage({ type: 'read', status: 'ok', posts }, { id: SELF, tab: xTab });
    expect(JSON.parse(String(s.calls[0].init.body)).posts).toHaveLength(50);
  });
});

describe('the notifications tab', () => {
  const start = () => json({ commands: [{ type: 'start' }] });
  const notifTab = { id: 9, url: 'https://x.com/notifications', windowId: 3 };
  const notes = { type: 'read', kind: 'notifications', status: 'ok', items: [{ id: 'n1' }] };

  async function active(opts: Parameters<typeof setup>[0] = {}) {
    const s = setup({ ...opts, answers: [start, ...(opts.answers ?? [])] });
    await s.worker.pollOnce();
    s.calls.length = 0;
    s.log.length = 0;
    return s;
  }

  it('startNotifications does nothing while the timeline is off', async () => {
    const s = setup({ answers: [json({ commands: [{ type: 'startNotifications' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual([]);
  });

  it('startNotifications while on makes sure there is a tab, then asks it to reread', async () => {
    const s = await active({ answers: [json({ commands: [{ type: 'startNotifications' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['ensureNotificationsTab', 'rereadNotifications']);
  });

  it('stopNotifications closes it and nothing else', async () => {
    const s = await active({ answers: [json({ commands: [{ type: 'stopNotifications' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['closeNotificationsTab']);
  });

  it('stop closes it with the timeline tab', async () => {
    const s = await active({ notif: 9, answers: [json({ commands: [{ type: 'stop' }] })] });
    await s.worker.pollOnce();
    expect(s.log).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
  });

  it('refresh reloads and rereads it only when one is open', async () => {
    const none = await active({ owns: true, answers: [json({ commands: [{ type: 'refresh' }] })] });
    await none.worker.pollOnce();
    expect(none.log).toEqual(['ensureTab', 'reloadTab', 'rereadTab']);
    const open = await active({ owns: true, notif: 9, answers: [json({ commands: [{ type: 'refresh' }] })] });
    await open.worker.pollOnce();
    expect(open.log).toEqual(['ensureTab', 'reloadTab', 'rereadTab', 'reloadNotificationsTab', 'rereadNotifications']);
  });

  it('startNotifications closes the tab again when the pairing changed while it was opening', async () => {
    let worker: ReturnType<typeof createWorker> | null = null;
    const s = await active({
      answers: [json({ commands: [{ type: 'startNotifications' }] })],
      over: {
        ensureNotificationsTab: async () => {
          s.log.push('ensureNotificationsTab');
          await worker!.pairingChanged();
        },
      },
    });
    worker = s.worker;
    await expect(s.worker.pollOnce()).resolves.toBe('stale');
    expect(s.log).toEqual([
      'ensureNotificationsTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
      'setActive(false)',
      'closeOwnedTab',
      'closeNotificationsTab',
    ]);
    expect(s.log).not.toContain('rereadNotifications');
  });

  it('startNotifications closes the tab again when the timeline went off while it was opening', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const s = await active({
      answers: [json({ commands: [{ type: 'startNotifications' }] }), new TypeError('gone')],
      over: {
        ensureNotificationsTab: async () => {
          s.log.push('ensureNotificationsTab');
          await gate;
        },
      },
    });
    const p = s.worker.pollOnce();
    await vi.waitFor(() => expect(s.log).toContain('ensureNotificationsTab'));
    await s.worker.forwardRead({ status: 'ok', posts: [] });
    release();
    await p;
    expect(s.log.slice(-3)).toEqual(['setActive(false)', 'closeOwnedTab', 'closeNotificationsTab']);
    expect(s.log).not.toContain('rereadNotifications');
  });

  it('forwards a notifications read from the notifications tab as {kind, status, items}, items capped at 50', async () => {
    const s = await active({ notif: 9 });
    await s.worker.handleMessage(notes, { id: SELF, tab: notifTab });
    expect(s.calls).toHaveLength(1);
    expect(s.calls[0].url).toBe('http://127.0.0.1:47819/v1/read');
    expect(JSON.parse(String(s.calls[0].init.body))).toEqual({ kind: 'notifications', status: 'ok', items: [{ id: 'n1' }] });
    const items = Array.from({ length: 60 }, (_, i) => ({ id: String(i) }));
    await s.worker.handleMessage({ ...notes, items }, { id: SELF, tab: notifTab });
    expect(JSON.parse(String(s.calls[1].init.body)).items).toHaveLength(50);
  });

  it('drops a notifications read from the timeline tab, an unknown tab, a non-X url, or while off', async () => {
    const s = await active({ notif: 9 });
    await s.worker.handleMessage(notes, { id: SELF, tab: xTab });
    await s.worker.handleMessage(notes, { id: SELF, tab: { id: 8, url: 'https://x.com/notifications' } });
    await s.worker.handleMessage(notes, { id: SELF, tab: { id: 9, url: 'https://evil.com/notifications' } });
    await s.worker.handleMessage(notes, { id: 'other', tab: notifTab });
    await s.worker.handleMessage({ ...notes, items: 'x' }, { id: SELF, tab: notifTab });
    const none = await active({ notif: null });
    await none.worker.handleMessage(notes, { id: SELF, tab: notifTab });
    const off = setup({ notif: 9 });
    await off.worker.handleMessage(notes, { id: SELF, tab: notifTab });
    expect(s.calls).toEqual([]);
    expect(none.calls).toEqual([]);
    expect(off.calls).toEqual([]);
  });

  it('drops a timeline read from the notifications tab, but passes on a signed-out page as a notifications read', async () => {
    const s = await active({ notif: 9 });
    const home = { id: 9, url: 'https://x.com/home', windowId: 3 };
    await s.worker.handleMessage({ type: 'read', status: 'ok', posts: [{ id: '1' }] }, { id: SELF, tab: home });
    expect(s.calls).toEqual([]);
    const login = { id: 9, url: 'https://x.com/i/flow/login', windowId: 3 };
    await s.worker.handleMessage({ type: 'read', status: 'signedOut', posts: [] }, { id: SELF, tab: login });
    expect(s.calls).toHaveLength(1);
    expect(JSON.parse(String(s.calls[0].init.body))).toEqual({ kind: 'notifications', status: 'signedOut', items: [] });
  });

  it('a timeline read from the chosen tab still forwards, even with the notifications tab open', async () => {
    const s = await active({ notif: 9 });
    await s.worker.handleMessage({ type: 'read', status: 'ok', posts: [{ id: '1' }] }, { id: SELF, tab: xTab });
    expect(JSON.parse(String(s.calls[0].init.body))).toEqual({ status: 'ok', posts: [{ id: '1' }] });
  });

  it('passes the unread count on with a timeline read, clamped to 0..999, and leaves out anything else', async () => {
    const s = await active();
    const cases: [unknown, number | undefined][] = [
      [3, 3],
      [2.7, 2],
      [-4, 0],
      [5000, 999],
      [Number.NaN, undefined],
      [Number.POSITIVE_INFINITY, undefined],
      ['7', undefined],
      [undefined, undefined],
    ];
    for (const [n, want] of cases) {
      s.calls.length = 0;
      await s.worker.handleMessage({ type: 'read', status: 'ok', posts: [], notificationCount: n }, { id: SELF, tab: xTab });
      expect(JSON.parse(String(s.calls[0].init.body)), String(n)).toEqual(
        want === undefined ? { status: 'ok', posts: [] } : { status: 'ok', posts: [], notificationCount: want },
      );
    }
  });

  it('the read path never looks the notifications tab up (no getTab, nothing forgotten)', async () => {
    let lookups = 0;
    const s = await active({
      notif: 9,
      over: {
        notificationsTabId: async () => {
          lookups++;
          return 9;
        },
      },
    });
    await s.worker.handleMessage({ type: 'read', status: 'ok', posts: [] }, { id: SELF, tab: xTab });
    await s.worker.handleMessage(notes, { id: SELF, tab: notifTab });
    await s.worker.handleMessage(notes, { id: SELF, tab: { ...notifTab, id: 8 } });
    expect(lookups).toBe(0);
    expect(s.calls).toHaveLength(2);
  });

  it('drops a notifications read from the right tab id in another window (the user moved it)', async () => {
    const s = await active({ notif: 9 });
    await s.worker.handleMessage(notes, { id: SELF, tab: { ...notifTab, windowId: 4 } });
    await s.worker.handleMessage(notes, { id: SELF, tab: { id: 9, url: 'https://x.com/notifications' } });
    expect(s.calls).toEqual([]);
  });

  it('drops a read with an unknown kind', async () => {
    const s = await active({ notif: 9 });
    await s.worker.handleMessage({ type: 'read', kind: 'dms', status: 'ok', posts: [], items: [] }, { id: SELF, tab: xTab });
    await s.worker.handleMessage({ type: 'read', kind: 'dms', status: 'ok', posts: [], items: [] }, { id: SELF, tab: notifTab });
    expect(s.calls).toEqual([]);
  });
});
