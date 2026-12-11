import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { authorize, EXT_MAX_BODY, type CommandQueue } from '../shared/xExtension';

const DEFAULT_POLL_MS = 25_000;
const PORT_TRIES = 10;

const ROUTES: Record<string, string> = {
  '/v1/hello': 'POST',
  '/v1/read': 'POST',
  '/v1/commands': 'GET',
};

export type ExtensionServerDeps = {
  state(): { token: string; port: number; pinnedOrigin: string | null };
  pin(origin: string): void;
  onRead(payload: unknown): void;
  onHello(info: { version: string }): void;
  queue: CommandQueue;
  pollMs?: number;
};

type Waiter = { res: http.ServerResponse; finish(withCommands: boolean): void };

class TooLarge extends Error {}

/**
 * The local HTTP server the Chrome extension talks to. Binds 127.0.0.1 only,
 * never sends CORS headers, and authorizes every request through `authorize`.
 */
export class ExtensionServer {
  private server: http.Server | null = null;
  private boundPort = 0;
  private readonly waiters = new Set<Waiter>();
  private readonly pollMs: number;
  private closing: Promise<void> | null = null;
  private stopping = false;

  constructor(private readonly deps: ExtensionServerDeps) {
    this.pollMs = deps.pollMs ?? DEFAULT_POLL_MS;
    // The queue holds one listener: register once, wake every waiting poll.
    deps.queue.onPush(() => {
      for (const w of [...this.waiters]) w.finish(true);
    });
  }

  get listening(): boolean {
    return this.server?.listening ?? false;
  }

  async start(port: number): Promise<number> {
    if (this.closing) await this.closing;
    if (this.server?.listening) return this.boundPort;
    for (let p = port; p < port + PORT_TRIES && p <= 65535; p++) {
      const server = http.createServer((req, res) => this.handle(req, res));
      const ok = await new Promise<boolean>((resolve) => {
        const onError = () => {
          server.close();
          resolve(false);
        };
        server.once('error', onError);
        server.listen(p, '127.0.0.1', () => {
          server.off('error', onError);
          resolve(true);
        });
      });
      if (!ok) continue;
      server.on('error', () => {});
      server.on('clientError', (_err, socket) => socket.destroy());
      this.server = server;
      this.boundPort = (server.address() as AddressInfo).port;
      return this.boundPort;
    }
    throw new Error(`no free port in ${port}..${port + PORT_TRIES - 1}`);
  }

  stop(): Promise<void> {
    if (this.closing) return this.closing;
    const server = this.server;
    if (!server) return Promise.resolve();
    this.stopping = true;
    this.closing = (async () => {
      const answered = [...this.waiters].map(
        (w) =>
          new Promise<void>((resolve) => {
            w.res.once('close', resolve);
            w.finish(false);
          }),
      );
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
        server.closeIdleConnections();
        void Promise.all(answered).then(() => server.closeAllConnections());
      });
      this.server = null;
      this.boundPort = 0;
    })().finally(() => {
      this.closing = null;
      this.stopping = false;
    });
    return this.closing;
  }

  private handle(req: http.IncomingMessage, res: http.ServerResponse): void {
    try {
      this.route(req, res);
    } catch {
      fail(req, res, 500, 'internal');
    }
  }

  private route(req: http.IncomingMessage, res: http.ServerResponse): void {
    const path = (req.url ?? '').split('?')[0];
    const method = ROUTES[path];
    if (!method) return send(res, 404, { error: 'not found' });
    if (req.method !== method) return send(res, 405, { error: 'method not allowed' });

    const auth = authorize(
      { authorization: req.headers.authorization, host: req.headers.host, origin: req.headers.origin, method: req.method },
      { ...this.deps.state(), port: this.boundPort },
    );
    if (!auth.ok) return fail(req, res, auth.status, auth.status === 401 ? 'unauthorized' : 'forbidden');
    if (this.deps.state().pinnedOrigin === null) this.deps.pin(auth.origin);

    if (path === '/v1/commands') return this.poll(req, res);

    readBody(req)
      .then((raw) => {
        let body: unknown;
        try {
          body = JSON.parse(raw);
        } catch {
          return send(res, 400, { error: 'invalid json' });
        }
        if (typeof body !== 'object' || body === null || Array.isArray(body)) {
          return send(res, 400, { error: 'invalid body' });
        }
        if (path === '/v1/hello') {
          const version = (body as { version?: unknown }).version;
          if (typeof version !== 'string') return send(res, 400, { error: 'invalid body' });
          this.deps.queue.markPoll();
          this.deps.onHello({ version });
        } else {
          this.deps.onRead(body);
        }
        send(res, 200, { ok: true });
      })
      .catch((err: unknown) => {
        if (err instanceof TooLarge) fail(req, res, 413, 'too large', true);
        else req.socket.destroy();
      });
  }

  private poll(req: http.IncomingMessage, res: http.ServerResponse): void {
    const { queue } = this.deps;
    queue.markPoll();
    req.resume();
    // A newer poll replaces any older one: answer those empty first.
    for (const w of [...this.waiters]) w.finish(false);
    const now = queue.take();
    if (now.length > 0) return send(res, 200, { commands: now });

    let timer: NodeJS.Timeout | null = null;
    const waiter: Waiter = {
      res,
      finish: (withCommands) => {
        if (!this.waiters.delete(waiter)) return;
        if (timer) clearTimeout(timer);
        timer = null;
        if (res.writableEnded || res.destroyed) return;
        send(res, 200, { commands: withCommands ? queue.take() : [] }, this.stopping);
      },
    };
    this.waiters.add(waiter);
    timer = setTimeout(() => waiter.finish(true), this.pollMs);
    res.on('close', () => {
      if (timer) clearTimeout(timer);
      timer = null;
      this.waiters.delete(waiter);
    });
  }
}

function send(res: http.ServerResponse, status: number, body: unknown, close = false): void {
  if (res.headersSent || res.writableEnded || res.destroyed) return;
  const text = JSON.stringify(body);
  const headers: http.OutgoingHttpHeaders = {
    'Content-Type': 'application/json',
    'Content-Length': Buffer.byteLength(text),
    'Cache-Control': 'no-store',
  };
  if (close) headers.Connection = 'close';
  res.writeHead(status, headers);
  res.end(text);
}

/**
 * Answers an error. The request body is not read; the connection is closed
 * after the answer so unread bytes can't be parsed as a next request.
 */
function fail(req: http.IncomingMessage, res: http.ServerResponse, status: number, error: string, destroy = false): void {
  if (res.headersSent || res.writableEnded || res.destroyed) {
    if (destroy) req.socket.destroy();
    return;
  }
  send(res, status, { error }, true);
  if (destroy) res.once('finish', () => req.socket.destroy());
}

function readBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const declared = Number(req.headers['content-length']);
    if (Number.isFinite(declared) && declared > EXT_MAX_BODY) {
      req.pause();
      return reject(new TooLarge());
    }
    const chunks: Buffer[] = [];
    let size = 0;
    let done = false;
    const onData = (chunk: Buffer) => {
      if (done) return;
      size += chunk.length;
      if (size > EXT_MAX_BODY) {
        done = true;
        req.off('data', onData);
        req.pause();
        chunks.length = 0;
        return reject(new TooLarge());
      }
      chunks.push(chunk);
    };
    req.on('data', onData);
    req.once('end', () => {
      if (done) return;
      done = true;
      resolve(Buffer.concat(chunks).toString('utf8'));
    });
    req.once('error', (err) => {
      if (done) return;
      done = true;
      reject(err);
    });
  });
}
