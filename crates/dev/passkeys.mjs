// Milestone 1's other gate: one person signs in with a passkey on two devices, in a real browser against the
// real server. Each device is a Chromium profile with a (virtual) passkey device of its own.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server            (in crates/)
//   node crates/dev/passkeys.mjs             (needs apps/web's npm ci, for Playwright)
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const here = import.meta.dirname;
const { chromium } = createRequire(join(here, '../../apps/web/package.json'))('@playwright/test');
const origin = 'http://localhost:18080';
const folder = mkdtempSync(join(tmpdir(), 'purrlor-passkeys-'));
const database = `passkeys_${process.pid}`;
const sql = (text) => execFileSync('docker', ['compose', '-f', join(here, 'compose.yml'), 'exec', '-T', 'postgres', 'psql', '-U', 'postgres', '-qc', text]);
const env = {
  ...process.env,
  DATABASE_URL: `postgres://postgres:purrlor@127.0.0.1:55432/${database}`,
  PURRLOR_DOMAIN: 'localhost', PURRLOR_ORIGIN: origin, PURRLOR_LISTEN: '127.0.0.1:18080',
  PURRLOR_SIGN_UP: 'on', PURRLOR_SECRET_FILE: join(folder, 'secret.key'),
};
const program = join(here, '../target/debug/purrlor-server');

/** A browser profile with a passkey device. `verified` is whether its fingerprint reader knows the person. */
async function device(browser, verified = true) {
  const context = await browser.newContext();
  const page = await context.newPage();
  // The server has no web app yet (R8). Any page of its own will do.
  await page.goto(`${origin}/healthz`);
  const devtools = await context.newCDPSession(page);
  await devtools.send('WebAuthn.enable');
  await devtools.send('WebAuthn.addVirtualAuthenticator', {
    options: { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: verified, automaticPresenceSimulation: true },
  });
  const post = (path, body, method = 'POST') => page.evaluate(async ([path, body, method]) => {
    const answer = await fetch(`/api/v1/auth/${path}`, { method, headers: { 'content-type': 'application/json' }, body: body && JSON.stringify(body) });
    return { status: answer.status, ...(await answer.json().catch(() => ({}))) };
  }, [path, body, method]);
  const passkey = (kind, options) => page.evaluate(async ([kind, options]) => {
    const parse = kind === 'create' ? 'parseCreationOptionsFromJSON' : 'parseRequestOptionsFromJSON';
    return (await navigator.credentials[kind]({ publicKey: PublicKeyCredential[parse](options) })).toJSON();
  }, [kind, options]);
  return {
    post,
    me: () => post('me', undefined, 'GET'),
    async add(name) {
      const { ticket, options } = await post('passkeys/start');
      return post('passkeys/finish', { ticket, name, credential: await passkey('create', options) });
    },
    /** Signs in with nothing typed. */
    async signIn(change = (options) => options) {
      const { ticket, options } = await post('passkey/start', {});
      return post('passkey/finish', { ticket, app: 'web', credential: await passkey('get', change(options)) });
    },
    /** What the live connection says first, signed in by the cookie alone. */
    live: () => page.evaluate(() => new Promise((done, failed) => {
      const socket = new WebSocket('/api/v1/live');
      const text = (value) => [0x60 + value.length, ...new TextEncoder().encode(value)];
      socket.binaryType = 'arraybuffer';
      socket.onopen = () => socket.send(new Uint8Array([0xa3, ...text('t'), ...text('hello'), ...text('protocol'), 1, ...text('app'), ...text('web')]));
      socket.onmessage = ({ data }) => { socket.close(); done(new TextDecoder().decode(data)); };
      socket.onerror = failed;
    })),
    cookies: () => page.evaluate(() => document.cookie),
  };
}

sql(`create database ${database}`);
const server = spawn(program, { env, stdio: ['ignore', 'inherit', 'inherit'] });
let browser;
try {
  for (let tries = 0; !(await fetch(`${origin}/healthz`).catch(() => null))?.ok; tries++) {
    assert(tries < 100, 'the server starts');
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.equal(statSync(env.PURRLOR_SECRET_FILE).mode & 0o777, 0o600, 'only the server reads its key');
  browser = await chromium.launch();
  const [phone, laptop, stranger] = [await device(browser), await device(browser), await device(browser, false)];
  const password = 'correct horse battery';

  assert.equal((await phone.post('sign-up', { name: 'mochi', password, app: 'web' })).status, 200);
  const { recovery_codes: codes } = await phone.add('phone');
  assert.equal(codes.length, 10);

  // The laptop has no passkey yet: password, then a recovery code, then one of its own.
  const half = await laptop.post('login', { name: 'mochi', password, app: 'web' });
  assert.deepEqual(half.second, ['passkey', 'recovery']);
  assert.equal((await laptop.me()).status, 401, 'a password alone is not signed in');
  assert.equal((await laptop.post('second', { ticket: half.ticket, code: codes[0], app: 'web' })).status, 200);
  assert.equal((await laptop.add('laptop')).status, 200);

  for (const [name, one] of Object.entries({ phone, laptop })) {
    assert.equal((await one.post('logout')).status, 204);
    assert.equal((await one.me()).status, 401);
    assert.equal((await one.signIn()).status, 200, `${name} signs in with its passkey`);
    const me = await one.me();
    assert.equal(me.name, '@mochi:localhost');
    assert.deepEqual(me.passkeys.map((key) => key.name), ['phone', 'laptop']);
    assert.match(await one.live(), /welcome/);
    assert.equal(await one.cookies(), '', 'scripts never see the session');
    console.log(`${name}: signed in with its passkey, and live`);
  }

  // A stolen device whose owner isn't there. The page asks it not to check; the server still wants to know.
  await stranger.post('sign-up', { name: 'luna', password, app: 'web' });
  await assert.rejects(stranger.add('unverified'), /NotAllowedError/);
  assert.equal((await laptop.signIn((options) => ({ ...options, challenge: 'AAAA' }))).status, 401, 'an answer to another question');

  execFileSync(program, ['admin', 'mochi'], { env });
  assert.equal((await phone.me()).admin, true);
  const closed = new Promise((done) => server.once('exit', done));
  server.kill('SIGTERM');
  assert.equal(await closed, 0, 'it closes cleanly');
  console.log('passkeys: all good');
} finally {
  await browser?.close();
  server.kill();
  sql(`drop database if exists ${database} with (force)`);
  rmSync(folder, { recursive: true });
}
