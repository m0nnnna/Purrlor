/* global process, console, performance, document, requestAnimationFrame, window */
/**
 * Times today's app (the production build in dist/) on the account seed.mjs made, against the
 * rebuild's speed targets. `node perf/baseline.mjs [scenario…]`; prints JSON.
 * The build is served gzipped at nginx's default level, as deploy/nginx.conf does.
 */
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { extname, join } from 'node:path';
import { gzipSync } from 'node:zlib';
import { chromium } from '@playwright/test';

const seed = JSON.parse(await readFile(new URL('./seed.json', import.meta.url)));
const dist = new URL('../dist/', import.meta.url).pathname;
const PORT = 4183;
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm', '.json': 'application/json', '.svg': 'image/svg+xml' };
const files = new Map();
const server = createServer(async (req, res) => {
  const path = new URL(req.url, 'http://x').pathname;
  if (path === '/config.json') return res.setHeader('Content-Type', 'application/json').end(JSON.stringify({ homeserver: seed.homeserver }));
  const name = extname(path) ? path : '/index.html';
  if (!files.has(name)) {
    const raw = await readFile(join(dist, name)).catch(() => undefined);
    files.set(name, raw && { type: TYPES[extname(name)], body: TYPES[extname(name)] ? gzipSync(raw, { level: 1 }) : raw });
  }
  const file = files.get(name);
  if (!file) return res.writeHead(404).end();
  if (file.type) res.setHeader('Content-Type', file.type).setHeader('Content-Encoding', 'gzip');
  if (name.startsWith('/assets/')) res.setHeader('Cache-Control', 'public, max-age=31536000, immutable');
  res.end(file.body);
}).listen(PORT, '127.0.0.1');

const browser = await chromium.launch();
const role = (page, name) => page.locator(`[data-nu-role="${name}"]`);
const shown = (locator) => locator.first().waitFor({ state: 'visible', timeout: 120_000 });
const ms = (from) => Math.round(performance.now() - from);
const api = (who, method, path, body) =>
  fetch(`${seed.homeserver}/_matrix/client/v3${path}`, {
    method,
    headers: { Authorization: `Bearer ${who.accessToken}`, 'Content-Type': 'application/json' },
    body: body && JSON.stringify(body),
  }).then((r) => r.json());
let txn = 0;
const say = (who, room, body) =>
  api(who, 'PUT', `/rooms/${encodeURIComponent(room)}/send/m.room.message/b${process.pid}-${Date.now()}-${(txn += 1)}`, { msgtype: 'm.text', body });

async function signIn(page, who = seed.reader) {
  await page.goto(`http://127.0.0.1:${PORT}/`);
  await page.getByLabel('Username').fill(who.localpart);
  await page.getByLabel('Password').fill(who.password);
  const from = performance.now();
  await page.getByRole('button', { name: 'Log in' }).click();
  await shown(role(page, 'server-rail').or(role(page, 'mobile-tabs')).filter({ visible: true }));
  return ms(from);
}
async function openSpace(page, name) {
  await role(page, 'server-rail-chat').click();
  await shown(role(page, 'chat-back').or(role(page, 'chat-spaces')));
  if (await role(page, 'chat-back').isVisible()) await role(page, 'chat-back').click();
  await page.locator(`[data-nu-role="chat-space"][aria-label="${name}"]`).click();
}
const channel = (page, name) => role(page, 'channel-list-item').getByText(name, { exact: true });
const fresh = async (options = {}) => {
  const context = await browser.newContext(options);
  return { context, page: await context.newPage() };
};
const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];

const scenarios = {
  /** A mid-range phone on 4G: 4x slower processor, 10 Mbit/s down, 3 up, 100 ms round trip. */
  async firstVisit() {
    const { context, page } = await fresh({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    const cdp = await context.newCDPSession(page);
    await cdp.send('Network.enable');
    await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 100, downloadThroughput: 1.25e6, uploadThroughput: 375e3 });
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: 4 });
    let bytes = 0;
    cdp.on('Network.loadingFinished', (e) => (bytes += e.encodedDataLength));
    const from = performance.now();
    await page.goto(`http://127.0.0.1:${PORT}/`);
    await shown(page.getByLabel('Username'));
    const loginScreen = ms(from);
    const signInMs = await signIn(page);
    await page.waitForTimeout(1000);
    await context.close();
    return { loginScreenMs: loginScreen, signInToUsableMs: signInMs, totalMs: loginScreen + signInMs, downloadedMB: +(bytes / 1e6).toFixed(2) };
  },
  /** Everything a desktop does once signed in, in one session. */
  async session() {
    const { context, page } = await fresh({ viewport: { width: 1400, height: 900 } });
    const signInMs = await signIn(page);
    const [a, b] = [seed.spaces[1].channels[0].name, seed.spaces[1].channels[1].name];
    await openSpace(page, seed.spaces[1].name);
    for (const name of [a, b]) {
      await channel(page, name).click();
      await shown(role(page, 'timeline-message'));
      await page.waitForTimeout(1500);
    }
    // Switching between two channels already seen: click to the other one's newest message drawn.
    const switches = await page.evaluate(
      async ([first, second]) => {
        const row = (name) => [...document.querySelectorAll('[data-nu-role="channel-list-item"]')].find((el) => el.textContent.includes(name));
        const times = [];
        for (let i = 0; i < 10; i += 1) {
          const before = document.querySelector('[data-nu-role="timeline-message"]');
          const target = row(i % 2 ? second : first);
          const from = performance.now();
          (target.querySelector('button') ?? target).click();
          await new Promise((done) => {
            const look = () => {
              const now = document.querySelector('[data-nu-role="timeline-message"]');
              if (now && now !== before) requestAnimationFrame(() => done());
              else requestAnimationFrame(look);
            };
            look();
          });
          times.push(Math.round(performance.now() - from));
          await new Promise((done) => setTimeout(done, 400));
        }
        return times;
      },
      [a, b]
    );
    // Sent by another account, seen here.
    const open = seed.spaces[1].channels[1];
    const arrivals = [];
    for (let i = 0; i < 8; i += 1) {
      const text = `arrival ${process.pid} ${i}`;
      const from = performance.now();
      const seen = page.getByText(text, { exact: true }).first().waitFor({ timeout: 20_000 });
      await say(seed.talkers[0], open.id, text);
      await seen;
      arrivals.push(ms(from));
    }
    const heapMB = await page.evaluate(() => Math.round(performance.memory.usedJSHeapSize / 1e6));
    // Reopening the app.
    const reopens = [];
    for (let i = 0; i < 3; i += 1) {
      await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
      await page.waitForTimeout(1500);
      const from = performance.now();
      await page.reload();
      await shown(role(page, 'server-rail'));
      const usable = ms(from);
      await openSpace(page, seed.spaces[1].name);
      await channel(page, b).click();
      await shown(role(page, 'timeline-message'));
      reopens.push({ usable, lastChannel: ms(from) });
      await page.waitForTimeout(1500);
    }
    await context.close();
    return {
      signInMs,
      switchMs: { median: median(switches), worst: Math.max(...switches), all: switches },
      arrivalMs: { median: median(arrivals), worst: Math.max(...arrivals) },
      heapMB,
      reopenUsableMs: median(reopens.map((r) => r.usable)),
      reopenLastChannelMs: median(reopens.map((r) => r.lastChannel)),
    };
  },
  /** Away while 2,000 messages arrive in 100 channels, then back: until the newest of them shows. */
  async catchUp() {
    const { context, page } = await fresh({ viewport: { width: 1400, height: 900 } });
    await signIn(page);
    await openSpace(page, seed.spaces[2].name);
    const watched = seed.spaces[2].channels[0];
    await channel(page, watched.name).click();
    await shown(role(page, 'timeline-message'));
    await page.waitForTimeout(2000);
    await context.setOffline(true);
    const rooms = seed.spaces.flatMap((s) => s.channels).filter((c) => c !== seed.big && c !== watched).slice(0, 100);
    await Promise.all(rooms.map(async (room) => { for (let i = 0; i < 20; i += 1) await say(seed.talkers[i % 2], room.id, `while away ${i}`); }));
    const text = `last while away ${process.pid}`;
    await say(seed.talkers[0], watched.id, text);
    const from = performance.now();
    await context.setOffline(false);
    await page.getByText(text, { exact: true }).first().waitFor({ timeout: 60_000 });
    const result = { catchUpMs: ms(from) };
    await context.close();
    return result;
  },
  /** The feed with nothing kept from before: until posts show, and until it has finished gathering. */
  async feed() {
    const { context, page } = await fresh({ viewport: { width: 1400, height: 900 } });
    await signIn(page);
    await page.waitForTimeout(3000);
    let requests = 0;
    page.on('request', (r) => { if (r.url().includes('/_matrix/')) requests += 1; });
    const from = performance.now();
    await role(page, 'server-rail-global-feed').click();
    await shown(role(page, 'global-feed-post'));
    const firstPostMs = ms(from);
    await role(page, 'global-feed-loading').waitFor({ state: 'detached', timeout: 60_000 }).catch(() => undefined);
    const settledMs = ms(from);
    await page.waitForTimeout(2000);
    await context.close();
    return { firstPostMs, settledMs, requests };
  },
  /** Reading back through the big channel with the wheel for 20 seconds. */
  async scroll() {
    const { context, page } = await fresh({ viewport: { width: 1400, height: 900 } });
    await signIn(page);
    await openSpace(page, seed.spaces[0].name);
    await channel(page, seed.big.name).click();
    await shown(role(page, 'timeline-message'));
    await page.waitForTimeout(5000);
    await role(page, 'timeline').hover();
    await page.evaluate(() => {
      window.frames_ = [];
      let last = performance.now();
      const tick = (now) => { window.frames_.push(now - last); last = now; requestAnimationFrame(tick); };
      requestAnimationFrame(tick);
    });
    const end = performance.now() + 20_000;
    while (performance.now() < end) {
      await page.mouse.wheel(0, -900);
      await page.waitForTimeout(16);
    }
    const result = await page.evaluate(() => {
      const frames = window.frames_.slice(5).sort((x, y) => x - y);
      const at = (p) => Math.round(frames[Math.floor(frames.length * p)] * 10) / 10;
      const total = frames.reduce((x, y) => x + y, 0);
      return {
        framesPerSecond: Math.round((frames.length / total) * 1000),
        droppedPercent: Math.round((1 - frames.length / (total / (1000 / 60))) * 1000) / 10,
        p50: at(0.5), p95: at(0.95), p99: at(0.99), worst: Math.round(frames.at(-1)),
        rowsInPage: document.querySelectorAll('[data-nu-role="timeline-message"]').length,
      };
    });
    await context.close();
    return result;
  },
};

const wanted = process.argv.slice(2);
for (const [name, run] of Object.entries(scenarios)) {
  if (wanted.length && !wanted.includes(name)) continue;
  try {
    console.log(JSON.stringify({ [name]: await run() }));
  } catch (error) {
    console.log(JSON.stringify({ [name]: { failed: String(error).split('\n').slice(0, 3).join(' ') } }));
  }
}
await browser.close();
server.close();
