// The real screens in a real browser against the real server: people signing up, talking and running a Space.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server --features test-sites --example test-server && cargo build -p purrlor-server
//   node dev/web.mjs                                       (all in crates/)
//   node crates/dev/screens.mjs [part]                    (needs apps/web's npm ci, for Playwright)
//
// Each part is a story with people of its own, and they run side by side. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { createDecipheriv, createECDH, createHmac, hkdfSync, randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { chromium, passkeyDevice, seed, start } from './server.mjs';

const only = process.argv[2];

/** A picture of a shape: a square grid in two colours. */
function png(width, height) {
  const line = (y) => [0, ...Array.from({ length: width }, (_, x) => (((x >> 5) + (y >> 5)) % 2 ? [212, 235, 255] : [200, 90, 130])).flat()];
  const chunk = (kind, data) => {
    const body = Buffer.concat([Buffer.from(kind), data]);
    const [size, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE(crc32(body));
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2], 8);
  const pixels = Buffer.from(Array.from({ length: height }, (_, y) => line(y)).flat());
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', deflateSync(pixels)), chunk('IEND', Buffer.alloc(0))]);
}

// The one site link previews can reach: `http://cats.test/`, as the server built for this knows it.
// It is also the one push service there is: what is posted to it is kept, by address.
const pushed = new Map();
const site = createServer((request, answer) => {
  if (request.url.startsWith('/push/')) {
    const parts = [];
    request.on('data', (part) => parts.push(part));
    return request.on('end', () => {
      pushed.set(request.url, [...(pushed.get(request.url) ?? []), Buffer.concat(parts)]);
      answer.writeHead(201).end();
    });
  }
  if (request.url === '/cat.png') return answer.writeHead(200, { 'content-type': 'image/png' }).end(png(600, 315));
  answer.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(`<!doctype html><head><meta property="og:site_name" content="Cats"><meta property="og:title" content="A cat on a <b>wall</b>">
    <meta property="og:description" content="It sits there &amp; looks."><meta property="og:image" content="/cat.png"></head>`);
});
await new Promise((done) => site.listen(0, '127.0.0.1', done));
const server = await start('screens', { PURRLOR_WEB: join(import.meta.dirname, '../target/web'), PURRLOR_TEST_SITE: `127.0.0.1:${site.address().port}`, PURRLOR_UPLOAD_LIMIT: '20', PURRLOR_BEHIND_PROXY: 'on' });
const { origin, sql } = server;
const browser = await chromium.launch();
const password = 'correct horse battery';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const wrong = [];
/** A second browser, which the story about notifications needs. */
let whole;

/** A device of one person's. Anything the page complains about fails the test. */
let devices = 0;
async function device(name, { on = browser, ...options } = {}) {
  // Each from an address of its own, as if behind a proxy: only so many accounts are made from one.
  const context = await on.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', extraHTTPHeaders: { 'x-forwarded-for': `10.0.0.${++devices}` }, ...options });
  context.setDefaultTimeout(8000);
  const page = await context.newPage();
  listen(name, page);
  await passkeyDevice(page);
  return page;
}
function listen(name, page) {
  page.on('pageerror', (error) => wrong.push(`${name}: ${error.message}`));
  page.on('console', (line) => {
    const text = line.text();
    if (['error', 'warning'].includes(line.type()) && !/Failed to load resource|WebSocket connection|preload/.test(text)) wrong.push(`${name}: ${text}`);
  });
}
const shot = async (page, name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `${name}.png`) });
const button = (page, name, options = {}) => page.getByRole('button', { name, exact: true, ...options });
const field = (page, name) => page.getByLabel(name, { exact: true });

async function signUp(name, options) {
  const page = await device(name, options);
  await page.goto(origin);
  await button(page, 'Make an account').click();
  await field(page, 'Name').fill(name);
  await field(page, 'Password').fill(password);
  await button(page, 'Make account').click();
  await page.locator('.shell').waitFor();
  return page;
}
async function makeSpace(page, name) {
  await button(page, 'Make or join a Space').first().click();
  await field(page, 'Name of a new Space').fill(name);
  await button(page, 'Make it').click();
  await page.getByPlaceholder('Message #general').waitFor();
}
async function invite(page) {
  await page.locator('.channels .title').click();
  await page.getByRole('tab', { name: 'Invites' }).click();
  await button(page, 'Make a link and copy it').click();
  await page.locator('.things li').first().waitFor();
  await page.keyboard.press('Escape');
  const space = page.url().split('/')[4];
  return `${origin}/invite/${sql(`select id from invites where space = '${space}' order by id desc limit 1`)}`;
}
async function join_(page, link) {
  await page.goto(link);
  await button(page, 'Join').click();
  await page.locator('.composer, .empty').first().waitFor();
}
const say = async (page, text) => {
  const box = page.locator('.composer textarea');
  await box.fill(text);
  await box.press('Enter');
};
const message = (page, text) => page.locator('.line .row').filter({ has: page.locator('.text', { hasText: text }) });
const seen = (page, text) => message(page, text).first().waitFor();
const texts = (page) => page.locator('.line .text').allTextContents();

/** A browser's side of Web Push: the keys it would make, an address on the test's own service, and how to read what
 *  arrives there. A real browser would ask a real push service for one, which a test must never do. */
async function fakePush(page, address) {
  const keys = createECDH('prime256v1');
  keys.generateKeys();
  const auth = randomBytes(16);
  const subscription = { endpoint: `http://cats.test${address}`, p256dh: keys.getPublicKey().toString('base64url'), auth: auth.toString('base64url') };
  await page.context().addInitScript(({ endpoint, p256dh, auth }) => {
    let current = null;
    PushManager.prototype.getSubscription = async () => current;
    PushManager.prototype.subscribe = async (options) => (current = { endpoint, options, toJSON: () => ({ endpoint, keys: { p256dh, auth } }), unsubscribe: async () => !(current = null) });
  }, subscription);
  await page.reload();
  await page.locator('.shell').waitFor();
  const derive = (ikm, salt, info, length) => Buffer.from(hkdfSync('sha256', ikm, salt, info, length));
  return (body) => {
    const [salt, their] = [body.subarray(0, 16), body.subarray(21, 21 + body[20])];
    const shared = derive(keys.computeSecret(their), auth, Buffer.concat([Buffer.from('WebPush: info\0'), keys.getPublicKey(), their]), 32);
    const opener = createDecipheriv('aes-128-gcm', derive(shared, salt, 'Content-Encoding: aes128gcm\0', 16), derive(shared, salt, 'Content-Encoding: nonce\0', 12));
    const sealed = body.subarray(21 + body[20]);
    opener.setAuthTag(sealed.subarray(-16));
    const plain = Buffer.concat([opener.update(sealed.subarray(0, -16)), opener.final()]);
    return JSON.parse(plain.subarray(0, plain.lastIndexOf(2)).toString());
  };
}

/** The notifications the browser is showing for this page. */
const notifications = (page) => page.evaluate(async () => {
  const registration = await navigator.serviceWorker.getRegistration();
  return ((await registration?.getNotifications()) ?? []).map(({ title, body, tag, data }) => ({ title, body, tag, url: data?.url }));
});
const eventually = async (look, what) => {
  for (let tries = 0; tries < 200; tries++) {
    const found = await look();
    if (found) return found;
    await wait(100);
  }
  assert.fail(what);
};
/** As if another window were in front, or this one again. */
const lookAway = (page, away) => page.evaluate((away) => {
  document.hasFocus = () => !away;
  dispatchEvent(new Event(away ? 'blur' : 'focus'));
}, away);

async function turnOnNotifications(page) {
  await button(page, 'You and your settings').click();
  await page.getByRole('tab', { name: 'Notifications' }).click();
  await page.getByRole('switch', { name: 'Notify me on this device' }).click();
  await page.waitForFunction(() => document.querySelector('.dialog [role=switch]').checked);
}

const parts = {
  /** Mentions: offered while writing, drawn as chips, counted, and how much someone hears of. */
  async mentions() {
    const mochi = await signUp('yarrow');
    await makeSpace(mochi, 'Meadow');
    const link = await invite(mochi);
    const pepper = await signUp('borage');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    await button(mochi, 'New channel').click();
    await field(mochi, 'Name').fill('pond');
    await button(mochi, 'Make it').click();
    await mochi.getByPlaceholder('Message #pond').waitFor();
    await pepper.locator('.channel button', { hasText: 'pond' }).first().click();
    await mochi.locator('.channel button', { hasText: 'general' }).first().click();

    // Whoever may mention everyone is offered that, and others only people.
    const box = mochi.locator('.composer textarea');
    await box.pressSequentially('Come on @');
    const offers = mochi.getByRole('listbox', { name: 'Mentions' });
    await offers.getByRole('option', { name: /@everyone/ }).waitFor();
    await shot(mochi, 'mention-offers');
    await box.pressSequentially('bor');
    await offers.getByRole('option', { name: '@borage' }).waitFor();
    await box.press('Enter');
    assert.equal(await box.inputValue(), 'Come on @borage ');
    await box.press('Enter');
    await seen(mochi, 'Come on');
    await message(mochi, 'Come on').locator('.mention', { hasText: '@borage' }).waitFor();
    assert.equal(await message(mochi, 'Come on').getAttribute('data-mentioned'), null);

    await pepper.getByLabel('1 mentions', { exact: true }).waitFor();
    await button(pepper, 'Meadow, 1 mentions').waitFor();
    await pepper.waitForFunction(() => document.title === '(1) #pond · Purrlor');
    await shot(pepper, 'mention-count');
    await pepper.locator('.composer textarea').pressSequentially('@');
    const theirs = pepper.getByRole('listbox', { name: 'Mentions' });
    await theirs.getByRole('option', { name: '@yarrow' }).waitFor();
    assert.equal(await theirs.getByRole('option').count(), 1, 'no everyone for them');
    await pepper.locator('.composer textarea').fill('');
    await pepper.locator('.channel button', { hasText: 'general' }).first().click();
    await pepper.locator('.row[data-mentioned] .mention.me', { hasText: '@borage' }).waitFor();
    await pepper.waitForFunction(() => document.title === '#general · Purrlor');
    await shot(pepper, 'mentioned');
    // Everyone, and a name in code, which is only code.
    await say(mochi, '@everyone look, `@borage`');
    await message(pepper, 'look').locator('.mention.me', { hasText: '@everyone' }).waitFor();
    assert.equal(await message(pepper, 'look').locator('.mention').count(), 1);
    await say(pepper, '@everyone me too');
    await seen(mochi, 'me too');
    assert.equal(await message(mochi, 'me too').locator('.mention').count(), 0, 'not theirs to use');

    // Nothing from pond: it goes quiet, and counts nothing.
    await pepper.locator('.channel button', { hasText: 'pond' }).first().click();
    await pepper.getByPlaceholder('Message #pond').waitFor();
    await button(pepper, 'Notifications').click();
    await pepper.getByLabel('Notify me about').selectOption({ label: 'Nothing' });
    await shot(pepper, 'channel-level');
    await pepper.keyboard.press('Escape');
    await pepper.locator('.channel[data-quiet]', { hasText: 'pond' }).waitFor();
    await pepper.locator('.channel button', { hasText: 'general' }).first().click();
    await mochi.locator('.channel button', { hasText: 'pond' }).first().click();
    await say(mochi, '@borage in the pond');
    await seen(mochi, 'in the pond');
    await wait(500);
    assert.equal(await pepper.locator('.channel[data-unread], .badge, .count').count(), 0);
    await shot(pepper, 'quiet');
    // For the whole Space, and the choice is the same on their other devices.
    await pepper.locator('.channels .title').click();
    await pepper.getByLabel('Notify me about').selectOption({ label: 'All messages' });
    await shot(pepper, 'space-level');
    await pepper.keyboard.press('Escape');
    const second = await device('borage-2');
    await second.goto(origin);
    await field(second, 'Name').fill('borage');
    await field(second, 'Password').fill(password);
    await button(second, 'Sign in').click();
    await second.locator('.channel[data-quiet]', { hasText: 'pond' }).waitFor();
    await second.locator('.channels .title').click();
    await eventually(async () => (await second.getByLabel('Notify me about').inputValue()) === 'all', 'the Space is at all messages');
    await second.keyboard.press('Escape');
    // A change to how one signs in can't be missed on the other devices.
    await button(second, 'You and your settings').click();
    await button(second, 'Add a passkey').click();
    const alert = pepper.getByRole('dialog', { name: "Your account's security changed" });
    await alert.getByText('A passkey was added to your account.').waitFor();
    await shot(pepper, 'security');
    assert.equal(await second.getByRole('dialog', { name: "Your account's security changed" }).count(), 0, 'not where it was done');
    await button(pepper, "I've seen this").click();
    await alert.waitFor({ state: 'detached' });
    // Sent, and in the saved copy.
    await wait(1000);
    await pepper.reload();
    await pepper.locator('.shell .composer').waitFor();
    assert.equal(await alert.count(), 0);
  },

  /** Notifications: from an open page that isn't looked at, and by push when it is closed. */
  async notices() {
    const mochi = await signUp('tansy');
    await makeSpace(mochi, 'Herbs');
    const link = await invite(mochi);
    // The usual headless browser shows no notifications. The whole one does.
    whole = await chromium.launch({ channel: 'chromium' });
    const pepper = await signUp('hyssop', { on: whole, permissions: ['notifications'] });
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const read = await fakePush(pepper, '/push/hyssop');
    await turnOnNotifications(pepper);
    await shot(pepper, 'notification-settings');
    await pepper.keyboard.press('Escape');
    await eventually(() => sql("select count(*) from push_subscriptions where endpoint = 'http://cats.test/push/hyssop'") === '1', 'subscribed');
    const address = pepper.url();

    await lookAway(pepper, true);
    await wait(300);
    await say(mochi, 'Are you there, @hyssop?');
    const [shown] = await eventually(async () => ((await notifications(pepper)).length ? notifications(pepper) : null), 'a notification is shown');
    assert.equal(shown.title, 'tansy in #general · Herbs');
    assert.equal(shown.body, 'Are you there, @hyssop?');
    assert.equal(shown.url, new URL(address).pathname);
    // Never two for one message: it was shown, so nothing is pushed.
    await wait(6000);
    assert.equal(pushed.get('/push/hyssop'), undefined);
    // Looked at again, it has been read, and the notification goes.
    await lookAway(pepper, false);
    await eventually(async () => !(await notifications(pepper)).length, 'the notification is closed');

    // With no page open, the push service is what reaches them.
    const context = pepper.context();
    await pepper.goto(`${origin}/manifest.webmanifest`);
    await say(mochi, 'Now? @hyssop');
    const body = await eventually(() => pushed.get('/push/hyssop')?.at(-1), 'a push arrives');
    const notice = read(body);
    assert.equal(notice.title, 'tansy in #general · Herbs');
    assert.equal(notice.body, 'Now? @hyssop');
    // Hand it to the service worker as the browser would.
    const devtools = await context.newCDPSession(pepper);
    let registration;
    devtools.on('ServiceWorker.workerRegistrationUpdated', ({ registrations }) => (registration ??= registrations.find((one) => !one.isDeleted)?.registrationId));
    await devtools.send('ServiceWorker.enable');
    await eventually(() => registration, 'the worker is there');
    await devtools.send('ServiceWorker.deliverPushMessage', { origin, registrationId: registration, data: JSON.stringify(notice) });
    const [arrived] = await eventually(async () => ((await notifications(pepper)).length ? notifications(pepper) : null), 'the worker shows it');
    assert.deepEqual([arrived.title, arrived.url], ['tansy in #general · Herbs', new URL(address).pathname]);
    // An address elsewhere is never followed, whatever a push says.
    await devtools.send('ServiceWorker.deliverPushMessage', { origin, registrationId: registration, data: JSON.stringify({ title: 'x', tag: 'other', url: 'https://elsewhere.invalid/a' }) });
    await eventually(async () => (await notifications(pepper)).some((one) => one.tag === 'other' && one.url === '/'), 'only our own addresses');
    // A click opens the channel in the tab that is there.
    await pepper.goto(`${origin}/`);
    await button(pepper, 'Make or join a Space').first().waitFor();
    await button(pepper, 'Make or join a Space').first().click();
    await field(pepper, 'Name of a new Space').fill('Elsewhere');
    await button(pepper, 'Make it').click();
    await pepper.getByPlaceholder('Message #general').waitFor();
    await eventually(async () => context.serviceWorkers()[0], 'a worker');
    // Again if need be: the app was in that channel a moment ago, and puts away what is read there.
    await eventually(async () => {
      await devtools.send('ServiceWorker.deliverPushMessage', { origin, registrationId: registration, data: JSON.stringify({ ...notice, tag: 'clicked' }) });
      await wait(300);
      return (await notifications(pepper)).some((one) => one.tag === 'clicked');
    }, 'shown');
    // Not in one with only a file in it, though that was looked at last.
    const file = await context.newPage();
    await file.goto(`${origin}/media/nowhere/nothing`);
    await file.bringToFront();
    await context.serviceWorkers()[0].evaluate(async () => {
      const [notification] = await registration.getNotifications({ tag: 'clicked' });
      dispatchEvent(new NotificationEvent('notificationclick', { notification }));
    });
    await pepper.waitForURL(address);
    await seen(pepper, 'Now?');
    await file.close();

    // Signing out ends the subscription.
    await button(pepper, 'You and your settings').click();
    await button(pepper, 'Sign out').click();
    await button(pepper, 'Sign in').waitFor();
    assert.equal(sql("select count(*) from push_subscriptions where endpoint = 'http://cats.test/push/hyssop'"), '0');
  },

  /** Two people talk: formatting, replies, edits, deletions, unread badges and what is new. */
  async talk() {
    const mochi = await signUp('mochi');
    await shot(mochi, 'welcome');
    await makeSpace(mochi, 'The Cat Club');
    const link = await invite(mochi);
    const pepper = await signUp('pepper');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();

    await say(mochi, 'Hello **there**, see https://example.invalid and `code`');
    await seen(pepper, 'Hello there');
    assert.equal(await message(pepper, 'Hello there').locator('.text b').textContent(), 'there');
    assert.equal(await message(pepper, 'Hello there').locator('.text a').getAttribute('href'), 'https://example.invalid');
    await say(pepper, '<img src=x onerror=alert(1)> ||secret||');
    await seen(mochi, '<img src=x');
    assert.equal(await mochi.locator('.text img').count(), 0);
    assert.equal((await message(mochi, '<img src=x').textContent()).includes('secret'), false, 'a spoiler is not in the page');
    await button(mochi, 'Show the spoiler').click();
    await mochi.getByText('secret').waitFor();

    // A reply, an edit and a deletion.
    await message(mochi, '<img src=x').hover();
    await button(mochi, 'Reply').click();
    await say(mochi, 'Nice try');
    await pepper.locator('.row .quoted', { hasText: 'pepper' }).waitFor();
    await mochi.locator('.composer textarea').press('ArrowUp');
    await mochi.locator('.editor textarea').fill('Nice try, really');
    await mochi.locator('.editor textarea').press('Enter');
    await message(pepper, 'Nice try, really').locator('small', { hasText: 'edited' }).waitFor();
    await say(mochi, 'Oops');
    await seen(pepper, 'Oops');
    await message(mochi, 'Oops').hover();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await pepper.locator('.text.gone').waitFor();
    assert.equal((await texts(pepper)).includes('Oops'), false);
    await shot(mochi, 'talk');

    // Another channel: what comes in the first one is unread until it is looked at.
    await button(mochi, 'New channel').click();
    await field(mochi, 'Name').fill('naps');
    await button(mochi, 'Make it').click();
    await mochi.getByPlaceholder('Message #naps').waitFor();
    await say(pepper, 'Anyone here?');
    await say(pepper, 'Hello?');
    await mochi.getByLabel('2 unread').waitFor();
    await mochi.locator('.channel button', { hasText: 'general' }).first().click();
    await seen(mochi, 'Anyone here?');
    await mochi.locator('.new').waitFor();
    await mochi.getByLabel('2 unread').waitFor({ state: 'detached' });
    // And read on another device of theirs too.
    const second = await device('mochi-2');
    await second.goto(origin);
    await field(second, 'Name').fill('mochi');
    await field(second, 'Password').fill('not the password');
    await button(second, 'Sign in').click();
    await second.getByText("The name or password isn't right.").waitFor();
    await field(second, 'Password').fill(password);
    await button(second, 'Sign in').click();
    await seen(second, 'Anyone here?');
    assert.equal(await second.locator('.badge').count(), 0);

    // Drafts stay with their channel.
    await mochi.locator('.composer textarea').fill('not yet');
    await mochi.locator('.channel button', { hasText: 'naps' }).first().click();
    await mochi.getByPlaceholder('Message #naps').waitFor();
    assert.equal(await mochi.locator('.composer textarea').inputValue(), '');
    await mochi.locator('.channel button', { hasText: 'general' }).first().click();
    await mochi.getByPlaceholder('Message #general').waitFor();
    await mochi.waitForFunction(() => document.querySelector('.composer textarea').value === 'not yet');
  },

  /** No connection: the saved copy is there at once, what is written waits, and it arrives once. */
  async offline() {
    const page = await signUp('fig');
    await makeSpace(page, 'Orchard');
    await say(page, 'Before the storm');
    await seen(page, 'Before the storm');
    await page.locator('[data-sending]').waitFor({ state: 'detached' });
    await wait(500);
    // Opened again while the live connection can't be made.
    const context = page.context();
    let blocked = true;
    await context.routeWebSocket(/live/, (socket) => (blocked ? socket.close() : socket.connectToServer()));
    await page.reload();
    await seen(page, 'Before the storm');
    await page.locator('.offline').waitFor();
    for (const text of ['one', 'two', 'three']) await say(page, `Written offline, ${text}`);
    assert.equal(await page.locator('[data-sending]').count(), 3);
    await shot(page, 'offline');
    await wait(500);
    // They are saved: opened again they are still there, and still waiting.
    await page.reload();
    await seen(page, 'Written offline, three');
    assert.equal(await page.locator('[data-sending]').count(), 3);
    blocked = false;
    await page.reload();
    await page.locator('.line').first().waitFor();
    await page.locator('[data-sending]').first().waitFor({ state: 'detached' });
    await wait(500);
    const all = (await texts(page)).filter((text) => text.startsWith('Written'));
    assert.deepEqual(all, ['Written offline, one', 'Written offline, two', 'Written offline, three']);
    assert.equal(sql("select count(*) from messages where text like 'Written offline%'"), '3');
  },

  /** Several tabs: one of them saves, and nothing written in another is lost or sent twice. */
  async tabs() {
    const first = await signUp('olive');
    await makeSpace(first, 'Grove');
    await say(first, 'From the first tab');
    await wait(500);
    const context = first.context();
    const second = await context.newPage();
    listen('olive, tab 2', second);
    await second.goto(first.url());
    await seen(second, 'From the first tab');
    await say(second, 'From the second tab');
    await seen(first, 'From the second tab');
    // The first one goes: the second one saves from now on.
    await first.close();
    await say(second, 'Now I save');
    await second.locator('[data-sending]').waitFor({ state: 'detached' });
    await wait(600);
    await context.routeWebSocket(/live/, (socket) => socket.close());
    await second.reload();
    await seen(second, 'Now I save');
    assert.equal(sql("select count(*) from messages where text = 'Now I save'"), '1');
    // Signing out leaves nothing behind.
    await second.getByRole('button', { name: 'You and your settings' }).click();
    await button(second, 'Sign out').click();
    await field(second, 'Password').waitFor({ timeout: 15000 });
    const left = await second.evaluate(() => new Promise((done) => {
      const open = indexedDB.open('purrlor');
      open.onsuccess = () => (open.result.transaction('pieces').objectStore('pieces').getAll().onsuccess = (event) => done(event.target.result.reduce((all, piece) => all + new TextDecoder('latin1').decode(piece.buffer ?? piece), '')));
    }));
    assert.equal(/From the|Now I save|olive/.test(left), false, 'nothing is left of them');
  },

  /** Roles, a private channel, invites, a timeout and a ban. */
  async space() {
    const basil = await signUp('basil');
    await makeSpace(basil, 'Kitchen');
    const link = await invite(basil);
    const clove = await signUp('clove');
    await join_(clove, link);

    await basil.locator('.channels .title').click();
    await basil.getByRole('tab', { name: 'Roles' }).click();
    await button(basil, 'New role').click();
    await field(basil, 'Name').fill('Cooks');
    await button(basil, 'Save name and colour').click();
    await basil.locator('.roles', { hasText: 'Cooks' }).waitFor();
    await shot(basil, 'roles');
    await basil.keyboard.press('Escape');
    await button(basil, 'New channel').click();
    await field(basil, 'Name').fill('recipes');
    await basil.getByRole('switch', { name: /^Private/ }).click();
    await basil.getByRole('switch', { name: 'Cooks' }).click();
    await shot(basil, 'new-channel');
    await button(basil, 'Make it').click();
    await basil.getByPlaceholder('Message #recipes').waitFor();
    await say(basil, 'The secret sauce');
    assert.equal(await clove.getByText('recipes').count(), 0, 'they are not told of it');

    await basil.locator('.member', { hasText: 'clove' }).click();
    await basil.getByRole('switch', { name: 'Cooks' }).click();
    await clove.locator('.channel button', { hasText: 'recipes' }).first().click();
    await seen(clove, 'The secret sauce');
    await shot(basil, 'member');
    await button(basil, 'Time out').click();
    await clove.getByText('You are timed out until').waitFor();
    await button(basil, 'End the timeout').click();
    await clove.locator('.composer textarea').waitFor();
    // Taken away while they look at it.
    await basil.getByRole('switch', { name: 'Cooks' }).click();
    await clove.getByPlaceholder('Message #general').waitFor();
    assert.equal(await clove.getByText('The secret sauce').count(), 0);
    await field(basil, 'Reason, for the audit log').fill('burnt the soup');
    await button(basil, 'Ban').click();
    await clove.getByText('Your Spaces will be here').waitFor();
    await clove.goto(link);
    await button(clove, 'Join').click();
    await clove.getByText("You aren't allowed to do that.").waitFor();

    await basil.locator('.channels .title').click();
    await basil.getByRole('tab', { name: 'Audit log' }).click();
    await basil.getByText('banned clove: burnt the soup').waitFor();
    await shot(basil, 'audit');
    await basil.getByRole('tab', { name: 'Bans' }).click();
    await button(basil, 'Lift the ban').click();
    await basil.getByText('Nobody is banned.').waitFor();
    await basil.keyboard.press('Escape');
    // A channel's settings.
    await basil.locator('.channel', { hasText: 'recipes' }).hover();
    await button(basil, 'Settings of recipes').click();
    await field(basil, 'Topic').fill('What we cook');
    await field(basil, 'Slowmode').selectOption('5');
    await button(basil, 'Save').click();
    await basil.locator('.topic', { hasText: 'What we cook' }).waitFor();
    await button(basil, 'Delete this channel').click();
    await button(basil, 'Delete the channel').click();
    await basil.getByPlaceholder('Message #general').waitFor();
  },

  /** An authenticator app, recovery codes and a passkey, all through the screens. */
  async second() {
    const page = await signUp('sorrel');
    const settings = async () => {
      await page.getByRole('button', { name: 'You and your settings' }).click();
      await page.getByRole('heading', { name: 'Passkeys' }).waitFor();
    };
    const leave = async () => {
      await button(page, 'Sign out').click();
      await field(page, 'Password').waitFor();
    };
    // A later session is told of what was changed in an earlier one, until the person has seen it.
    const seenIt = async () => {
      await button(page, "I've seen this").click();
      await page.getByRole('dialog', { name: "Your account's security changed" }).waitFor({ state: 'detached' });
    };
    const enter = async () => {
      await field(page, 'Name').fill('sorrel');
      await field(page, 'Password').fill(password);
      await button(page, 'Sign in').click();
    };
    // As if signed in long ago, so it asks whether it's them.
    sql("update sessions set confirmed_at = now() - interval '1 day' where account = (select id from accounts where name = 'sorrel')");
    await settings();
    await button(page, 'Add an authenticator app').click();
    await field(page, 'Your password').fill(password);
    await button(page, 'Continue').click();
    await page.locator('.qr').waitFor();
    await shot(page, 'authenticator');
    const secret = await page.locator('form code').textContent();
    await field(page, 'Code').fill(totp(secret));
    await button(page, 'Turn it on').click();
    await page.locator('.codes li').first().waitFor();
    const codes = await page.locator('.codes li').allTextContents();
    assert.equal(codes.length, 10);
    await button(page, 'I have kept them').click();
    await leave();
    await enter();
    await field(page, 'Code from your authenticator app').fill('000000');
    await button(page, 'Continue').click();
    await page.getByText("That code isn't right.").waitFor();
    await button(page, 'Use a recovery code').click();
    await field(page, 'Recovery code').fill(codes[0]);
    await button(page, 'Continue').click();
    await page.locator('.shell').waitFor();
    await seenIt();

    await settings();
    await button(page, 'Add a passkey').click();
    await page.locator('.things li').waitFor();
    await page.getByText('9 left').waitFor();
    await shot(page, 'security');
    await page.getByRole('tab', { name: 'Devices' }).click();
    await page.getByText('This device').waitFor();
    await page.getByRole('tab', { name: 'Look' }).click();
    await button(page, 'Light').click();
    await shot(page, 'light');
    await leave();
    await button(page, 'Use a passkey').click();
    await page.locator('.shell').waitFor();
    await page.getByText('A passkey was added to your account.').waitFor();
    await seenIt();
  },

  /** Scrolling back through a long channel: everything in order, nothing missing, and nothing jumps. */
  async history() {
    const page = await signUp('nutmeg');
    await makeSpace(page, 'Archive');
    const [, , , , space, channel] = page.url().split('/');
    seed(sql, space, channel, 'nutmeg', 1200);
    const read = async ([name, search]) => {
      const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, storageState: await page.context().storageState() });
      const reader = await context.newPage();
      listen('nutmeg, reading', reader);
      await reader.goto(`${origin}/s/${space}/${channel}${search}`);
      await seen(reader, 'Message 1200.');
      const all = await reader.evaluate(scrollBack);
      assert.equal(all.numbers.length, 1200, `${name}: all of them, ${all.numbers.length}`);
      assert(all.numbers.every((number, at) => number === at + 1), `${name}: in order`);
      assert(all.most <= 220, `${name}: ${all.most} messages in the page at once`);
      assert.deepEqual(all.jumps, [], `${name}: nothing jumps`);
      // Down again, and a new message there.
      await button(reader, 'To the newest').click();
      await seen(reader, 'Message 1200.');
      await reader.waitForFunction(() => { const list = document.querySelector('.scroller'); return list.scrollHeight - list.clientHeight - list.scrollTop < 2; });
      await say(reader, `Read it all, ${name}`);
      await message(reader, `Read it all, ${name}`).waitFor();
      assert.equal(await reader.evaluate(() => { const list = document.querySelector('.scroller'); return Math.round(list.scrollHeight - list.clientHeight - list.scrollTop); }), 0);
      await context.close();
    };
    await Promise.all([['the browser holds the page still', ''], ['we hold it still', '?ownanchor']].map(read));
  },

  /** Direct messages: only the people in one can read them. With files, a second tab, a group, and people checking
   *  each other. */
  async dms() {
    const mochi = await signUp('juniper');
    await makeSpace(mochi, 'Grove');
    const link = await invite(mochi);
    const [luna, tofu] = await Promise.all(['laurel', 'myrtle'].map(async (name) => {
      const page = await signUp(name);
      await join_(page, link);
      await page.getByPlaceholder('Message #general').waitFor();
      return page;
    }));

    // From someone's card.
    await mochi.locator('.member', { hasText: 'laurel' }).click();
    await button(mochi, 'Write to laurel').click();
    await mochi.getByPlaceholder('Message laurel').waitFor();
    await say(mochi, 'Meet me by the old oak');
    await button(luna, 'Direct messages, 1 unread').waitFor();
    await shot(luna, 'dm-unread');
    await button(luna, 'Direct messages, 1 unread').click();
    await luna.getByRole('main').getByRole('heading', { name: 'Direct messages' }).waitFor();
    await luna.locator('.channel.dm button', { hasText: 'juniper' }).click();
    await seen(luna, 'Meet me by the old oak');
    await say(luna, 'Bring the lantern');
    await seen(mochi, 'Bring the lantern');
    await mochi.waitForFunction(() => !document.querySelector('[data-sending]'));
    assert.equal(sql("select count(*) from messages where text like '%oak%' or text like '%lantern%'"), '0', 'the server has none of the words');
    assert.equal(sql("select count(*) from messages where position('lantern'::bytea in secret) > 0"), '0');
    // An edit and a reply.
    await message(luna, 'Bring the lantern').hover();
    await button(luna, 'Edit').click();
    await field(luna, 'Edit the message').fill('Bring the red lantern');
    await field(luna, 'Edit the message').press('Enter');
    await message(mochi, 'Bring the red lantern').getByText('edited').waitFor();
    await message(mochi, 'Bring the red lantern').hover();
    await button(mochi, 'Reply').click();
    await say(mochi, 'And you the map');
    await message(luna, 'And you the map').locator('.quoted', { hasText: 'Bring the red lantern' }).waitFor();
    assert.equal(await mochi.getByRole('button', { name: 'Search this channel' }).count(), 0);

    // Files. A photo says nothing of where it was taken, and is the right way up.
    const photo = Buffer.from(await mochi.evaluate(async () => {
      const canvas = Object.assign(document.createElement('canvas'), { width: 640, height: 320 });
      const draw = canvas.getContext('2d');
      draw.fillStyle = '#c33';
      draw.fillRect(0, 0, 320, 320);
      draw.fillStyle = '#39c';
      draw.fillRect(320, 0, 320, 320);
      const plain = new Uint8Array(await (await new Promise((yes) => canvas.toBlob(yes, 'image/jpeg'))).arrayBuffer());
      // Turned a quarter, and with a place in it.
      const letters = (text) => [...text].map((letter) => letter.charCodeAt(0));
      const exif = [...letters('Exif\0\0'), 0x4d, 0x4d, 0, 0x2a, 0, 0, 0, 8, 0, 1, 1, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0, ...letters('GPS 52.37 4.89')];
      return [...plain.subarray(0, 2), 0xff, 0xe1, 0, exif.length + 2, ...exif, ...plain.subarray(2)];
    }));
    const letter = Buffer.from('Dig under the third root. '.repeat(400));
    const chooser = mochi.waitForEvent('filechooser');
    await button(mochi, 'Attach files').click();
    await (await chooser).setFiles([{ name: 'oak.jpg', mimeType: 'image/jpeg', buffer: photo }, { name: 'letter.txt', mimeType: 'text/plain', buffer: letter }, { name: 'purr.wav', mimeType: 'audio/wav', buffer: wav() }, { name: 'broken.png', mimeType: 'image/png', buffer: Buffer.from([137, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3]) }]);
    await mochi.locator('.chosen li', { hasText: 'broken.png' }).getByText("That kind of picture can't be taken").waitFor();
    await button(mochi, 'Remove broken.png').click();
    await mochi.waitForFunction(() => !document.querySelector('.chosen progress'));
    await say(mochi, 'Look');
    const row = message(luna, 'Look');
    await luna.waitForFunction(() => document.querySelector('.files img')?.naturalWidth > 0);
    const shape = await luna.evaluate(() => { const { naturalWidth, naturalHeight, src } = document.querySelector('.files img'); return [naturalWidth, naturalHeight, src.split(':')[0]]; });
    assert.deepEqual(shape, [320, 640, 'blob'], 'the right way up, and opened here');
    await button(luna, 'Look at oak.jpg').click();
    const keeping = luna.waitForEvent('download');
    await button(luna, 'Save oak.jpg').click();
    const left = readFileSync(await (await keeping).path());
    assert.deepEqual([left.includes('GPS'), left.length > 500], [false, true], 'the place is gone');
    await luna.keyboard.press('Escape');
    const saving = luna.waitForEvent('download');
    await button(luna, 'Save letter.txt').click();
    const saved = await saving;
    assert.equal(saved.suggestedFilename(), 'letter.txt');
    assert.equal(readFileSync(await saved.path()).equals(letter), true, 'all of it, as it was');
    await button(luna, 'Play purr.wav').click();
    await row.locator('audio[src^="blob:"]').waitFor({ state: 'attached' });
    assert.equal(sql("select count(*) from media where type <> 'application/octet-stream' and hash in (select x.hash from message_media x join messages m on m.id = x.message where m.secret is not null)"), '0', 'the server knows of no kind');
    assert.equal(sql("select count(*) from messages where secret is not null and (position('letter.txt'::bytea in secret) > 0 or position('letter.txt'::bytea in files) > 0)"), '0', 'nor of a name');
    await shot(luna, 'dm');

    // Another tab is the same device, and reads and writes too. It goes on when the first is gone.
    const tab = await luna.context().newPage();
    listen('laurel, second tab', tab);
    await tab.goto(luna.url());
    await seen(tab, 'Meet me by the old oak');
    await say(tab, 'From the other tab');
    await seen(mochi, 'From the other tab');
    await say(mochi, 'Heard');
    await seen(tab, 'Heard');
    await seen(luna, 'Heard');
    await wait(500);
    await luna.close();
    await say(mochi, 'Still there?');
    await seen(tab, 'Still there?');
    await say(tab, 'Still here');
    await seen(mochi, 'Still here');
    await wait(1500);
    await tab.reload();
    await seen(tab, 'Still here');
    assert.equal(await tab.locator('.text.gone').count(), 0, 'all of it opens again');

    // They check each other: both see the same numbers.
    const numbers = async (page, name) => {
      await button(page, 'Who is in this').click();
      await button(page, "Check it's them").click();
      const found = await page.locator('.digits').textContent();
      await shot(page, `dm-check-${name}`);
      await page.keyboard.press('Escape');
      return found;
    };
    const [one, other] = [await numbers(mochi, 'juniper'), await numbers(tab, 'laurel')];
    assert.match(one, /^(\d{5} ?){8}$/);
    assert.equal(one, other);

    // A group, from the list. Who is added later sees what comes from then on.
    await button(mochi, 'New message').click();
    await mochi.getByRole('switch', { name: 'laurel' }).click();
    await mochi.getByRole('switch', { name: 'myrtle' }).click();
    await shot(mochi, 'dm-new');
    await button(mochi, 'Write to them').click();
    await mochi.getByPlaceholder('Message laurel, myrtle').waitFor();
    await say(mochi, 'All three of us');
    await button(tofu, 'Direct messages, 1 unread').click();
    await tofu.locator('.channel.dm button').first().click();
    await seen(tofu, 'All three of us');
    await say(tofu, 'So it is');
    await seen(mochi, 'So it is');
    await button(mochi, 'Who is in this').click();
    await field(mochi, 'What the group is called').fill('Night watch');
    await button(mochi, 'Rename it').click();
    await tofu.getByPlaceholder('Message Night watch').waitFor();
    await button(tofu, 'Who is in this').click();
    await button(tofu, 'Leave this group').click();
    await button(tofu, 'Leave').click();
    await tofu.getByText("You haven't written to anyone yet.").waitFor();
    await mochi.keyboard.press('Escape');
    await say(mochi, 'Two of us now');
    await tab.locator('.channel.dm button', { hasText: 'Night watch' }).click();
    await seen(tab, 'Two of us now');
    await tab.getByPlaceholder('Message Night watch').waitFor();
  },

  /** What opens someone's DMs: the recovery key, another device, or starting over without either. */
  async keys() {
    const mochi = await signUp('aster');
    await makeSpace(mochi, 'Lab');
    const link = await invite(mochi);
    const luna = await signUp('zinnia');
    await join_(luna, link);
    await luna.getByPlaceholder('Message #general').waitFor();
    await luna.locator('.member', { hasText: 'aster' }).click();
    await button(luna, 'Write to aster').click();
    await luna.getByPlaceholder('Message aster').waitFor();
    await say(luna, 'The first secret');
    await button(mochi, 'Direct messages, 1 unread').click();
    await mochi.locator('.channel.dm button').first().click();
    await seen(mochi, 'The first secret');

    // The words are shown once, and one of them is asked for.
    await button(luna, 'Make a recovery key').click();
    await button(luna, 'Make a recovery key').last().click();
    const words = await luna.locator('.words li').allTextContents();
    assert.equal(words.length, 12);
    await shot(luna, 'recovery-key');
    await button(luna, 'I have written them down').click();
    const at = Number((await luna.locator('.codes label').textContent()).match(/\d+/)[0]) - 1;
    await luna.locator('.codes input').fill('wrong');
    await button(luna, 'Turn it on').click();
    await luna.getByText("That isn't the word.").waitFor();
    await luna.locator('.codes input').fill(words[at]);
    await button(luna, 'Turn it on').click();
    await luna.getByText('Your recovery key works from now on.').waitFor();
    await luna.keyboard.press('Escape');
    await button(luna, 'Make a recovery key').waitFor({ state: 'detached' });

    const enter = async (label) => {
      const page = await device(label);
      await page.goto(origin);
      await field(page, 'Name').fill('zinnia');
      await field(page, 'Password').fill(password);
      await button(page, 'Sign in').click();
      await page.locator('.shell').waitFor();
      const seenIt = button(page, "I've seen this");
      if (await seenIt.waitFor({ timeout: 1500 }).then(() => true, () => false)) await seenIt.click();
      await page.getByRole('button', { name: /^Direct messages/ }).first().click();
      await page.locator('.channel.dm button').first().click();
      await page.getByText("This device can't open this message.").first().waitFor();
      return page;
    };
    // With the words.
    const phone = await enter('zinnia, phone');
    await shot(phone, 'dm-locked');
    await button(phone, 'Unlock them').first().click();
    await field(phone, 'Your recovery key').fill(words.toReversed().join(' '));
    await button(phone, 'Open them').click();
    await phone.getByText("That isn't your recovery key.").waitFor();
    await shot(phone, 'dm-unlock');
    await field(phone, 'Your recovery key').fill(` ${words.join('  ').toUpperCase()} `);
    await button(phone, 'Open them').click();
    await phone.getByText('Your messages are open on this device.').waitFor();
    await phone.keyboard.press('Escape');
    await seen(phone, 'The first secret');
    // The box wasn't there when the channel was opened, and still takes files.
    const chooser = phone.waitForEvent('filechooser');
    await button(phone, 'Attach files').click();
    await (await chooser).setFiles({ name: 'moon.png', mimeType: 'image/png', buffer: png(90, 60) });
    await phone.waitForFunction(() => document.querySelector('.chosen li') && !document.querySelector('.chosen progress'));
    await say(phone, 'From the phone');
    await seen(mochi, 'From the phone');
    await mochi.waitForFunction(() => document.querySelector('.files img')?.naturalWidth === 90);

    // With another device, by the code the new one shows.
    const laptop = await enter('zinnia, laptop');
    await button(laptop, 'Unlock them').first().click();
    await button(laptop, 'Ask my other devices').click();
    const code = await laptop.locator('.digits').textContent();
    await shot(laptop, 'dm-ask');
    await button(luna, 'Look at it').click();
    await field(luna, 'The code it shows').fill('AAAAA-AAAAA');
    await button(luna, 'Let it in').click();
    await luna.getByText("That isn't the code it shows.").waitFor();
    await shot(luna, 'dm-let-in');
    await field(luna, 'The code it shows').fill(code.toLowerCase());
    await button(luna, 'Let it in').click();
    await laptop.getByText('This device can open your direct messages.').waitFor();
    await laptop.keyboard.press('Escape');
    await seen(laptop, 'The first secret');
    await seen(laptop, 'From the phone');

    // With neither: the old ones stay closed, and the other person is told.
    const last = await enter('zinnia, last');
    await button(last, 'Unlock them').first().click();
    await button(last, 'Start over with new keys').click();
    await shot(last, 'dm-start-over');
    await button(last, 'Lose them and start over').click();
    await last.getByText('This device can open your direct messages.').waitFor();
    await last.keyboard.press('Escape');
    await say(last, 'Everything was lost');
    await seen(mochi, 'Everything was lost');
    await mochi.getByRole('alert').getByText('has new keys').waitFor();
    await shot(mochi, 'dm-changed');
    await button(mochi, 'OK').click();
    await mochi.getByRole('alert').waitFor({ state: 'detached' });
    await say(mochi, 'Welcome back');
    await seen(last, 'Welcome back');
    assert.equal(await last.getByText("This device can't open this message.").count(), 2, 'the old ones stay closed');
  },

  /** On a phone there is one pane at a time, and the back button goes back. */
  async phone() {
    const page = await signUp('thyme', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true });
    await makeSpace(page, 'Garden');
    assert.equal(await page.locator('.channels').isVisible(), false);
    await say(page, 'From a phone');
    // Enter makes a new line there; the button sends.
    assert.equal(await page.locator('.composer textarea').inputValue(), 'From a phone\n');
    await button(page, 'Send').click();
    await seen(page, 'From a phone');
    await shot(page, 'phone');
    await button(page, 'Back to the channels').click();
    await page.locator('.channels').waitFor();
    await shot(page, 'phone-list');
    await page.locator('.channel button', { hasText: 'general' }).first().click();
    await seen(page, 'From a phone');
    await page.goBack();
    await page.locator('.channels').waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, 'nothing sticks out');
  },

  /** Files: picked, pasted and dropped, shown with their room kept, and gone with their message. */
  async files() {
    const anise = await signUp('anise');
    await makeSpace(anise, 'Studio');
    const link = await invite(anise);
    const dill = await signUp('dill');
    await join_(dill, link);
    await dill.getByPlaceholder('Message #general').waitFor();

    const choose = async (...files) => {
      const chooser = anise.waitForEvent('filechooser');
      await button(anise, 'Attach files').click();
      await (await chooser).setFiles(files.map(([name, mimeType, buffer]) => ({ name, mimeType, buffer })));
    };
    // Nine megabytes go in two parts, and more than the server takes is refused.
    const notes = Buffer.alloc(9 * 1024 * 1024, 'notes ');
    await choose(['wall.png', 'image/png', png(800, 500)], ['notes.txt', 'text/plain', notes], ['purr.wav', 'audio/wav', wav()], ['huge.bin', 'application/octet-stream', Buffer.alloc(21 * 1024 * 1024)]);
    const chosen = anise.locator('.chosen li');
    await chosen.filter({ hasText: 'huge.bin' }).getByText('Too large for this server.').waitFor();
    await chosen.filter({ hasText: 'notes.txt' }).getByText('9.0 MB').waitFor();
    assert.equal(await button(anise, 'Send').isDisabled(), true, 'not while one has failed');
    await shot(anise, 'attaching');
    await button(anise, 'Remove huge.bin').click();
    await say(anise, 'Look at this');
    await seen(dill, 'Look at this');
    const row = message(dill, 'Look at this');
    const box = () => row.locator('.picture').boundingBox();
    const before = await box();
    assert.equal(Math.round((before.width / before.height) * 10), 16, `its own shape, ${before.width} by ${before.height}`);
    await dill.waitForFunction(() => document.querySelector('.files img')?.naturalWidth > 0);
    assert.deepEqual(await box(), before, 'nothing moved when it came');
    await row.locator('audio[src]').waitFor({ state: 'attached' });
    const download = row.locator('a.download');
    await download.getByText('notes.txt').waitFor();
    await dill.waitForFunction(() => document.querySelector('a.download')?.getAttribute('href'));
    const got = await dill.request.get(new URL(await download.getAttribute('href'), origin).href);
    assert.equal((await got.body()).equals(notes), true, 'all of it, as it was');
    assert.match(got.headers()['content-disposition'], /^attachment/);
    await shot(dill, 'files');
    await button(dill, 'Look at wall.png').click();
    await dill.waitForFunction(() => document.querySelector('.viewer img')?.naturalWidth === 800);
    await shot(dill, 'viewer');
    await dill.keyboard.press('Escape');
    await dill.locator('dialog').waitFor({ state: 'detached' });

    // Dropped on the box, and pasted into it.
    const hand = (type) => anise.locator('.composer textarea').evaluate((field, [type, bytes]) => {
      const data = new DataTransfer();
      data.items.add(new File([new Uint8Array(bytes)], `${type}.png`, { type: 'image/png' }));
      field.dispatchEvent(type === 'paste' ? new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }) : new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
    }, [type, [...png(64, 64)]]);
    await hand('drop');
    await hand('paste');
    await chosen.filter({ hasText: 'drop.png' }).locator('small').waitFor();
    await chosen.filter({ hasText: 'paste.png' }).locator('small').waitFor();
    await button(anise, 'Remove drop.png').click();
    await button(anise, 'Send').click();
    await dill.locator('.line .row').nth(1).locator('.picture img').waitFor();

    // With its message goes the file.
    const address = await row.locator('.picture img').getAttribute('src');
    await message(anise, 'Look at this').hover();
    await button(anise, 'Delete').click();
    await button(anise, 'Delete it').click();
    await dill.locator('.text.gone').waitFor();
    assert.equal((await dill.request.get(new URL(address, origin).href)).status(), 404);
  },

  /** A Space's own emotes: added, written, chosen, renamed and deleted. */
  async emotes() {
    const sage = await signUp('sage');
    await makeSpace(sage, 'Meadow');
    const link = await invite(sage);
    const rue = await signUp('rue');
    await join_(rue, link);

    const settings = async () => {
      await sage.locator('.channels .title').click();
      await sage.getByRole('tab', { name: 'Emotes' }).click();
    };
    await settings();
    const chooser = sage.waitForEvent('filechooser');
    await button(sage, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'Blob Cat.png', mimeType: 'image/png', buffer: png(64, 64) });
    await sage.waitForFunction(() => document.querySelector('dialog input:not([type])')?.value === 'blob_cat' || document.querySelector('dialog input[type="text"]')?.value === 'blob_cat');
    await field(sage, 'Name').fill('blob');
    await button(sage, 'Add the emote').click();
    await sage.locator('.things li', { hasText: ':blob:' }).waitFor();
    await sage.waitForFunction(() => document.querySelector('.things .emote img')?.naturalWidth > 0);
    await shot(sage, 'emote-settings');
    await sage.keyboard.press('Escape');

    // Completed from its first letters, and chosen from the list.
    const box = sage.locator('.composer textarea');
    await box.pressSequentially('hello :bl');
    await sage.getByRole('option', { name: ':blob:' }).waitFor();
    await box.press('Enter');
    await sage.waitForFunction(() => document.querySelector('.composer textarea').value === 'hello :blob: ');
    await box.press('Enter');
    await rue.locator('.line .emote img[alt=":blob:"]').waitFor();
    await button(sage, 'Emotes').click();
    await button(sage, 'blob').click();
    await sage.waitForFunction(() => document.querySelector('.composer textarea').value === ':blob: ');
    await box.press('Enter');
    await rue.locator('.text.large .emote img').waitFor();
    assert.equal((await rue.locator('.text.large .emote').boundingBox()).width, 44, 'larger on their own');
    await shot(rue, 'emotes');
    // What is edited is written by name, and stays an emote.
    await box.press('ArrowUp');
    assert.equal(await sage.locator('.editor textarea').inputValue(), ':blob:');
    await sage.locator('.editor textarea').press('Escape');

    await settings();
    await button(sage, 'Rename blob').click();
    await field(sage, 'New name').fill('round');
    await button(sage, 'Save').click();
    await rue.locator('.line .emote img[alt=":round:"]').first().waitFor();
    await button(sage, 'Delete round').click();
    await sage.getByText('0 of').waitFor();
    await rue.locator('.line .emote').first().waitFor({ state: 'detached' });
    assert.equal((await texts(rue)).filter((text) => text.includes(':blob:')).length, 2, 'its name between colons');
    await sage.getByRole('tab', { name: 'Audit log' }).click();
    await sage.getByText('deleted the emote round').waitFor();
  },

  /** A link's preview: read by the server, so that a reader's browser never asks the site. */
  async embeds() {
    const bay = await signUp('bay');
    await makeSpace(bay, 'Harbour');
    const link = await invite(bay);
    const kelp = await signUp('kelp');
    await join_(kelp, link);
    const asked = [];
    for (const page of [bay, kelp]) page.on('request', (request) => /cats\.test/.test(request.url()) && asked.push(request.url()));

    await say(bay, 'See http://cats.test/cat');
    const embed = message(kelp, 'See').locator('.embed');
    await embed.locator('.title', { hasText: 'A cat on a <b>wall</b>' }).waitFor();
    await embed.getByText('It sits there & looks.').waitFor();
    await kelp.waitForFunction(() => document.querySelector('.embed .picture img')?.naturalWidth > 0);
    assert.equal(await embed.locator('.title b').count(), 0, 'text, never HTML');
    assert.equal(await button(kelp, 'Remove this preview').count(), 0, "only the writer's to remove");
    assert.deepEqual(asked, []);
    await shot(kelp, 'embed');
    await say(bay, 'Not this one <http://cats.test/cat>');
    await seen(kelp, 'Not this one');
    await button(bay, 'Remove this preview').click();
    await embed.waitFor({ state: 'detached' });
    assert.equal(await kelp.locator('.embed').count(), 0);
  },

  /** Finding an old message and being taken to it, in the middle of a long channel. */
  async search() {
    const page = await signUp('cress');
    await makeSpace(page, 'Library');
    const [, , , , space, channel] = page.url().split('/');
    seed(sql, space, channel, 'cress', 700);
    sql(`update messages set text = 'Message 120. A zebra went by.' where channel = '${channel}' and text like 'Message 120.%'`);
    const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, colorScheme: 'dark', storageState: await page.context().storageState() });
    context.setDefaultTimeout(8000);
    const reader = await context.newPage();
    listen('cress, searching', reader);
    await reader.goto(`${origin}/s/${space}/${channel}`);
    await seen(reader, 'Message 700.');

    await button(reader, 'Search this Space').click();
    await field(reader, 'Words').fill('zebr');
    await button(reader, 'Search').click();
    const hit = reader.locator('.hits button');
    await hit.filter({ hasText: 'A zebra went by.' }).waitFor();
    assert.equal(await hit.count(), 1);
    await shot(reader, 'search');
    await hit.click();
    await seen(reader, 'Message 120.');
    await reader.waitForFunction(() => {
      const row = [...document.querySelectorAll('.line .row')].find((row) => row.textContent.includes('zebra'));
      const list = document.querySelector('.scroller').getBoundingClientRect();
      const at = row?.getBoundingClientRect();
      return at && at.top >= list.top && at.bottom <= list.bottom;
    });
    await shot(reader, 'found');
    // Older from there, to the start, and then on to the newest, with nothing missing and nothing jumping.
    const back = await reader.evaluate(scrollBack);
    assert.equal(back.numbers[0], 1);
    assert.deepEqual(back.numbers, back.numbers.map((_, at) => at + 1), 'in order');
    assert.deepEqual(back.jumps, [], 'nothing jumps going back');
    const on = await reader.evaluate(scrollOn);
    assert.equal(on.numbers.at(-1), 700);
    assert.equal(on.numbers.length, 700, `all of them, ${on.numbers.length}`);
    assert(on.most <= 220, `${on.most} messages in the page at once`);
    assert.deepEqual(on.jumps, [], 'nothing jumps going on');

    // And from there back to an old one, and straight to the newest.
    await button(reader, 'Search this channel').click();
    await field(reader, 'Words').fill('zebra');
    await button(reader, 'Search').click();
    await hit.click();
    await seen(reader, 'A zebra went by.');
    await button(reader, 'To the newest').click();
    await seen(reader, 'Message 700.');
    await say(reader, 'Back again');
    await seen(reader, 'Back again');
    await context.close();
  },

  /** The new screens on a phone, in the light. */
  async pocket() {
    const page = await signUp('lovage', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true, colorScheme: 'light' });
    await makeSpace(page, 'Pocket');
    const chooser = page.waitForEvent('filechooser');
    await button(page, 'Attach files').click();
    await (await chooser).setFiles([{ name: 'a very long name of a picture of a wall.png', mimeType: 'image/png', buffer: png(900, 1400) }, { name: 'list.pdf', mimeType: 'application/pdf', buffer: Buffer.from('%PDF-1.4') }]);
    await page.locator('.chosen li small').nth(1).waitFor();
    await shot(page, 'phone-attaching');
    await page.locator('.composer textarea').fill('See http://cats.test/cat');
    await button(page, 'Send').click();
    await page.waitForFunction(() => [...document.querySelectorAll('.files img, .embed img')].length === 2 && [...document.images].every((image) => image.naturalWidth > 0));
    await shot(page, 'phone-files');
    assert.equal(await page.evaluate(() => [...document.querySelectorAll('.files *, .embed, .embed *')].every((part) => part.getBoundingClientRect().right <= innerWidth)), true, 'nothing sticks out');
    await button(page, 'Search this channel').click();
    await field(page, 'Words').fill('cat');
    await button(page, 'Search').click();
    await page.locator('.hits li').waitFor();
    await shot(page, 'phone-search');
    await button(page, 'Close').click();
    await page.locator('.composer textarea').fill('Hello @');
    await page.getByRole('option', { name: /@everyone/ }).waitFor();
    await shot(page, 'phone-offers');
    await page.getByRole('option', { name: /@everyone/ }).click();
    await button(page, 'Send').click();
    await page.locator('.mention', { hasText: '@everyone' }).waitFor();
    await button(page, 'Notifications').click();
    await page.getByLabel('Notify me about').waitFor();
    await shot(page, 'phone-level');
    await button(page, 'Your settings').click();
    await page.getByRole('tab', { name: 'Notifications' }).click();
    await page.getByRole('switch', { name: 'Notify me on this device' }).waitFor();
    await shot(page, 'phone-notifications');
    await button(page, 'Close').click();
    await button(page, 'Back to the channels').click();
    await page.locator('.channels .title').click();
    await page.getByLabel('Notify me about').waitFor();
    await shot(page, 'phone-space-level');
  },
};

/** In the page: scrolls up to the start at a steady pace, and notes every message and every jump. */
async function scrollBack() {
  const list = document.querySelector('.scroller');
  const numbers = new Set();
  const jumps = [];
  let most = 0;
  const frame = () => new Promise((done) => requestAnimationFrame(done));
  const rows = () => new Map([...list.querySelectorAll('.line .text')].map((row) => [Number(row.textContent.match(/^Message (\d+)\./)?.[1]), row.getBoundingClientRect().top]));
  let still = 0;
  while (still < 60) {
    const before = rows();
    const top = list.scrollTop;
    list.scrollTop = top - 160;
    const moved = top - list.scrollTop;
    still = list.dataset.first === 'true' && moved === 0 ? still + 1 : 0;
    await frame();
    await frame();
    const after = rows();
    most = Math.max(most, after.size);
    for (const [number, at] of after) {
      if (number) numbers.add(number);
      const was = before.get(number);
      if (was !== undefined && at > 0 && at < innerHeight && Math.abs(at - was - moved) > 1 && jumps.length < 5) jumps.push([number, Math.round(at - was - moved)]);
    }
  }
  return { numbers: [...numbers].sort((a, b) => a - b), jumps, most };
}

/** In the page: scrolls down to the newest, and notes the same. */
async function scrollOn() {
  const list = document.querySelector('.scroller');
  const numbers = new Set();
  const jumps = [];
  let most = 0;
  const frame = () => new Promise((done) => requestAnimationFrame(done));
  const rows = () => new Map([...list.querySelectorAll('.line .text')].map((row) => [Number(row.textContent.match(/^Message (\d+)\./)?.[1]), row.getBoundingClientRect().top]));
  for (const number of rows().keys()) numbers.add(number);
  // From the start again.
  let still = 0;
  while (still < 60) {
    const before = rows();
    const top = list.scrollTop;
    list.scrollTop = top + 160;
    const moved = top - list.scrollTop;
    still = list.dataset.last === 'true' && moved === 0 ? still + 1 : 0;
    await frame();
    await frame();
    const after = rows();
    most = Math.max(most, after.size);
    for (const [number, at] of after) {
      if (number) numbers.add(number);
      const was = before.get(number);
      if (was !== undefined && at > 0 && at < innerHeight && Math.abs(at - was - moved) > 1 && jumps.length < 5) jumps.push([number, Math.round(at - was - moved)]);
    }
  }
  return { numbers: [...numbers].sort((a, b) => a - b), jumps, most };
}

/** A second of a quiet tone. */
function wav() {
  const head = Buffer.alloc(44);
  head.write('RIFF');
  head.writeUInt32LE(36 + 8000, 4);
  head.write('WAVEfmt ', 8);
  [16, 0x10001].forEach((value, at) => head.writeUInt32LE(value, 16 + at * 4));
  head.writeUInt32LE(8000, 24);
  head.writeUInt32LE(8000, 28);
  head.writeUInt32LE(0x80001, 32);
  head.write('data', 36);
  head.writeUInt32LE(8000, 40);
  return Buffer.concat([head, Buffer.alloc(8000, 128)]);
}

/** The code an authenticator app shows for a secret now. */
function totp(secret) {
  const bits = [...secret.replaceAll(/[\s=]/g, '')].map((letter) => 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(letter).toString(2).padStart(5, '0')).join('');
  const key = Buffer.from(bits.match(/.{8}/g).map((byte) => parseInt(byte, 2)));
  const step = Buffer.alloc(8);
  step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30000)));
  const hash = createHmac('sha1', key).update(step).digest();
  return String((hash.readUInt32BE(hash[19] & 15) & 0x7fffffff) % 1e6).padStart(6, '0');
}

try {
  const run = Object.entries(parts).filter(([name]) => !only || name === only);
  assert(run.length, `there is no part called ${only}`);
  const results = await Promise.allSettled(run.map(([, part]) => part()));
  results.forEach((result, at) => console.log(result.status === 'fulfilled' ? 'ok  ' : 'FAIL', run[at][0], result.reason ? `\n${result.reason.stack}` : ''));
  if (process.env.SHOTS && results.some((result) => result.reason)) await Promise.all(browser.contexts().flatMap((context, at) => context.pages().map((page) => page.screenshot({ path: join(process.env.SHOTS, `end-${at}.png`) }).catch(() => {}))));
  for (const line of new Set(wrong)) console.log('the page said:', line);
  process.exitCode = results.every((result) => result.status === 'fulfilled') && !wrong.length ? 0 : 1;
} finally {
  await browser.close();
  await whole?.close();
  await server.drop();
  site.close();
}
