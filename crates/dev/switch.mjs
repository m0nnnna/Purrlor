// The day of the switch (docs/switching.md), all of it on this machine and with the real scripts: today's Purrlor on a
// real Matrix server behind the nginx that deploy/setup.sh writes, someone who has it open, and the rebuilt one, which
// crates/deploy/setup.sh installs beside it, crates/deploy/import.sh fills twice and crates/deploy/old/nginx.sh puts at the
// address. Something reads all the while, and counts what isn't answered. Then the way back.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs --quick   (both in crates/)
//   npm run build && npm run build:old                          (in apps/web)
//   node crates/dev/switch.mjs
//
// Two minutes. SHOTS=folder keeps pictures. ALPINE=1 runs the scripts in Alpine, whose sh, sed and the like are others.
// It takes the addresses 127.0.0.77 (nginx) and 127.0.0.78 (today's machine, as nginx sees it), and installs the server that
// was built here, in an image of this system, rather than building one: that is dev/backup.mjs.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { Agent, request } from 'node:https';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DOMAIN, PASSWORDS, drop, fill, log, run, stop, volume } from './old.mjs';
import { chromium, freePort } from './server.mjs';

const root = join(import.meta.dirname, '../..');
const NGINX = 'nginx:1.30-alpine';
const [FRONT, TODAY] = ['127.0.0.77', '127.0.0.78'];
// What people open, the Matrix server's name, where the new one is tried, and both servers' calls.
const [APP, MATRIX, TRIAL, CALLS, OLD_CALLS] = ['cats.test', 'matrix.cats.test', 'new.cats.test', 'calls.cats.test', 'livekit.cats.test'];
const folder = mkdtempSync(join(tmpdir(), 'purrlor-switch-'));
const [live, web, front, standing] = ['live', 'web', 'front', 'standing'].map((part) => `purrlor-switch-${part}-${process.pid}`);
const project = `purrlor-switch-${process.pid}`;
const docker = (...args) => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 64 * 1024 * 1024 }).trim();
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const began = Date.now();
const told = (step) => console.log(`${((Date.now() - began) / 1000).toFixed(1).padStart(6)} s  ${step}`);
const until = async (what, done) => {
  for (let tries = 0; !(await done()); tries++) {
    assert(tries < 300, what);
    await wait(100);
  }
};
// Asks nginx for a name that only exists here. A new connection each time, since nginx closes old ones when it reloads.
const ask = (host, path, { method = 'GET', body, headers = {} } = {}) => new Promise((done, failed) => {
  const asked = request({ host: FRONT, servername: host, path, method, rejectUnauthorized: false, agent: new Agent(), headers: { host, ...(body && { 'content-length': Buffer.byteLength(body) }), ...headers } }, (answer) => {
    const parts = [];
    answer.on('data', (part) => parts.push(part)).on('error', failed).on('end', () => {
      const text = Buffer.concat(parts).toString();
      done({ status: answer.statusCode, ok: answer.statusCode < 300, headers: answer.headers, text, json: () => JSON.parse(text) });
    });
  }).on('error', failed);
  asked.setTimeout(5000, () => asked.destroy(new Error('no answer')));
  asked.end(body);
});
const fine = (host, path) => ask(host, path).then((answer) => answer.ok, () => false);
// Only what its name says: writes that reached today's token server. It has nothing for anyone. That the answer is its own
// shows in a header.
const wrote = [];
const tokens = createServer((asked, answer) => {
  // Asking for the catalogue and saying what went wrong in a browser writes nothing.
  if (asked.method !== 'GET' && !/watch\/(catalogue|play)|client-errors|embeds/.test(asked.url)) wrote.push(`${asked.method} ${asked.url}`);
  answer.writeHead(404, { 'x-from': 'the old one', 'content-type': 'application/json' }).end('{"error":"not here"}');
});
const here = join(folder, 'server');
const deploy = join(here, 'crates/deploy');
let browser, pushed, watching = true;

/** Runs something of crates/deploy, as the docs say it. */
const script = (program, args, more = {}) => {
  const own = {
    COMPOSE_PROJECT_NAME: project, PURRLOR_NO_ROOT: '1', PURRLOR_BIN_DIR: join(folder, 'bin'), PURRLOR_STATE_DIR: join(folder, 'state'), PURRLOR_SYSTEMD_DIR: join(folder, 'units'),
    PURRLOR_CRON_D: join(folder, 'no-cron'), PURRLOR_PERIODIC: join(folder, 'no-periodic'), ...more,
  };
  const done = process.env.ALPINE
    ? spawnSync('docker', ['run', '--rm', '--network', 'host', '-v', '/var/run/docker.sock:/var/run/docker.sock', '-v', `${folder}:${folder}`, '-w', deploy,
      ...Object.entries(own).flatMap(([key, value]) => ['-e', `${key}=${value}`]), 'purrlor-dev-alpine', program, ...args], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 })
    : spawnSync(program, args, { cwd: deploy, env: { PATH: process.env.PATH, HOME: process.env.HOME, ...own }, input: '', encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  // There it was root.
  if (process.env.ALPINE) docker('run', '--rm', '-v', `${here}:/own`, 'postgres:18-alpine', 'chown', '-R', `${process.getuid()}`, '/own');
  if (process.env.LOUD) process.stdout.write(done.stdout + done.stderr);
  if (!more.fails) assert.equal(done.status, 0, `${program} ${args.join(' ')}\n${done.stdout.slice(-5000)}\n${done.stderr.slice(-5000)}`);
  return done.stdout + done.stderr;
};
const purrlor = (args, more) => script(join(folder, 'bin/purrlor-next'), args, more);
const settings = () => Object.fromEntries(readFileSync(join(deploy, '.env'), 'utf8').split('\n').filter((line) => line.includes('=')).map((line) => [line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1)]));
const compose = (...args) => execFileSync('docker', ['compose', '--project-directory', deploy, '-f', join(deploy, 'compose.yml'), '--env-file', join(deploy, '.env'), ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, COMPOSE_PROJECT_NAME: project } }).trim();
const sql = (text) => compose('exec', '-T', 'postgres', 'psql', '-U', 'postgres', '-qAt', '-v', 'ON_ERROR_STOP=1', '-c', text);

/** A folder with an image as push.sh leaves it, of the server that was built here. */
function image(into) {
  const from = join(folder, 'image');
  mkdirSync(from);
  cpSync(join(root, 'crates/target/debug/purrlor-server'), join(from, 'purrlor-server'));
  cpSync(join(root, 'crates/target/web'), join(from, 'web'), { recursive: true });
  const system = Object.fromEntries(readFileSync('/etc/os-release', 'utf8').split('\n').map((line) => line.split('=').map((part) => part.replaceAll('"', ''))));
  // The end of deploy/Dockerfile, on the system that the server was built for.
  const end = readFileSync(join(root, 'crates/deploy/Dockerfile'), 'utf8').split(/^FROM debian:.*$/m)[1]
    .replace('COPY --from=build /src/target/release/purrlor-server', 'COPY purrlor-server').replace('COPY --from=build /web', 'COPY web');
  writeFileSync(join(from, 'Dockerfile'), `FROM ${system.ID}:${system.VERSION_ID}${end}`);
  // Somebody else's image may have that name here. It gets it back.
  try { pushed = docker('image', 'inspect', '-f', '{{.Id}}', 'purrlor-server:pushed'); docker('tag', pushed, `${project}-kept`); } catch { /* there is none */ }
  docker('build', '-q', '--label', 'purrlor.commit=abc', '-t', 'purrlor-server:pushed', from);
  mkdirSync(into);
  execFileSync('sh', ['-c', `docker save purrlor-server:pushed | gzip -1 > '${into}/server.tar.gz'`]);
  docker('rmi', 'purrlor-server:pushed');
  const sum = execFileSync('sha256sum', [join(into, 'server.tar.gz')], { encoding: 'utf8' }).split(' ')[0];
  writeFileSync(join(into, 'image.txt'), `commit=abc\nversion=test\nplatform=linux/${process.arch === 'arm64' ? 'arm64' : 'amd64'}\nfile=server.tar.gz\nsha256=${sum}\n`);
  rmSync(from, { recursive: true });
}

try {
  // ---- Today: Matrix, the web container, a token server and what stands in front, as deploy/setup.sh makes them ----
  volume(live);
  const atMatrix = await freePort();
  const origin = `https://${APP}`;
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
  docker('run', '-d', '--name', web, '-p', `${TODAY}:8080:80`, '-e', `PURRLOR_HOMESERVER_URL=https://${MATRIX}`, '-e', 'PURRLOR_MOVING=on',
    '-v', `${site}:/usr/share/nginx/html`, '-v', `${join(root, 'apps/web/deploy/nginx.conf')}:/etc/nginx/conf.d/default.conf:ro`,
    '-v', `${join(root, 'apps/web/deploy/security-headers.conf')}:/etc/nginx/purrlor/security-headers.conf:ro`,
    '-v', `${begin}:/docker-entrypoint.d/40-purrlor-config.sh:ro`, NGINX);
  await new Promise((done, failed) => tokens.on('error', failed).listen(3001, TODAY, done));

  // The very file that it writes, with the addresses that this has here.
  const writes = readFileSync(join(root, 'deploy/setup.sh'), 'utf8').match(/^cat > "\$NGINX_SITE" <<NGINX_EOF\n[\s\S]*?^REDIRECT_EOF$/m)[0];
  const sites = join(folder, 'sites');
  mkdirSync(sites);
  const listens = (text) => text.replaceAll(/listen (\d+)/g, `listen ${FRONT}:$1`);
  execFileSync('bash', ['-euc', writes], { env: { PATH: process.env.PATH, NGINX_SITE: join(sites, 'purrlor.conf'), APP_DOMAIN: APP, MATRIX_DOMAIN: MATRIX, LIVEKIT_DOMAIN: OLD_CALLS, CERT_DIR: '/etc/letsencrypt/live/today', UPSTREAM: TODAY, PROVISION_MATRIX: 'true', MATRIX_DELEGATED: 'false' } });
  const todays = listens(readFileSync(join(sites, 'purrlor.conf'), 'utf8')).replaceAll(`${TODAY}:8008`, `127.0.0.1:${atMatrix}`);
  writeFileSync(join(sites, 'purrlor.conf'), todays);
  const keys = join(folder, 'keys');
  for (const name of ['today', APP, TRIAL, CALLS]) {
    mkdirSync(join(keys, 'live', name), { recursive: true });
    execFileSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', `/CN=${APP}`, '-addext', `subjectAltName=DNS:${APP},DNS:*.${APP}`,
      '-keyout', join(keys, 'live', name, 'privkey.pem'), '-out', join(keys, 'live', name, 'fullchain.pem')], { stdio: 'ignore' });
  }
  const kit = join(deploy, 'switch');
  docker('run', '-d', '--name', front, '--network', 'host', '-v', `${sites}:/etc/nginx/conf.d`, '-v', `${keys}:/etc/letsencrypt:ro`, '-v', `${folder}:${folder}`, NGINX);
  await until('the old one is there', () => fine(APP, '/config.json'));
  await ask(APP, '/api/public/streams/start', { method: 'POST', body: '{}' });
  assert.deepEqual(wrote, ['POST /api/public/streams/start'], 'today one can write');
  told('the old Purrlor runs');

  // ---- The new one, tried beside it ----
  if (process.env.ALPINE) execFileSync('docker', ['build', '-q', '-t', 'purrlor-dev-alpine', '-'], { input: 'FROM alpine:3.23\nRUN apk add -q --no-cache bash git curl openssl docker-cli docker-cli-compose\n', stdio: ['pipe', 'ignore', 'inherit'] });
  // What is committed here or not, without what belongs to a server that somebody runs from this folder.
  mkdirSync(here);
  execFileSync('sh', ['-c', `cd '${root}' && git ls-files -z --cached --others --exclude-standard crates/deploy | xargs -0 tar -cf - | tar -xf - -C '${here}'`]);
  mkdirSync(join(folder, 'units'));
  const drive = join(folder, 'drive');
  image(drive);
  // Its containers say where it is from, and setup.sh looks there.
  mkdirSync(join(folder, 'today/deploy'), { recursive: true });
  writeFileSync(join(folder, 'today/.env'), `PURRLOR_LIVEKIT_URL=wss://${OLD_CALLS}\n`);
  docker('create', '--name', standing, '--label', 'com.docker.compose.service=token-server', '--label', `com.docker.compose.project.config_files=${join(folder, 'today/deploy/docker-compose.yml')}`, '-p', '8180:80', NGINX);
  const answers = { SETUP_IMAGES: drive, SETUP_DOMAIN: APP, SETUP_ORIGIN: TRIAL, SETUP_HTTPS: 'front', SETUP_BIND: '127.0.0.1', SETUP_CALLS: 'yes', SETUP_CALLS_DOMAIN: CALLS, SETUP_STREAMS: 'no', SETUP_IP: '127.0.0.1',
    SETUP_RELAY: 'none', SETUP_BACKUPS: 'no', SETUP_FIREWALL: 'no', SETUP_OLD_AT: TODAY, SETUP_ROOM: 'skip' };
  const refused = script('bash', [join(deploy, 'setup.sh')], { ...answers, SETUP_CALLS_DOMAIN: OLD_CALLS, fails: true });
  assert.match(refused, /is where today's Purrlor has its calls/);
  const installed = script('bash', [join(deploy, 'setup.sh')], answers);
  assert.match(installed, /Today's Purrlor runs here too/);
  assert.match(installed, /None yet\. An account made now would be in the way/);
  assert.equal(settings().PURRLOR_ORIGIN, `https://${TRIAL}`);
  assert.notEqual(settings().PURRLOR_PORT, '8180', 'a port that one of today\'s has, even while it stands still');
  for (const one of ['new.conf', 'trial.conf']) writeFileSync(join(kit, one), listens(readFileSync(join(kit, one), 'utf8')));
  // One step of nginx, on "the machine that nginx is on".
  const step = (...args) => docker('exec', front, 'sh', join(kit, 'nginx.sh'), ...args);
  const prepared = step('prepare', '/etc/nginx/conf.d/purrlor.conf', APP, MATRIX);
  assert.match(prepared, /missing here:\n {2}none/);
  assert.equal(readFileSync(join(sites, 'purrlor.conf'), 'utf8'), todays, 'preparing changes nothing');
  step('trial');
  await until('the new one can be tried', () => ask(TRIAL, '/api/v1/server').then((answer) => answer.json().domain === APP).catch(() => false));
  assert(await fine(APP, '/config.json'), 'and the address leads to the old one');
  told('installed beside it, by setup.sh');

  // A backup, as `purrlor backup` makes it: Matrix is stopped only while the copy is taken.
  const todaysScript = readFileSync(join(root, 'deploy/purrlor'), 'utf8');
  const freeze = todaysScript.match(/MATRIX_FREEZE <<'SH' \|\| true\n([\s\S]*?)\nSH\n/)[1];
  const thaw = todaysScript.match(/^MATRIX_THAW='(.*)'$/m)[1];
  const backup = async (name) => {
    const into = join(folder, name);
    mkdirSync(into);
    docker('stop', live);
    const stoppedAt = Date.now();
    docker('run', '--rm', '--volumes-from', live, 'postgres:18-alpine', 'sh', '-c', freeze);
    docker('start', live);
    await until('it runs again', () => fetch(`${matrix}/_matrix/client/versions`).then((answer) => answer.ok).catch(() => false));
    const away = ((Date.now() - stoppedAt) / 1000).toFixed(1);
    docker('run', '--rm', '--volumes-from', live, '-v', `${into}:/backup`, 'postgres:18-alpine', 'sh', '-c', `tar -czhf /backup/matrix-db.tar.gz -C /var/lib/continuwuity/.purrlor-snapshot . && chmod 644 /backup/matrix-db.tar.gz; ${thaw}; ! ls -A /var/lib/continuwuity | grep -q snapshot`);
    cpSync(there.kept, join(into, 'token-server'), { recursive: true });
    writeFileSync(join(into, 'env'), `MATRIX_SERVER_NAME="${DOMAIN}"\nMATRIX_BOT_USER_ID=@conduit:${DOMAIN}\nMATRIX_MAX_UPLOAD_BYTES=209715200\nWATCH_MAX_BYTES=9000000000\nWATCH_MAX_VIDEOS=200000\nSTREAM_MAX_HOURS=1.5\nPUBLIC_WEB_RATE_SCALE=x\nPURRLOR_ANDROID_PACKAGE=xyz.nekous.purrlor\nPURRLOR_ALERT_URL=https://ntfy.example/secret\n`);
    writeFileSync(join(into, 'terms.html'), `<!doctype html><main><h1>Our ${name} terms</h1></main>`);
    writeFileSync(join(into, 'MANIFEST'), 'purrlor-backup 1\n');
    execFileSync('tar', ['-czf', `${into}.tar.gz`, '-C', into, '.']);
    return [`${into}.tar.gz`, away];
  };
  const [first] = await backup('first');
  const noRoom = script('sh', [join(deploy, 'import.sh'), join(folder, 'nothing.tar.gz')], { fails: true });
  assert.match(noRoom, /There is no /);
  const imported = purrlor(['import', first]);
  assert.match(imported, /PURRLOR_UPLOAD_LIMIT=200, from MATRIX_MAX_UPLOAD_BYTES there/);
  assert.match(imported, /PURRLOR_ALERT_URL is set there, and not here/);
  assert(!imported.includes('ntfy.example/secret'), 'what may be secret isn\'t printed');
  assert.deepEqual([settings().PURRLOR_VIDEO_LIMIT, settings().PURRLOR_ANDROID_PACKAGE, settings().PURRLOR_OLD_NAME, settings().PURRLOR_OLD_SERVER], ['4096', 'xyz.nekous.purrlor', DOMAIN, 'http://old:8008']);
  // What the new server wouldn't start with is made to fit, or left.
  assert.deepEqual([settings().PURRLOR_VIDEOS_MOST, settings().PURRLOR_STREAM_HOURS, settings().PURRLOR_PUBLIC_SCALE || ''], ['100000', '2', '']);
  assert.match(settings().COMPOSE_PROFILES, /(^|,)old(,|$)/);
  assert.match(log(live).toLowerCase(), /./);
  assert(!log(live).includes('purrlor-import'), 'the one that people use was never asked for anything');
  await until('it answers', () => fine(TRIAL, '/api/v1/server'));
  assert.match((await ask(TRIAL, '/terms.html')).text, /Our first terms/);
  // Without an admin there is no switch.
  assert.match(purrlor(['switch'], { fails: true }), /Nobody is an admin here yet: sudo purrlor-next user admin/);
  purrlor(['user', 'admin', 'mochi', '--reason', 'runs it']);
  told('the first import, by import.sh, to look at');

  // ---- Someone who uses it, and keeps it open ----
  browser = await chromium.launch({ args: [`--host-resolver-rules=MAP *.test ${FRONT}`, '--ignore-certificate-errors'] });
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'dark' });
  const page = await context.newPage();
  page.setDefaultTimeout(20_000);
  if (process.env.LOUD) page.on('console', (said) => console.log('page:', said.text())).on('requestfailed', (asked) => console.log('failed:', asked.url(), asked.failure()?.errorText)).on('response', (answer) => answer.status() >= 300 && console.log(answer.status(), answer.url()));
  const role = (name) => page.locator(`[data-nu-role="${name}"]`);
  const shot = (what) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `switch-${what}.png`) });
  // A browser gives up what it is loading when a network of Docker's comes or goes.
  const settled = () => wait(3000);
  await settled();
  await page.goto(origin);
  await page.getByLabel('Username').fill('luna');
  await page.getByLabel('Password').fill(PASSWORDS.luna);
  await page.getByRole('button', { name: 'Log in' }).click();
  await role('server-rail-chat').click();
  await role('channel-list-item').filter({ hasText: 'Mochi' }).getByText('Mochi', { exact: false }).first().click();
  const say2 = async (text) => {
    await role('composer-input').fill(text);
    await role('composer-input').press('Enter');
    await wait(1000);
    await shot('closed');
  };
  const say = async (text) => {
    await role('composer-input').fill(text);
    await role('composer-input').press('Enter');
    await role('timeline-message').filter({ hasText: text }).waitFor();
  };
  await say('the fish is under the sofa');
  told('someone is signed in and writes in an encrypted DM');

  // ---- From here on, whoever only reads must not notice ----
  const gaps = { page: [0, 0], messages: [0, 0] };
  const watcher = (what, host, path) => (async () => {
    let since = 0;
    while (watching) {
      // A reload of nginx may close a connection as it is made, and a browser then asks once more on a new one.
      const once = () => ask(host, path).then((answer) => answer.ok);
      if (await once().catch(once).catch(() => false)) since = 0;
      else {
        since ||= Date.now();
        gaps[what] = [gaps[what][0] + 1, Math.max(gaps[what][1], Date.now() - since + 50)];
      }
      await wait(50);
    }
  })();
  const watchers = [watcher('page', APP, '/'), watcher('messages', MATRIX, '/_matrix/client/versions')];

  // 1. Closed for writing: on the Matrix server's name, and on the address people open.
  step('closed');
  await until('nothing can be written', async () => (await ask(MATRIX, '/_matrix/client/v3/rooms/x/send/m.room.message/1', { method: 'PUT', body: '{}' })).status === 403);
  const signedIn = (await (await fetch(`${matrix}/_matrix/client/v3/login`, { method: 'POST', body: JSON.stringify({ type: 'm.login.password', identifier: { type: 'm.id.user', user: 'mochi' }, password: PASSWORDS.mochi }) })).json());
  const as = { authorization: `Bearer ${signedIn.access_token}` };
  const user = encodeURIComponent(signedIn.user_id);
  for (const [method, path] of [
    ['PUT', `/_matrix/client/v3/rooms/${encodeURIComponent(there.general)}/send/xyz.nekous.post/2`], ['PUT', `/_matrix/client/v3/rooms/${encodeURIComponent(there.general)}/state/xyz.nekous.video/x`],
    ['PUT', `/_matrix/client/v3/profile/${user}/displayname`], ['PUT', `/_matrix/client/v3/user/${user}/account_data/xyz.nekous.follows`], ['POST', '/_matrix/media/v3/upload'],
    ['POST', '/_matrix/client/v3/createRoom'], ['PUT', '/_matrix/federation/v1/send/1'], ['POST', '/_matrix/client/v3/register'],
  ]) assert.equal((await ask(MATRIX, path, { method, body: '{}', headers: as })).status, 403, `${method} ${path} is refused`);
  // What signing in, reading and moving one's messages need.
  for (const [method, path, body] of [
    ['GET', `/_matrix/client/v3/rooms/${encodeURIComponent(there.general)}/messages?dir=b&limit=1`], ['POST', '/_matrix/client/v3/keys/query', '{"device_keys":{}}'],
    ['PUT', `/_matrix/client/v3/user/${user}/account_data/xyz.nekous.onboarding`, '{"done":true}'], ['POST', '/_matrix/client/v3/login', JSON.stringify({ type: 'm.login.password', identifier: { type: 'm.id.user', user: 'mochi' }, password: PASSWORDS.mochi })],
  ]) assert.equal((await ask(MATRIX, path, { method, body, headers: path.endsWith('/login') ? {} : as })).status, 200, `${method} ${path} goes on`);
  // Webhooks go through the token server and not through that name, and so do calls, streams and bug reports.
  const before503 = wrote.length;
  const hook = (content) => ask(APP, `/api/webhooks/${encodeURIComponent(there.general)}/w1/hook-secret`, { method: 'POST', body: JSON.stringify({ content }), headers: { 'content-type': 'application/json' } });
  const waits = await hook('Build 43 passed');
  assert.deepEqual([waits.status, waits.headers['retry-after']], [503, '300'], 'a webhook is told to come back');
  for (const path of ['/api/livekit/token', '/api/public/streams/start', '/api/public/whip/x', '/api/public/bugs']) assert.equal((await ask(APP, path, { method: 'POST', body: '{}' })).status, 403, path);
  assert.equal(wrote.length, before503, 'nothing of it reached the token server');
  assert.equal((await ask(APP, '/api/public/peers')).headers['x-from'], 'the old one', 'reading goes on');
  assert(await fine(APP, '/config.json'));
  await say2('this is refused');
  told('closed for writing');

  // 2. The last backup, and everything again.
  const [last, away] = await backup('last');
  told(`backed up; Matrix was away for ${away} s`);
  purrlor(['import', last, 'again']);
  assert.equal(sql("select count(*) from accounts where admin and name = 'mochi'"), '1', 'who is an admin stays one');
  sql('update accounts set welcomed = true');
  told('imported again');

  // 3. The new one takes the address.
  purrlor(['switch']);
  assert.match(purrlor(['import', last, 'again'], { fails: true }), /People use this server now/);
  step('switched');
  await until('the new one answers', () => ask(APP, '/api/v1/server').then((answer) => answer.json().old_app === true).catch(() => false));
  told('switched');
  const moved301 = await ask(TRIAL, '/spaces');
  assert.deepEqual([moved301.status, moved301.headers.location], [301, `https://${APP}/spaces`], 'where it was tried leads to the address');
  // Who sent the webhook tries again, at the address that it knows.
  assert.equal((await hook('Build 43 passed')).status, 204);
  assert.equal(sql("select c.name || ' ' || m.text from messages m join channels c on c.id = m.channel where m.text like 'Build 43%'"), 'general Build 43 passed', 'and nothing is lost');

  // ---- What they notice ----
  await settled();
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
  const moved = () => sql('select count(*) from old_messages');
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

  const status = async (path, method = 'GET') => (await ask(APP, path, { method })).status;
  assert.equal(await status('/api/livekit/token', 'POST'), 403, 'no calls over there');
  assert.equal(await status('/api/public/streams', 'POST'), 403, 'nor streams');
  assert.equal(await status('/api/public/peers'), 404, 'reading goes to its token server');
  assert.equal(await status('/api/public/watch/catalogue', 'POST'), 404);
  watching = false;
  await Promise.all(watchers);
  console.log(`         not answered: the page ${gaps.page[0]} times, messages ${gaps.messages[0]} times, for ${(gaps.messages[1] / 1000).toFixed(1)} s at most`);
  assert.equal(gaps.page[0], 0, 'the address always answered');
  assert(gaps.messages[1] < 15_000, 'Matrix was only away while it was copied');

  // ---- The way back, and over again ----
  step('trial');
  purrlor(['switch', 'back']);
  await until('the old one has the address', () => fine(APP, '/config.json'));
  assert.equal(readFileSync(join(sites, 'purrlor.conf'), 'utf8'), todays, 'all of it is as it was');
  const sent = await ask(MATRIX, `/_matrix/client/v3/rooms/${encodeURIComponent(there.general)}/send/m.room.message/back`, { method: 'PUT', body: JSON.stringify({ msgtype: 'm.text', body: 'still here' }), headers: as });
  assert.equal(sent.status, 200, 'and can be written in');
  assert.equal(settings().PURRLOR_ORIGIN, `https://${TRIAL}`);
  await until('the new one can be tried again', () => fine(TRIAL, '/api/v1/server'));
  purrlor(['switch']);
  step('switched');
  await until('and the new one again', () => ask(APP, '/api/v1/server').then((answer) => answer.json().old_app === true).catch(() => false));
  told('back, and over again');

  // Something nginx won't take changes nothing.
  writeFileSync(join(kit, 'trial.conf'), 'server { nonsense; }');
  const switched = readFileSync(join(sites, 'purrlor.conf'), 'utf8');
  assert.throws(() => step('closed'), /Everything is as it was/);
  assert.equal(readFileSync(join(sites, 'purrlor.conf'), 'utf8'), switched);
  docker('exec', front, 'nginx', '-t');
  // Nor does a step over what somebody changed by hand.
  writeFileSync(join(sites, 'purrlor.conf'), `${switched}# mine\n`);
  assert.throws(() => step('today'), /isn't as this left it/);

  // A nightly backup leaves the old server's copy out, and one made by hand has it.
  const has = (file) => execFileSync('tar', ['-tzf', file], { encoding: 'utf8' }).includes('old.tar');
  const saved = (text) => text.match(/Saved (\S+\.tar\.gz)/)[1];
  assert(!has(saved(purrlor(['backup', 'run-scheduled']))));
  assert(has(saved(purrlor(['backup']))));
  told('done');
} catch (error) {
  for (const page of browser?.contexts().flatMap((context) => context.pages()) ?? []) if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, 'switch-failed.png') });
  for (const one of [web, front, live]) try { console.log(`${one}:\n${log(one).slice(-1200)}`); } catch { /* it isn't there */ }
  if (existsSync(join(deploy, '.env'))) try { console.log(compose('logs', '--tail', '40', 'purrlor')); } catch { /* nor that */ }
  throw error;
} finally {
  watching = false;
  await browser?.close();
  tokens.close();
  if (existsSync(join(deploy, '.env'))) spawnSync('docker', ['compose', '--project-directory', deploy, '-f', join(deploy, 'compose.yml'), '--env-file', join(deploy, '.env'), '--profile', '*', 'down', '--volumes', '--remove-orphans'], { env: { ...process.env, COMPOSE_PROJECT_NAME: project }, stdio: 'ignore' });
  for (const one of [`${project}-purrlor:latest`, `${project}-purrlor:before`]) spawnSync('docker', ['rmi', one], { stdio: 'ignore' });
  if (pushed) spawnSync('sh', ['-c', `docker tag ${project}-kept purrlor-server:pushed && docker rmi ${project}-kept`], { stdio: 'ignore' });
  for (const one of [web, front, live, standing]) drop(one, one);
  // Containers wrote in there as root.
  try { docker('run', '--rm', '-v', `${folder}:/gone`, 'postgres:18-alpine', 'sh', '-c', 'rm -rf /gone/* /gone/.[!.]*'); } catch { /* nothing to delete */ }
  rmSync(folder, { recursive: true, force: true });
}
