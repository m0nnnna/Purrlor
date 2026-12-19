import http from 'node:http';
import net from 'node:net';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ExtensionServer } from '../src/main/xExtensionServer';
import { CommandQueue, makeToken } from '../src/shared/xExtension';

const ID1 = `chrome-extension://${'a'.repeat(32)}`;
const ID2 = `chrome-extension://${'b'.repeat(32)}`;

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.once('error', reject);
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address() as net.AddressInfo;
      s.close(() => resolve(port));
    });
  });
}

/** Resolves true if the port can be bound right now. */
function portIsFree(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const s = net.createServer();
    s.once('error', () => resolve(false));
    s.listen(port, '127.0.0.1', () => s.close(() => resolve(true)));
  });
}

type Reply = { status: number; headers: http.IncomingHttpHeaders; body: string };

function request(
  port: number,
  opts: { method?: string; path: string; headers?: Record<string, string>; body?: string | Buffer },
): Promise<Reply> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const req = http.request(
      { host: '127.0.0.1', port, method: opts.method ?? 'GET', path: opts.path, headers: opts.headers, agent: false },
      (res) => {
        const chunks: Buffer[] = [];
        res.on('data', (c: Buffer) => chunks.push(c));
        const done = () => {
          if (settled) return;
          settled = true;
          resolve({ status: res.statusCode ?? 0, headers: res.headers, body: Buffer.concat(chunks).toString() });
        };
        res.on('end', done);
        res.on('error', done);
        res.on('aborted', done);
      },
    );
    req.on('error', (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    });
    req.end(opts.body);
  });
}

describe('ExtensionServer', () => {
  let server: ExtensionServer | null = null;
  let port = 0;
  let token = '';
  let pinned: string | null = null;
  let queue: CommandQueue;
  const onRead = vi.fn();
  const onHello = vi.fn();
  const pin = vi.fn((origin: string) => {
    pinned = origin;
  });

  async function boot(pollMs = 50): Promise<void> {
    port = await freePort();
    token = makeToken();
    pinned = null;
    queue = new CommandQueue();
    onRead.mockReset();
    onHello.mockReset();
    pin.mockClear();
    server = new ExtensionServer({
      state: () => ({ token, port, pinnedOrigin: pinned }),
      pin,
      onRead,
      onHello,
      queue,
      pollMs,
    });
    expect(await server.start(port)).toBe(port);
  }

  const headers = (over: Record<string, string> = {}): Record<string, string> => ({
    Host: `127.0.0.1:${port}`,
    Authorization: `Bearer ${token}`,
    Origin: ID1,
    'Content-Type': 'application/json',
    ...over,
  });

  afterEach(async () => {
    await server?.stop();
    server = null;
  });

  it('a valid read calls onRead once with the parsed body', async () => {
    await boot();
    const body = { status: 'ok', posts: [{ id: '1' }] };
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: JSON.stringify(body) });
    expect(r.status).toBe(200);
    expect(r.headers['content-type']).toBe('application/json');
    expect(JSON.parse(r.body)).toEqual({ ok: true });
    expect(onRead).toHaveBeenCalledTimes(1);
    expect(onRead).toHaveBeenCalledWith(body);
  });

  it('passes a notifications body to onRead unchanged', async () => {
    await boot();
    const body = { kind: 'notifications', status: 'ok', items: [{ id: 'a', actors: [] }] };
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: JSON.stringify(body) });
    expect(r.status).toBe(200);
    expect(onRead).toHaveBeenCalledWith(body);
    const bad = await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: JSON.stringify([body]) });
    expect(bad.status).toBe(400);
    expect(onRead).toHaveBeenCalledTimes(1);
  });

  it('hello answers ok, calls onHello and counts as a poll', async () => {
    await boot();
    expect(queue.online()).toBe(false);
    const r = await request(port, {
      method: 'POST',
      path: '/v1/hello',
      headers: headers(),
      body: JSON.stringify({ version: '1.2.3' }),
    });
    expect(r.status).toBe(200);
    expect(JSON.parse(r.body)).toEqual({ ok: true });
    expect(onHello).toHaveBeenCalledWith({ version: '1.2.3' });
    expect(queue.online()).toBe(true);
  });

  it('no bearer is 401 and onRead is not called', async () => {
    await boot();
    const h = headers();
    delete h.Authorization;
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: h, body: '{"status":"ok","posts":[]}' });
    expect(r.status).toBe(401);
    expect(JSON.parse(r.body)).toEqual({ error: 'unauthorized' });
    expect(onRead).not.toHaveBeenCalled();
    expect(pin).not.toHaveBeenCalled();
  });

  it('a wrong host header is 403', async () => {
    await boot();
    const r = await request(port, {
      method: 'POST',
      path: '/v1/read',
      headers: headers({ Host: `localhost:${port}` }),
      body: '{"status":"ok","posts":[]}',
    });
    expect(r.status).toBe(403);
    expect(JSON.parse(r.body)).toEqual({ error: 'forbidden' });
    expect(onRead).not.toHaveBeenCalled();
  });

  it('a wrong origin is 403', async () => {
    await boot();
    const r = await request(port, {
      method: 'POST',
      path: '/v1/read',
      headers: headers({ Origin: 'https://evil.example' }),
      body: '{"status":"ok","posts":[]}',
    });
    expect(r.status).toBe(403);
    expect(onRead).not.toHaveBeenCalled();
    expect(pin).not.toHaveBeenCalled();
  });

  it('pins the first good origin once, then refuses another extension', async () => {
    await boot();
    const body = '{"status":"ok","posts":[]}';
    expect((await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body })).status).toBe(200);
    expect(pin).toHaveBeenCalledTimes(1);
    expect(pin).toHaveBeenCalledWith(ID1);
    expect((await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body })).status).toBe(200);
    expect(pin).toHaveBeenCalledTimes(1);
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: headers({ Origin: ID2 }), body });
    expect(r.status).toBe(403);
    expect(onRead).toHaveBeenCalledTimes(2);
  });

  it('Chrome sends no Origin on the poll: a pinned extension may GET /v1/commands without one', async () => {
    await boot();
    const noOrigin = (): Record<string, string> => {
      const h = headers();
      delete h.Origin;
      return h;
    };
    // Nothing pinned yet: the missing Origin is refused.
    expect((await request(port, { path: '/v1/commands', headers: noOrigin() })).status).toBe(403);
    // The hello (a POST, which carries Origin) pins the extension; then the bare poll works.
    expect((await request(port, { method: 'POST', path: '/v1/hello', headers: headers(), body: '{"version":"1"}' })).status).toBe(200);
    const r = await request(port, { path: '/v1/commands', headers: noOrigin() });
    expect(r.status).toBe(200);
    expect(JSON.parse(r.body)).toEqual({ commands: [] });
    expect(queue.online()).toBe(true);
    // A POST without Origin, or a bare GET with the wrong token, is still refused.
    expect((await request(port, { method: 'POST', path: '/v1/read', headers: noOrigin(), body: '{"status":"ok","posts":[]}' })).status).toBe(403);
    expect((await request(port, { path: '/v1/commands', headers: { ...noOrigin(), Authorization: `Bearer ${'cd'.repeat(32)}` } })).status).toBe(401);
    expect(onRead).not.toHaveBeenCalled();
  });

  it('never sends CORS headers, and OPTIONS is 405', async () => {
    await boot();
    const replies = await Promise.all([
      request(port, {
        method: 'OPTIONS',
        path: '/v1/read',
        headers: { Origin: ID1, 'Access-Control-Request-Method': 'POST', Host: `127.0.0.1:${port}` },
      }),
      request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: '{"status":"ok","posts":[]}' }),
      request(port, { method: 'POST', path: '/v1/read', headers: headers({ Authorization: 'Bearer x' }), body: '{}' }),
      request(port, { method: 'POST', path: '/v1/nope', headers: headers(), body: '{}' }),
      request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: '{not json' }),
    ]);
    expect(replies[0].status).toBe(405);
    expect(replies.map((r) => r.status)).toEqual([405, 200, 401, 404, 400]);
    for (const r of replies) {
      expect(Object.keys(r.headers).filter((k) => k.startsWith('access-control-'))).toEqual([]);
      expect(r.headers['content-type']).toBe('application/json');
    }
  });

  it('other paths are 404 and other methods 405', async () => {
    await boot();
    expect((await request(port, { method: 'GET', path: '/', headers: headers() })).status).toBe(404);
    expect((await request(port, { method: 'GET', path: '/v1/read', headers: headers() })).status).toBe(405);
    expect((await request(port, { method: 'POST', path: '/v1/commands', headers: headers(), body: '{}' })).status).toBe(
      405,
    );
  });

  it('a body over the cap gets 413 and onRead is not called', async () => {
    await boot();
    const big = Buffer.alloc(1_000_001, 0x20);
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: big });
    expect(r.status).toBe(413);
    expect(onRead).not.toHaveBeenCalled();
  });

  it('a streamed body over the cap (no content-length) gets 413', async () => {
    await boot();
    const r = await new Promise<number>((resolve, reject) => {
      const req = http.request(
        {
          host: '127.0.0.1',
          port,
          method: 'POST',
          path: '/v1/read',
          headers: { ...headers(), 'Transfer-Encoding': 'chunked' },
          agent: false,
        },
        (res) => {
          resolve(res.statusCode ?? 0);
          res.resume();
        },
      );
      req.on('error', reject);
      const chunk = Buffer.alloc(100_000, 0x20);
      let i = 0;
      const write = () => {
        while (i < 20) {
          i++;
          if (!req.write(chunk)) return void req.once('drain', write);
        }
        req.end();
      };
      write();
    });
    expect(r).toBe(413);
    expect(onRead).not.toHaveBeenCalled();
  });

  it('invalid JSON gets 400', async () => {
    await boot();
    const r = await request(port, { method: 'POST', path: '/v1/read', headers: headers(), body: '{not json' });
    expect(r.status).toBe(400);
    expect(onRead).not.toHaveBeenCalled();
  });

  it('commands: a pushed command comes back at once, otherwise empty after pollMs', async () => {
    await boot(50);
    queue.markPoll();
    expect(queue.push({ type: 'refresh' })).toBe(true);
    let r = await request(port, { path: '/v1/commands', headers: headers() });
    expect(r.status).toBe(200);
    expect(JSON.parse(r.body)).toEqual({ commands: [{ type: 'refresh' }] });
    const t0 = Date.now();
    r = await request(port, { path: '/v1/commands', headers: headers() });
    expect(JSON.parse(r.body)).toEqual({ commands: [] });
    expect(Date.now() - t0).toBeGreaterThanOrEqual(40);
  });

  it('commands needs authorization', async () => {
    await boot();
    const r = await request(port, { path: '/v1/commands', headers: headers({ Authorization: '' }) });
    expect(r.status).toBe(401);
    expect(queue.online()).toBe(false);
  });

  it('a pending long-poll returns promptly when a command is pushed', async () => {
    await boot(10_000);
    const t0 = Date.now();
    const pending = request(port, { path: '/v1/commands', headers: headers() });
    await vi.waitFor(() => expect(queue.online()).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    expect(queue.push({ type: 'start' })).toBe(true);
    const r = await pending;
    expect(JSON.parse(r.body)).toEqual({ commands: [{ type: 'start' }] });
    expect(Date.now() - t0).toBeLessThan(2000);
  });

  it('a second poll answers the older one empty, and the newer one still gets the push', async () => {
    await boot(10_000);
    const first = request(port, { path: '/v1/commands', headers: headers() });
    await vi.waitFor(() => expect(queue.online()).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    const second = request(port, { path: '/v1/commands', headers: headers() });
    expect(JSON.parse((await first).body)).toEqual({ commands: [] });
    await new Promise((r) => setTimeout(r, 20));
    queue.push({ type: 'stop' });
    expect(JSON.parse((await second).body)).toEqual({ commands: [{ type: 'stop' }] });
  });

  it('stop() answers a pending long-poll empty and frees the port', async () => {
    await boot(10_000);
    const pending = request(port, { path: '/v1/commands', headers: headers() });
    await vi.waitFor(() => expect(queue.online()).toBe(true));
    await new Promise((r) => setTimeout(r, 20));
    await server!.stop();
    expect(server!.listening).toBe(false);
    const r = await pending;
    expect(r.status).toBe(200);
    expect(JSON.parse(r.body)).toEqual({ commands: [] });
    expect(await portIsFree(port)).toBe(true);
    await server!.stop();
  });

  it('stop() before start() is safe', async () => {
    const s = new ExtensionServer({
      state: () => ({ token: makeToken(), port: 1, pinnedOrigin: null }),
      pin,
      onRead,
      onHello,
      queue: new CommandQueue(),
    });
    expect(s.listening).toBe(false);
    await s.stop();
    await s.stop();
  });

  it('start on a busy port falls through to the next one and keeps serving', async () => {
    const busyPort = await freePort();
    const blocker = net.createServer();
    await new Promise<void>((r) => blocker.listen(busyPort, '127.0.0.1', () => r()));
    try {
      token = makeToken();
      pinned = null;
      onRead.mockReset();
      server = new ExtensionServer({
        state: () => ({ token, port: busyPort, pinnedOrigin: pinned }),
        pin,
        onRead,
        onHello,
        queue: new CommandQueue(),
      });
      const bound = await server.start(busyPort);
      expect(bound).toBeGreaterThan(busyPort);
      expect(bound).toBeLessThanOrEqual(busyPort + 9);
      expect(server.listening).toBe(true);
      port = bound;
      const r = await request(bound, {
        method: 'POST',
        path: '/v1/read',
        headers: headers(),
        body: '{"status":"ok","posts":[]}',
      });
      expect(r.status).toBe(200);
      expect(onRead).toHaveBeenCalledTimes(1);
    } finally {
      await new Promise((r) => blocker.close(r));
    }
  });
});
