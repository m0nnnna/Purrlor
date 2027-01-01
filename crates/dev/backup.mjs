// The whole of running a server, for real, in Docker: install it, write something, back it up, wipe it, restore it
// and find it all there again. Everything is its own: a compose project, ports and a folder, and at the end its
// containers and volumes are removed.
//
//   node crates/dev/backup.mjs              (builds the server's image, so the first time takes a while)
//
// Nothing needs root: what would is pointed into the folder, and systemctl and ufw are stand-ins.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { chromium, freePort } from './server.mjs';

const deploy = join(import.meta.dirname, '../deploy');
const project = `purrlor-test-${process.pid}`;
const work = mkdtempSync(join(tmpdir(), 'purrlor-backup-'));
const [bin, stubs, state, units] = ['bin', 'stubs', 'state', 'units'].map((name) => {
  mkdirSync(join(work, name));
  return join(work, name);
});
// The Purrlor before this one is "installed" here.
symlinkSync('/bin/true', join(bin, 'purrlor'));
for (const [name, script] of [['systemctl', 'echo "$*" >> "$STUB_LOG"'], ['ufw', 'echo "Status: inactive"']]) {
  writeFileSync(join(stubs, name), `#!/bin/sh\n${script}\n`);
  chmodSync(join(stubs, name), 0o755);
}
const ports = {};
for (const name of ['PURRLOR_PORT', 'PURRLOR_LIVEKIT_PORT', 'PURRLOR_RTC_TCP', 'PURRLOR_RTC_UDP', 'PURRLOR_RTMP_PORT', 'PURRLOR_WEBRTC_PORT', 'PURRLOR_HTTP_PORT', 'PURRLOR_HTTPS_PORT']) ports[name] = await freePort();
const origin = `http://localhost:${ports.PURRLOR_PORT}`;
const envFile = join(work, '.env');
// Ports and the address are there before setup, which keeps what it finds.
writeFileSync(envFile, `${Object.entries(ports).map(([key, value]) => `${key}=${value}`).join('\n')}\nPURRLOR_ORIGIN=${origin}\nPURRLOR_BUILD_JOBS=5\n`);
const env = {
  ...process.env, PATH: `${stubs}:${process.env.PATH}`, STUB_LOG: join(work, 'systemctl.log'), COMPOSE_PROJECT_NAME: project,
  PURRLOR_ENV_FILE: envFile, PURRLOR_BACKUP_DIR: join(work, 'backups'), PURRLOR_STATE_DIR: state, PURRLOR_SYSTEMD_DIR: units, PURRLOR_CRON_D: join(work, 'no-cron'), PURRLOR_BIN_DIR: bin, PURRLOR_NO_ROOT: '1', PURRLOR_CUSTOM_DIR: join(work, 'custom'),
};
// Nothing from this shell may stand in for a setting.
for (const name of Object.keys(env)) if (/^(DATABASE_URL|POSTGRES_PASSWORD)$/.test(name)) delete env[name];

const run = (program, args, more = {}) => {
  const done = spawnSync(program, args, { env: { ...env, ...more.env }, input: more.input ?? '', encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  if (process.env.LOUD) process.stdout.write(done.stdout + done.stderr);
  if (!more.fails) assert.equal(done.status, 0, `${program} ${args.join(' ')}\n${done.stdout.slice(-4000)}\n${done.stderr.slice(-4000)}`);
  return done.stdout + done.stderr;
};
const purrlor = (args, more) => run(join(bin, 'purrlor-next'), args, more);
const compose = (args) => run('docker', ['compose', '--project-directory', deploy, '-f', join(deploy, 'compose.yml'), '--env-file', envFile, ...args]);
const say = (text) => console.log(`ok   ${text}`);
const setting = (key) => readFileSync(envFile, 'utf8').match(new RegExp(`^${key}=(.*)$`, 'm'))?.[1];

function png() {
  const chunk = (kind, data) => {
    const body = Buffer.concat([Buffer.from(kind), data]);
    const [size, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE(crc32(body));
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(64, 0);
  head.writeUInt32BE(64, 4);
  head.set([8, 2], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', deflateSync(Buffer.alloc(64 * 193, 90).map((byte, at) => (at % 193 ? byte : 0)))), chunk('IEND', Buffer.alloc(0))]);
}

const password = 'correct horse battery';
// Never a connection that is kept: the server is stopped and started under them, and while a command runs nothing here
// notices that the other end has closed.
const get = (path) => fetch(new URL(path, origin), { headers: { connection: 'close' } });
let browser;
try {
  const answers = { SETUP_DOMAIN: 'purr.test', SETUP_CHANNEL: 'build', SETUP_HTTPS: 'front', SETUP_CALLS: 'yes', SETUP_STREAMS: 'yes', SETUP_IP: '127.0.0.1', SETUP_SIGN_UP: 'off', SETUP_ADMIN: 'luna', SETUP_ADMIN_PASSWORD: password, SETUP_BACKUPS: 'yes' };
  const installed = run('bash', [join(deploy, 'setup.sh')], { env: answers });
  assert.match(installed, /command is purrlor-next/);
  assert.equal(readFileSync(join(bin, 'purrlor')).length > 0, true, 'the other one is as it was');
  assert.equal(statSync(envFile).mode & 0o777, 0o600);
  assert.ok(existsSync(join(units, 'purrlor-next-backup.timer')));
  assert.ok(!installed.includes(password) && !installed.includes(setting('POSTGRES_PASSWORD')), 'no secret is printed');
  say('installed beside another purrlor');

  // The server's own terms, which another user than the one who writes them has to be able to read.
  const terms = async () => (await get('/terms.html')).text();
  assert.match(installed, /Terms of Service are still the sample/);
  assert.match(await terms(), /still using the sample terms/);
  writeFileSync(join(env.PURRLOR_CUSTOM_DIR, 'terms.html'), '<main>Be kind to cats</main>');
  assert.equal(await terms(), '<main>Be kind to cats</main>');
  say('terms of its own, at once');

  const secrets = ['POSTGRES_PASSWORD', 'PURRLOR_LIVEKIT_SECRET', 'PURRLOR_MEDIAMTX_SECRET'].map(setting);
  assert.ok(secrets.every((secret) => secret?.length === 64));
  const again = run('bash', [join(deploy, 'setup.sh')], { env: { SETUP_BACKUPS: 'no' } });
  assert.match(again, /there is one already/);
  assert.deepEqual(['POSTGRES_PASSWORD', 'PURRLOR_LIVEKIT_SECRET', 'PURRLOR_MEDIAMTX_SECRET'].map(setting), secrets);
  say('set up again: the same secrets, no second admin');

  // Something written, the way a person would.
  browser = await chromium.launch();
  const signIn = async () => {
    const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 } })).newPage();
    page.setDefaultTimeout(15000);
    await page.goto(origin);
    await page.getByLabel('Name', { exact: true }).fill('luna');
    await page.getByLabel('Password', { exact: true }).fill(password);
    await page.getByRole('button', { name: 'Sign in', exact: true }).click();
    await page.locator('.shell').waitFor();
    return page;
  };
  let page = await signIn();
  await page.goto(`${origin}/following`);
  const chooser = page.waitForEvent('filechooser');
  await page.getByRole('button', { name: 'Add pictures or videos', exact: true }).click();
  await (await chooser).setFiles({ name: 'moon.png', mimeType: 'image/png', buffer: png() });
  await page.locator('.chosen li small').waitFor();
  const writer = page.locator('.column > .writer');
  await writer.getByLabel('Who sees it').selectOption({ label: 'Everyone' });
  await writer.locator('textarea').fill('Kept through everything');
  await writer.getByRole('button', { name: 'Post', exact: true }).click();
  await page.locator('article.post:not(.unsent) .files img').waitFor();

  const feed = async () => (await get('/api/v1/public/feed')).json();
  const picture = async () => {
    const found = await feed();
    assert.equal(found.posts.length, 1);
    const [first] = found.files.addresses;
    assert.ok(first, 'the picture has an address');
    const answer = await get(`/media/${first.media}?${first.query}`);
    return { text: found.posts[0].text, status: answer.status, bytes: (await answer.arrayBuffer()).byteLength };
  };
  const before = await picture();
  assert.deepEqual([before.text, before.status, before.bytes > 0], ['Kept through everything', 200, true]);
  purrlor(['user', 'add', 'pepper'], { input: `${password}\n` });
  purrlor(['pages', 'hide', 'pepper', '--reason', 'asked to', '--yes']);
  say('something written, and a second person');

  assert.match(purrlor(['status']), /people +2/);
  const made = purrlor(['backup']);
  const file = made.match(/Saved (\S+\.tar\.gz)/)[1];
  assert.equal(statSync(file).mode & 0o777, 0o600);
  const inside = execFileSync('tar', ['-tzf', file], { encoding: 'utf8' });
  for (const part of ['env', 'database.dump', 'keys.tar', 'media.tar', 'MANIFEST', 'SHA256SUMS']) assert.ok(inside.includes(part), `${part} is in it`);
  assert.ok(!inside.includes('recordings.tar'), 'replays only when asked');
  assert.ok(!made.includes(secrets[0]));
  purrlor(['backup', 'run-scheduled']);
  assert.ok(readdirSync(env.PURRLOR_BACKUP_DIR).some((name) => name.startsWith('purrlor-next-auto-')));
  say('backed up, by hand and as the timer does');

  // A damaged one changes nothing.
  const damaged = join(work, 'damaged.tar.gz');
  writeFileSync(damaged, readFileSync(file).subarray(0, 3000));
  assert.match(purrlor(['restore', damaged, '--yes'], { fails: true }), /nothing was changed/);
  assert.equal((await feed()).posts.length, 1);

  // All of it gone: the database, the keys and the files.
  await page.context().close();
  compose(['down', '--volumes']);
  rmSync(env.PURRLOR_CUSTOM_DIR, { recursive: true });
  // Or Docker makes it, as root.
  mkdirSync(env.PURRLOR_CUSTOM_DIR);
  run('docker', ['volume', 'inspect', `${project}_database`], { fails: true });
  compose(['up', '-d', '--wait', 'postgres', 'purrlor']);
  for (let tries = 0; !(await get('/healthz').catch(() => null))?.ok; tries++) {
    assert(tries < 120, 'the empty server starts');
    await new Promise((done) => setTimeout(done, 500));
  }
  assert.equal((await feed()).posts.length, 0, 'empty');
  say('wiped');

  const restored = purrlor(['restore', file, '--yes']);
  assert.match(restored, /Saved how things were/);
  assert.deepEqual(await picture(), before);
  assert.equal(await terms(), '<main>Be kind to cats</main>');
  assert.match(purrlor(['pages', 'list']), /pepper/);
  assert.match(purrlor(['audit']), /asked to/);
  assert.match(purrlor(['user', 'list']), /luna[\s\S]*pepper|pepper[\s\S]*luna/);
  page = await signIn();
  await page.goto(`${origin}/following`);
  await page.locator('article.post .files img').waitFor();
  await page.waitForFunction(() => [...document.querySelectorAll('.files img')].every((image) => image.naturalWidth > 0));
  say('restored: the post, its picture, the people, what the admin did, and signing in');

  // Someone signed in is out within seconds of a new password, with the server running.
  const reset = purrlor(['user', 'reset-password', 'luna']);
  assert.match(reset, /[a-z2-9]{16}/);
  await page.getByRole('button', { name: 'Sign in', exact: true }).first().waitFor({ timeout: 15000 });
  say('a new password signs them out at once');

  assert.match(purrlor(['open-signups']), /People can make an account/);
  assert.equal(setting('PURRLOR_SIGN_UP'), 'on');
  purrlor(['status']);
  // The running server looks once a second.
  const open = async () => (await (await get('/api/v1/server')).json()).sign_up;
  for (let tries = 0; !(await open()); tries++) {
    assert(tries < 20, 'the server knows of it');
    await new Promise((done) => setTimeout(done, 250));
  }
  say('sign-ups opened');

  // HTTPS by Caddy, which makes its own certificate for a name nobody else can have.
  writeFileSync(envFile, readFileSync(envFile, 'utf8').replace(/^COMPOSE_PROFILES=(.*)$/m, 'COMPOSE_PROFILES=$1,https\nPURRLOR_SITE=localhost'));
  compose(['up', '-d', 'caddy']);
  let through = '';
  for (let tries = 0; !through.includes('ok'); tries++) {
    assert(tries < 60, `Caddy answers: ${through}`);
    await new Promise((done) => setTimeout(done, 1000));
    through = run('curl', ['-ksS', '--noproxy', '*', `https://localhost:${ports.PURRLOR_HTTPS_PORT}/healthz`], { fails: true });
  }
  say('HTTPS through Caddy');
  assert.match(purrlor(['info']), /HTTPS {6}here/);
} catch (error) {
  // What the server said, before it is all removed.
  if (existsSync(envFile)) console.log(run('docker', ['compose', '--project-directory', deploy, '-f', join(deploy, 'compose.yml'), '--env-file', envFile, 'logs', '--tail', '60', 'purrlor'], { fails: true }));
  throw error;
} finally {
  await browser?.close();
  if (existsSync(envFile)) spawnSync('docker', ['compose', '--project-directory', deploy, '-f', join(deploy, 'compose.yml'), '--env-file', envFile, '--profile', 'https', '--profile', 'calls', '--profile', 'streams', 'down', '--volumes', '--rmi', 'local'], { env, stdio: 'ignore' });
  rmSync(work, { recursive: true, force: true });
}
