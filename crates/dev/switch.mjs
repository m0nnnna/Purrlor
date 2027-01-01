// The day of the switch (docs/switching.md), all of it on this machine: today's Purrlor on a real Matrix server behind
// nginx, someone who has it open, and the rebuilt one taking the address over. Something reads all the while, and
// counts what isn't answered.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs --quick   (both in crates/)
//   npm run build && npm run build:old                          (in apps/web)
//   node crates/dev/switch.mjs
//
// Half a minute. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DOMAIN, PASSWORDS, drop, fill, log, registration, run, stop, volume } from './old.mjs';
import { chromium, freePort, start } from './server.mjs';

const root = join(import.meta.dirname, '../..');
const NGINX = 'nginx:1.30-alpine';
const folder = mkdtempSync(join(tmpdir(), 'purrlor-switch-'));
const [live, copy, web, front] = ['live', 'copy', 'web', 'front'].map((part) => `purrlor-switch-${part}-${process.pid}`);
const docker = (...args) => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const began = Date.now();
const told = (step) => console.log(`${((Date.now() - began) / 1000).toFixed(1).padStart(6)} s  ${step}`);
const until = async (what, done) => {
  for (let tries = 0; !(await done()); tries++) {
    assert(tries < 300, what);
    await wait(100);
  }
};
let server, browser, watching = true;

try {
  // ---- Today: Matrix, the web container and what stands in front, as deploy/setup.sh makes them ----
  volume(live);
  const [atMatrix, atWeb, atFront] = [await freePort(), await freePort(), await freePort()];
  const origin = `http://localhost:${atFront}`;
  const matrix = await run(live, live, atMatrix, Object.entries(PASSWORDS).map(([who, password]) => `users create-user ${who} ${password}`));
  await until('it makes everyone', () => (log(live).match(/Created user/gi) ?? []).length >= Object.keys(PASSWORDS).length);
  // Started once more without that, or it would do it at every start.
  stop(live);
  await run(live, live, atMatrix, []);
  const there = await fill(matrix);

  const site = join(folder, 'site');
  cpSync(join(root, 'apps/web/dist'), site, { recursive: true });
  cpSync(join(root, 'apps/web/dist-old'), join(site, 'old'), { recursive: true });
  // The image makes it one that runs.
  const begin = join(folder, 'config.sh');
  writeFileSync(begin, readFileSync(join(root, 'apps/web/deploy/40-purrlor-config.sh')), { mode: 0o755 });
  docker('run', '-d', '--name', web, '-p', `127.0.0.1:${atWeb}:80`, '-e', `PURRLOR_HOMESERVER_URL=${origin}`, '-e', 'PURRLOR_MOVING=on',
    '-v', `${site}:/usr/share/nginx/html`, '-v', `${join(root, 'apps/web/deploy/nginx.conf')}:/etc/nginx/conf.d/default.conf:ro`,
    '-v', `${join(root, 'apps/web/deploy/security-headers.conf')}:/etc/nginx/purrlor/security-headers.conf:ro`,
    '-v', `${begin}:/docker-entrypoint.d/40-purrlor-config.sh:ro`, NGINX);

  const settings = join(folder, 'front');
  mkdirSync(settings);
  // Matrix has an address of its own in earnest. Here it shares the one, since the app may only talk to others over https.
  const stands = ({ closed, next }) => {
    cpSync(join(root, 'crates/deploy/old/closing.conf'), join(settings, 'purrlor-closing.conf'));
    cpSync(join(root, 'crates/deploy/old/closed.conf'), join(settings, 'purrlor-closed.conf'));
    writeFileSync(join(settings, 'purrlor-beside.conf'), readFileSync(join(root, 'crates/deploy/old/beside.conf'), 'utf8').replaceAll('127.0.0.1:8080', `127.0.0.1:${atWeb}`));
    writeFileSync(join(settings, 'nginx.conf'), `events {}
http {
  include /etc/nginx/purrlor/purrlor-closing.conf;
  map $http_upgrade $purrlor_connection { default upgrade; '' ''; }
  server {
    listen 127.0.0.1:${atFront};
    client_max_body_size 100M;
    ${closed ? 'include /etc/nginx/purrlor/purrlor-closed.conf;' : ''}
    location /_matrix/ { proxy_pass http://127.0.0.1:${atMatrix}; proxy_read_timeout 1h; }
    ${next ? 'include /etc/nginx/purrlor/purrlor-beside.conf;' : ''}
    location / {
      proxy_pass http://127.0.0.1:${next ? new URL(server.origin).port : atWeb};
      proxy_http_version 1.1;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
      proxy_set_header Upgrade $http_upgrade;
      proxy_set_header Connection $purrlor_connection;
    }
  }
}
`.replaceAll('/etc/nginx/purrlor/', '/purrlor/'));
  };
  const reload = () => {
    docker('exec', front, 'nginx', '-t', '-c', '/purrlor/nginx.conf');
    docker('exec', front, 'nginx', '-c', '/purrlor/nginx.conf', '-s', 'reload');
  };
  stands({});
  docker('run', '-d', '--name', front, '--network', 'host', '-v', `${settings}:/purrlor`, NGINX, 'nginx', '-c', '/purrlor/nginx.conf', '-g', 'daemon off;');
  await until('the old one is there', () => fetch(`${origin}/config.json`).then((answer) => answer.ok, () => false));
  told('the old Purrlor runs');

  // ---- Someone who uses it, and keeps it open ----
  browser = await chromium.launch();
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'dark' });
  const page = await context.newPage();
  page.setDefaultTimeout(20_000);
  const role = (name) => page.locator(`[data-nu-role="${name}"]`);
  const shot = (what) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `switch-${what}.png`) });
  await page.goto(origin);
  await page.getByLabel('Username').fill('luna');
  await page.getByLabel('Password').fill(PASSWORDS.luna);
  await page.getByRole('button', { name: 'Log in' }).click();
  await role('server-rail-chat').click();
  await role('channel-list-item').filter({ hasText: 'Mochi' }).getByText('Mochi', { exact: false }).first().click();
  const say = async (text) => {
    await role('composer-input').fill(text);
    await role('composer-input').press('Enter');
    await role('timeline-message').filter({ hasText: text }).waitFor();
  };
  await say('the fish is under the sofa');
  told('someone is signed in and writes in an encrypted DM');

  // ---- From here on, whoever only reads must not notice ----
  const gaps = { page: [0, 0], messages: [0, 0] };
  const watcher = (what, path) => (async () => {
    let since = 0;
    while (watching) {
      // A reload of nginx closes connections it keeps open, and a browser then asks once more on a new one.
      const ask = () => fetch(origin + path, { signal: AbortSignal.timeout(5000) }).then(async (answer) => (await answer.arrayBuffer(), answer.ok));
      const fine = await ask().catch(ask).catch(() => false);
      if (fine) since = 0;
      else {
        since ||= Date.now();
        gaps[what] = [gaps[what][0] + 1, Math.max(gaps[what][1], Date.now() - since + 50)];
      }
      await wait(50);
    }
  })();
  const watchers = [watcher('page', '/'), watcher('messages', '/_matrix/client/versions')];

  // 1. Closed for writing.
  stands({ closed: true });
  reload();
  await until('nothing can be written', async () => (await fetch(`${origin}/_matrix/client/v3/rooms/x/send/m.room.message/1`, { method: 'PUT', body: '{}' })).status === 403);
  told('closed for writing');

  // 2. A backup, as `purrlor backup` makes it: stopped only while the copy is taken.
  const script = readFileSync(join(root, 'deploy/purrlor'), 'utf8');
  const freeze = script.match(/MATRIX_FREEZE <<'SH' \|\| true\n([\s\S]*?)\nSH\n/)[1];
  const thaw = script.match(/^MATRIX_THAW='(.*)'$/m)[1];
  docker('stop', live);
  const stoppedAt = Date.now();
  docker('run', '--rm', '--volumes-from', live, 'postgres:18-alpine', 'sh', '-c', freeze);
  docker('start', live);
  await until('it runs again', () => fetch(`${matrix}/_matrix/client/versions`).then((answer) => answer.ok, () => false));
  told(`backed up; Matrix was away for ${((Date.now() - stoppedAt) / 1000).toFixed(1)} s`);
  volume(copy);
  docker('run', '--rm', '--volumes-from', live, '-v', `${copy}:/copy`, 'postgres:18-alpine', 'sh', '-c', 'tar -czhf - -C /var/lib/continuwuity/.purrlor-snapshot . | tar -xz -C /copy');
  docker('run', '--rm', '--volumes-from', live, 'postgres:18-alpine', 'sh', '-c', `${thaw}; ! ls -A /var/lib/continuwuity | grep -q snapshot`);

  // 3. Brought over, and the rebuilt one takes the address.
  const token = randomBytes(24).toString('hex');
  const atCopy = await run(copy, copy, await freePort(), [registration(token), 'users list-users --show-deactivated']);
  let names = [];
  await until('the copy says who is there', () => {
    const said = log(copy);
    names = said.includes('local user account') ? [...new Set(said.slice(said.indexOf('local user account')).match(/^@\S+(?=\s*$)/gm) ?? [])].filter((who) => !/^@(conduit|purrlor-import):/.test(who)) : [];
    return names.length;
  });
  const people = join(folder, 'people');
  writeFileSync(people, names.join('\n'));
  server = await start('switch', { PURRLOR_DOMAIN: 'cats.test', PURRLOR_ORIGIN: origin, PURRLOR_OLD_NAME: DOMAIN, PURRLOR_OLD_APP: 'on', PURRLOR_OLD_SERVER: atCopy, PURRLOR_OLD_TOKEN: token, PURRLOR_WEB: join(root, 'crates/target/web') });
  await server.down();
  server.run('import', people, there.kept);
  server.sql('update accounts set welcomed = true');
  await server.up();
  told('imported');
  stands({ closed: true, next: true });
  reload();
  await until('the new one answers', () => fetch(`${origin}/api/v1/server`).then((answer) => answer.json()).then((about) => about.old_app === true, () => false));
  told('switched');

  // ---- What they notice ----
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  const notice = role('modal').filter({ hasText: 'Purrlor has a new version' });
  await notice.waitFor();
  await shot('open-page');
  await notice.getByRole('link', { name: 'Swap to the latest version' }).click();
  await page.getByText("You're signed in, as you were in the old Purrlor.").waitFor();
  await page.waitForTimeout(500);
  await shot('new');
  await page.getByRole('link', { name: 'Bring them over' }).click();
  await role('old-version-bar').waitFor();
  await role('your-data-move-start').click();
  // One message there is made up, and nobody can read it. So it says that first, rather than going on by itself.
  await role('your-data-move-on').click();
  await page.waitForURL(`${origin}/old-messages`);
  await page.getByText('All your old messages are here.', { exact: true }).waitFor();
  await page.locator('.channel.dm button', { hasText: 'Mochi' }).click();
  await page.locator('.piece', { hasText: 'the fish is under the sofa' }).waitFor();
  await page.locator('.piece', { hasText: 'have you seen the fish?' }).waitFor();
  await shot('messages');
  told('the open page leads over, signs in by itself, and the DM comes along');

  // Moved once more: what is here already isn't there twice.
  const moved = () => server.sql('select count(*) from old_messages');
  const before = moved();
  await page.goto(`${origin}/old/?move`);
  await role('your-data-move-start').click();
  await role('your-data-move-on').click();
  await page.waitForURL(`${origin}/old-messages`);
  await page.getByText('All your old messages are here.', { exact: true }).waitFor();
  assert.equal(await page.locator('.channel.dm button', { hasText: 'Mochi' }).count(), 1);
  await page.locator('.channel.dm button', { hasText: 'Mochi' }).click();
  await page.locator('.piece', { hasText: 'the fish is under the sofa' }).waitFor();
  assert.equal(await page.locator('.piece .line', { hasText: 'the fish is under the sofa' }).count(), 1);
  assert.equal(moved(), before);
  told('moving them again leaves one copy');

  // Back to the old one to look something up, and over again.
  await page.getByRole('button', { name: 'You and your settings' }).click();
  await page.getByRole('link', { name: 'The old Purrlor' }).click();
  await role('old-version-bar').waitFor();
  await role('server-rail-chat').click();
  await role('channel-list-item').filter({ hasText: 'Mochi' }).getByText('Mochi', { exact: false }).first().click();
  await role('timeline-message').filter({ hasText: 'the fish is under the sofa' }).waitFor();
  await role('old-version-notice').last().waitFor();
  assert.equal(await role('composer-input').count(), 0);
  await shot('old');
  await role('old-version-bar-swap').click();
  await page.locator('.shell').waitFor();
  // Its page of before is gone from the browser: a reload anywhere is the new one.
  await page.goto(`${origin}/dms`);
  await page.locator('.shell').waitFor();
  told('one can go back and forth');

  const status = async (path, method = 'GET') => (await fetch(origin + path, { method })).status;
  assert.equal(await status('/api/livekit/token', 'POST'), 403, 'no calls over there');
  assert.equal(await status('/api/public/streams', 'POST'), 403, 'nor streams');
  assert.equal(await status('/api/public/peers'), 502, 'reading goes to its token server, which isn\'t part of this');
  assert.equal(await status('/api/public/watch/catalogue', 'POST'), 502);
  watching = false;
  await Promise.all(watchers);
  console.log(`         not answered: the page ${gaps.page[0]} times, messages ${gaps.messages[0]} times, for ${(gaps.messages[1] / 1000).toFixed(1)} s at most`);
  assert.equal(gaps.page[0], 0, 'the address always answered');
  assert(gaps.messages[1] < 15_000, 'Matrix was only away while it was copied');
  told('done');
} catch (error) {
  for (const page of browser?.contexts().flatMap((context) => context.pages()) ?? []) if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, 'switch-failed.png') });
  for (const one of [web, front, live]) try { console.log(`${one}:\n${log(one).slice(-1200)}`); } catch { /* it isn't there */ }
  throw error;
} finally {
  watching = false;
  await browser?.close();
  await server?.drop();
  drop(web, web);
  drop(front, front);
  drop(live, live);
  drop(copy, copy);
  // The web container wrote in there as root.
  try { docker('run', '--rm', '-v', `${folder}:/gone`, 'postgres:18-alpine', 'sh', '-c', 'rm -rf /gone/*'); } catch { /* nothing to delete */ }
  rmSync(folder, { recursive: true, force: true });
}
