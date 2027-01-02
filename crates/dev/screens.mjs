// The real screens in a real browser against the real server: people signing up, talking and running a Space.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server --features test-sites --example test-server && cargo build -p purrlor-server
//   node dev/web.mjs                                       (all in crates/)
//   node crates/dev/screens.mjs [part…]                   (needs apps/web's npm ci, for Playwright)
//
// Each part is a story with people of its own, and they run side by side. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { createDecipheriv, createECDH, createHmac, hkdfSync, randomBytes, randomUUID } from 'node:crypto';
import { execFile } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism, tmpdir } from 'node:os';
import { createServer } from 'node:http';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { createContext, runInContext } from 'node:vm';
import { crc32, deflateSync } from 'node:zlib';
import { everything, chromium, passkeyDevice, seed, mailbox, start } from './server.mjs';

const only = process.argv.slice(2);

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
/** `WEB=folder` tries another build. */
const web = resolve(process.env.WEB ?? join(import.meta.dirname, '../target/web'));
// The server's own terms, once the story about them has written some.
const own = mkdtempSync(join(tmpdir(), 'purrlor-terms-'));
const server = await start('screens', { PURRLOR_TERMS: join(own, 'terms.html'), PURRLOR_WEB: web, PURRLOR_TEST_SITE: `127.0.0.1:${site.address().port}`, PURRLOR_UPLOAD_LIMIT: '20', PURRLOR_BEHIND_PROXY: 'on' });
const { origin, sql } = server;
const browser = await chromium.launch();
const password = 'correct horse battery';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
/** How long a story waits for something. A GitHub machine is a slow one, and speed is measured by speed.mjs. */
const PATIENCE = process.env.CI ? 25_000 : 8000;
const wrong = [];
/** Whose page is made to fail on purpose. */
const meant = new Set();
const spoke = new Map();
// What a story stopped waiting for because something else in it failed. It mustn't end the others.
process.on('unhandledRejection', (error) => wrong.push(`nobody waited for: ${error.message}`));
/** A second browser, which the story about notifications needs. */
let whole;

/** A device of one person's. Anything the page complains about fails the test. */
let devices = 0;
async function device(name, { on = browser, ...options } = {}) {
  // Each from an address of its own, as if behind a proxy: only so many accounts are made from one.
  const context = await on.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', extraHTTPHeaders: { 'x-forwarded-for': `10.0.0.${++devices}` }, ...options });
  await everything(context);
  context.setDefaultTimeout(PATIENCE);
  const page = await context.newPage();
  listen(name, page);
  await passkeyDevice(page);
  return page;
}
function listen(name, page) {
  page.on('pageerror', (error) => meant.has(name) || wrong.push(`${name}: ${error.message} (${(error.stack ?? '').split('\n').filter((line) => /^\s+at /.test(line)).slice(0, 12).map((line) => line.trim().replace(/https?:\S*\//, '')).join(' < ')})`));
  // When something last went over its connection, for `settled`.
  page.on('domcontentloaded', () => spoke.delete(page));
  page.on('websocket', (socket) => {
    const now = () => spoke.set(page, Date.now());
    now();
    socket.on('framesent', now).on('framereceived', now);
  });
  page.on('console', (line) => {
    const text = line.text();
    if (['error', 'warning'].includes(line.type()) && !/Failed to load resource|WebSocket connection|WebSocket is already|preload/.test(text) && !meant.has(name)) wrong.push(`${name}: ${text}`);
  });
}
const shot = async (page, name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `${name}.png`) });
/** Chooses something in the menu that opens from one's own picture. */
const you = async (page, what) => {
  await page.getByRole('button', { name: 'You and your settings' }).click();
  await page.locator('#self-menu').getByRole('button', { name: what }).click();
};
const button = (page, name, options = {}) => page.getByRole('button', { name, exact: true, ...options });
const field = (page, name) => page.getByLabel(name, { exact: true });

const signedUp = new Set();
async function signUp(name, options) {
  assert(!signedUp.has(name), `two stories sign up as ${name}`);
  signedUp.add(name);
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

/**
 * The notifications the browser is showing for this page. Chromium forgets one for which it is asked just while it comes
 * on the screen, so first wait for it with `shown`.
 */
const notifications = (page) => page.evaluate(async () => {
  const registration = await navigator.serviceWorker.getRegistration();
  return ((await registration?.getNotifications()) ?? []).map(({ title, body, tag, data }) => ({ title, body, tag, url: data?.url }));
});
/** One that the page shows after `lookAway`, by its tag. */
const shown = async (page, tag) => {
  await eventually(() => page.evaluate((tag) => window.told.includes(tag), tag), `a notification with the tag ${tag}`);
  await wait(1000);
  return (await notifications(page)).find((one) => one.tag === tag);
};
/** Waits until a page has told the server what it wants to hear of, and has heard the rest. */
const settled = (page) => {
  const from = Date.now();
  return eventually(() => Date.now() - Math.max(from, spoke.get(page) ?? Infinity) > 500, 'the connection is quiet');
};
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
  // For `shown`, what the page has shown.
  if (!window.told) {
    window.told = [];
    const show = ServiceWorkerRegistration.prototype.showNotification;
    ServiceWorkerRegistration.prototype.showNotification = function (title, options) {
      return show.call(this, title, options).then(() => void window.told.push(options.tag));
    };
  }
  document.hasFocus = () => !away;
  dispatchEvent(new Event(away ? 'blur' : 'focus'));
}, away);

/** A post on the screen, by what it says. */
const post = (page, text) => page.locator('article.post:not(.unsent)').filter({ has: page.locator('.text', { hasText: text }) });
/** Finds a post on the page for people who aren't signed in, where other stories may have put more than a page above it. */
const reach = async (page, text) => {
  const older = button(page, 'Older posts');
  await post(page, text).or(older).first().waitFor();
  while (!(await post(page, text).count())) {
    const before = await page.locator('article.post').count();
    await older.click();
    await eventually(async () => (await page.locator('article.post').count()) > before, 'older posts');
  }
};
/** Writes a post in the box at the top of the feed on the screen. */
const write = async (page, text, who) => {
  const form = page.locator('.column > .writer');
  if (who) await form.getByLabel('Who sees it').selectOption({ label: who });
  await form.locator('textarea').fill(text);
  await form.getByRole('button', { name: 'Post', exact: true }).click();
  await eventually(async () => (await form.locator('textarea').inputValue()) === '', 'taken');
};
/** Changes a text that is open for changing. The old one is put in the box a moment after it opens. */
async function rewrite(page, text) {
  const box = page.getByRole('textbox', { name: 'Change the text' });
  await eventually(async () => (await box.inputValue()) !== '', 'the old text is there');
  await box.fill(text);
  await button(page, 'Save').click();
}
/** Puts many posts in a Space, as if they had been written over the last days. */
function seedPosts(space, by, count, called) {
  sql(`with clock as (update feed_clock set last = last + ${count} returning last - ${count} as before)
    insert into posts (id, account, n, at, audience, space, text)
    select gen_random_uuid(), a.id, before + i, (extract(epoch from now()) * 1000)::bigint - (${count} - i)::bigint * 400000, 'space', '${space}',
      '${called} ' || i || '. ' || repeat('Words of a post that may be long. ', i * 7 % 11) from clock, accounts a, generate_series(1, ${count}) i where a.name = '${by}'`);
}

/** Scrolls a feed from one end to the other (1 down, -1 up), or only so many steps. Says which posts went by, any post
 *  that moved other than by the scrolling or went from the screen, and the most that were drawn at once. Run in the page. */
async function walkFeed([way, far = Infinity]) {
  const feed = document.querySelector('.feed');
  // Looks when a frame is about to be painted, after the page has corrected its place: on a busy computer much may have
  // changed since the last one that nobody has seen.
  const frame = () => new Promise((done) => setTimeout(() => requestAnimationFrame(() => {
    const painting = new ResizeObserver(() => {
      painting.disconnect();
      done();
    });
    painting.observe(feed);
  }), 30));
  // Where in the feed each is: after three seconds without a connection a line that says so takes room above all of it.
  const places = () => {
    const edge = feed.getBoundingClientRect().top;
    return new Map([...feed.querySelectorAll('article.post')].map((post) => [post.closest('.slot').dataset.post, [post.getBoundingClientRect().top - edge, post.textContent]]));
  };
  const [numbers, jumps, gone] = [new Set(), [], []];
  let [most, still, steps] = [0, 0, 0];
  await frame();
  while (still < 40 && steps < far) {
    const before = places();
    const top = feed.scrollTop;
    feed.scrollTop = top + way * 150;
    const moved = feed.scrollTop - top;
    await frame();
    await frame();
    const after = places();
    most = Math.max(most, after.size);
    for (const [id, [at, text]] of after) {
      const number = text.match(/Entry (\d+)\./)?.[1];
      if (number) numbers.add(+number);
      const was = before.get(id);
      if (was && at > 0 && at < feed.clientHeight && Math.abs(at - was[0] + moved) > 2 && jumps.length < 5) jumps.push([number, Math.round(at - was[0] + moved)]);
    }
    // What was on the screen and still should be.
    for (const [id, [at, text]] of before) if (!after.has(id) && at - moved > 0 && at - moved < feed.clientHeight) gone.push(text.match(/(Entry|Newer) \d+/)?.[0]);
    still = moved === 0 ? still + 1 : 0;
    // A story may have something happen on the way.
    if (++steps === 12) window.underWay?.();
  }
  return { numbers: [...numbers].sort((a, b) => a - b), jumps, gone, most };
}

/** The whole browser, which alone shows notifications. */
// Its notifications stay out of the desktop of whoever runs this.
const wholeBrowser = () => (whole ??= chromium.launch({ channel: 'chromium', env: { ...process.env, DBUS_SESSION_BUS_ADDRESS: 'disabled:' } }));

async function turnOnNotifications(page) {
  await you(page, 'Settings');
  await page.getByRole('tab', { name: 'Notifications' }).click();
  await page.getByRole('switch', { name: 'Notify me on this device' }).click();
  // The switch is over at once. It is on when the browser has allowed it and that is kept.
  await page.waitForFunction(() => document.querySelector('.dialog [role=switch]').checked && localStorage.getItem('notify'));
}

const clips = mkdtempSync(join(tmpdir(), 'purrlor-clips-'));
/** A small video made by ffmpeg: its test picture, which shows the seconds going by. Nobody else waits for it. */
async function clip(name, seconds, { size = '640x360', rate = '300k', live = false } = {}) {
  const file = join(clips, `${name}.webm`);
  await promisify(execFile)('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'lavfi', '-i', `testsrc=size=${size}:rate=25:duration=${seconds}`, '-f', 'lavfi', '-i', `sine=duration=${seconds}`,
    '-c:v', 'libvpx', '-b:v', rate, '-minrate', rate, '-g', '25', '-deadline', 'realtime', '-cpu-used', '8', '-c:a', 'libopus', '-shortest', ...(live ? ['-live', '1'] : []), file]);
  return file;
}
const choose = async (page, name, files) => {
  const chooser = page.waitForEvent('filechooser');
  await button(page, name).click();
  await (await chooser).setFiles(files);
};
/** Puts a video on WATCH by the window for it, which is open afterwards only if something is wrong. */
async function putOnWatch(page, file, title, { about, who } = {}) {
  await page.getByRole('button', { name: 'Put a video on WATCH' }).first().click();
  const window = page.getByRole('dialog', { name: 'Put a video on WATCH' });
  await choose(page, 'Choose an MP4 or WebM', file);
  await window.getByLabel('Title', { exact: true }).fill(title);
  if (about) await window.getByLabel('Description').fill(about);
  if (who) await window.getByLabel('Who sees it').selectOption({ label: who });
  await window.locator('.thumb-choice img').waitFor();
  await window.getByRole('button', { name: 'Post', exact: true }).click();
  await window.waitFor({ state: 'detached' });
}
const card = (page, title) => page.locator('.video-card').filter({ has: page.locator('h3', { hasText: title }) });
/** What the player of the page is doing. */
const playing = (page) => page.locator('.watch-player video').evaluate((video) => ({ at: video.currentTime, paused: video.paused, muted: video.muted, wide: video.videoWidth, error: video.error?.code ?? 0, length: video.duration }));
const toWatch = async (page) => {
  if (!(await page.locator('.rail').isVisible())) await button(page, 'Back to the channels').click();
  await button(page, 'WATCH').click();
  await page.waitForURL(`${origin}/watch`);
};

/** A phone's screen. */
const phone = { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true };

/** A phone shows the list of channels first. */
async function joinOnPhone(page, link) {
  await page.goto(link);
  await button(page, 'Join').click();
  await page.getByRole('button', { name: /^general/ }).click();
  await page.locator('.composer').waitFor();
}

/** A phone's tools come with a tap on the message, and the rest of what can be done behind one of them. */
async function moreOf(page, text) {
  const row = message(page, text);
  const more = row.getByRole('button', { name: 'More' });
  if (!(await more.isVisible())) await row.locator('.text').click();
  await more.click();
}
/** Where Enter makes a new line. */
async function sayOnPhone(page, text) {
  await page.locator('.composer textarea').fill(text);
  await button(page, 'Send').click();
}

const parts = {
  /** WATCH: putting a video there with a picture taken from it, finding it, watching it, and an address that runs out. */
  async watch() {
    const mochi = await signUp('reedmace');
    await makeSpace(mochi, 'Reeds');
    const pepper = await signUp('duckweed');
    await makeSpace(pepper, 'Pond');
    await toWatch(mochi);
    await mochi.getByText('No videos for everyone yet.').or(mochi.locator('.video-card').first()).waitFor();

    // Something that isn't a video is refused with a sentence, and what was typed isn't thrown away without asking.
    await button(mochi, 'Put a video on WATCH').click();
    const window = mochi.getByRole('dialog', { name: 'Put a video on WATCH' });
    await choose(mochi, 'Choose an MP4 or WebM', { name: 'cat.png', mimeType: 'image/png', buffer: png(600, 315) });
    await mochi.getByText('Choose an MP4 or WebM video.').waitFor();
    await choose(mochi, 'Choose an MP4 or WebM', { name: 'broken.webm', mimeType: 'video/webm', buffer: Buffer.from('not a video at all') });
    await mochi.getByText("This video can't be played here.").waitFor();
    assert.equal(await window.getByRole('button', { name: 'Post', exact: true }).isDisabled(), true);
    await window.getByLabel('Title', { exact: true }).fill('Half made');
    await mochi.keyboard.press('Escape');
    await mochi.getByText("This isn't saved.").waitFor();
    await button(mochi, 'Throw it away').click();
    await window.waitFor({ state: 'detached' });

    const long = await clip('long', 60, { rate: '2500k' });
    await putOnWatch(mochi, long, 'Seconds going by', { about: 'A clock in colours, for the pond.' });
    await card(mochi, 'Seconds going by').locator('img').waitFor();
    assert.equal(await card(mochi, 'Seconds going by').locator('.running').textContent(), '1:00');
    await putOnWatch(mochi, await clip('second', 4, { size: '360x640' }), 'Standing up');
    // A recording says nothing about how long it is, and its length is found all the same.
    await putOnWatch(mochi, await clip('third', 3, { live: true }), 'Only for reeds', { who: 'Reeds' });
    await card(mochi, 'Standing up').waitFor();
    // What is for a Space isn't on WATCH's newest, which is for everyone.
    assert.equal(await card(mochi, 'Only for reeds').count(), 0);
    await eventually(() => sql("select count(*) from posts p join accounts a on a.id = p.account where a.name = 'reedmace' and p.title is not null") === '3', 'all three are there');
    assert.equal(sql("select duration from posts where title = 'Only for reeds'"), '3');
    await shot(mochi, 'watch-latest');

    await toWatch(pepper);
    await card(pepper, 'Seconds going by').locator('img').waitFor();
    await pepper.getByRole('searchbox', { name: 'Search videos' }).fill('pond clock');
    await pepper.getByRole('searchbox', { name: 'Search videos' }).press('Enter');
    await pepper.waitForURL(/\/watch\/search\/pond%20clock$/);
    await card(pepper, 'Seconds going by').waitFor();
    assert.equal(await pepper.locator('.video-card').count(), 1);
    await shot(pepper, 'watch-search');
    await pepper.goBack();
    await pepper.waitForURL(`${origin}/watch`);
    await card(pepper, 'Standing up').waitFor();
    await pepper.getByRole('link', { name: 'Following', exact: true }).click();
    await pepper.getByText('Nothing here yet.').waitFor();
    await pepper.getByRole('link', { name: 'Latest', exact: true }).click();

    // The address of the video is only given part by part here, so that the player has to come back for more.
    let refuse = 0;
    let refused = 0;
    await pepper.route(/\/media\//, async (route) => {
      const range = /bytes=(\d+)-/.exec(route.request().headers().range ?? '');
      if (!range) return route.continue();
      if (refuse > 0) {
        refuse--;
        refused++;
        return route.fulfill({ status: 403, body: 'no' });
      }
      const from = Number(range[1]);
      const answer = await route.fetch({ headers: { ...route.request().headers(), range: `bytes=${from}-${from + 400_000}` } });
      await route.fulfill({ response: answer });
    });
    await card(pepper, 'Seconds going by').locator('h3 a').click();
    await pepper.waitForURL(/\/p\/[0-9a-f-]+$/);
    await pepper.getByRole('heading', { name: 'Seconds going by' }).waitFor();
    await eventually(async () => (await playing(pepper)).at > 1, 'it plays');
    await eventually(() => sql("select views from posts where title = 'Seconds going by'") === '1', 'the view is counted');
    assert.equal((await playing(pepper)).wide, 640);
    await shot(pepper, 'watch-video');

    // Seeking, by the keys of the player itself.
    await pepper.locator('.watch-player video').focus();
    await pepper.keyboard.press('Space');
    await eventually(async () => (await playing(pepper)).paused, 'space pauses');
    const before = (await playing(pepper)).at;
    await pepper.keyboard.press('ArrowRight');
    await eventually(async () => (await playing(pepper)).at > before + 3, 'the arrow goes on');
    await pepper.locator('.watch-player video').evaluate((video) => (video.currentTime = 30));
    await eventually(async () => Math.abs((await playing(pepper)).at - 30) < 1, 'it seeks');

    // An address that ran out while it played: a new one, and on at the same second.
    await pepper.keyboard.press('Space');
    await eventually(async () => !(await playing(pepper)).paused, 'space plays');
    refuse = 1;
    await pepper.locator('.watch-player video').evaluate((video) => (video.currentTime = 50));
    await eventually(() => refused === 1, 'the old address is refused');
    await eventually(async () => {
      const now = await playing(pepper);
      return !now.error && !now.paused && now.at > 50.5;
    }, 'it goes on where it was');
    // And one that ran out during hours of pause: it is replaced before anything is asked of the old one.
    await pepper.locator('.watch-player video').evaluate((video) => {
      video.pause();
      video.currentTime = 20;
    });
    await wait(500);
    await pepper.evaluate(() => {
      const real = Date.now;
      Date.now = () => real() + 3 * 3600_000;
      window.loads = 0;
      document.querySelector('.watch-player video').addEventListener('loadstart', () => window.loads++);
    });
    await pepper.locator('.watch-player video').evaluate((video) => video.play());
    await eventually(async () => (await pepper.evaluate(() => window.loads)) === 1, 'the source is set again');
    await eventually(async () => {
      const now = await playing(pepper);
      return !now.paused && now.at > 20 && now.at < 30;
    }, 'on from the same second');
    await pepper.evaluate(() => location.reload());
    await pepper.getByRole('heading', { name: 'Seconds going by' }).waitFor();
    await eventually(async () => (await playing(pepper)).at > 0.5, 'it plays again');
    await wait(500);
    assert.equal(sql("select views from posts where title = 'Seconds going by'"), '1', 'once a day');

    // Follow, like, comment, and another of theirs, which doesn't leave this one playing.
    await button(pepper, 'Follow').click();
    await button(pepper, 'Following').waitFor();
    await button(pepper, 'Like').click();
    await pepper.locator('.writer textarea').fill('I watched all of it');
    await button(pepper, 'Send').click();
    await pepper.locator('.comment', { hasText: 'I watched all of it' }).waitFor();
    await card(pepper, 'Standing up').locator('h3 a').click();
    await pepper.getByRole('heading', { name: 'Standing up', level: 1 }).waitFor();
    assert.equal(await pepper.locator('video').count(), 1);
    await eventually(async () => (await playing(pepper)).wide === 360, 'the other one');
    await shot(pepper, 'watch-video-upright');
    await toWatch(pepper);
    await pepper.getByRole('link', { name: 'Following', exact: true }).click();
    await card(pepper, 'Seconds going by').waitFor();

    // In the other's feed it is a video card, and its writer changes and deletes it from their profile.
    await mochi.getByRole('button', { name: /^Feed/ }).click();
    await mochi.getByRole('link', { name: 'Following', exact: true }).click();
    await mochi.locator('.post .video-link', { hasText: 'Seconds going by' }).locator('img').waitFor();
    assert.equal(await mochi.locator('.post video').count(), 0);
    await shot(mochi, 'watch-in-feed');
    await mochi.getByRole('link', { name: 'You', exact: true }).click();
    await button(mochi, 'Videos').click();
    await card(mochi, 'Standing up').locator('img').waitFor();
    await eventually(async () => (await mochi.locator('.video-card').count()) === 3, 'all of theirs, whoever they are for');
    await shot(mochi, 'watch-profile');
    await card(mochi, 'Standing up').getByRole('button', { name: 'More' }).click();
    await button(mochi, 'Edit').click();
    const edit = mochi.getByRole('dialog', { name: 'Change the video' });
    await edit.getByLabel('Title', { exact: true }).fill('Standing tall');
    await choose(mochi, 'Choose another picture', { name: 'mine.png', mimeType: 'image/png', buffer: png(640, 360) });
    await edit.locator('.thumb-choice img').waitFor();
    await eventually(async () => await edit.getByRole('button', { name: 'Save' }).isEnabled(), 'it is up');
    await shot(mochi, 'watch-edit');
    await edit.getByRole('button', { name: 'Save' }).click();
    await card(mochi, 'Standing tall').waitFor();
    await eventually(() => sql("select count(*) from posts where title = 'Standing tall' and edited is not null") === '1', 'saved');
    await card(mochi, 'Standing tall').getByRole('button', { name: 'More' }).click();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await card(mochi, 'Standing tall').waitFor({ state: 'detached' });
    await eventually(() => sql("select count(*) from posts where title = 'Standing tall'") === '0', 'deleted');

    // Many of them: only those near the screen are drawn, nothing moves as their pictures come, and going back
    // finds the same place.
    sql(`with src as (select * from posts where title = 'Seconds going by'), clock as (update feed_clock set last = last + 80 returning last - 80 as before),
      made as (insert into posts (id, account, n, at, audience, text, files, title, duration, thumbnail)
        select gen_random_uuid(), src.account, before + i, src.at, 'public', '', src.files, 'Seeded ' || i, src.duration, src.thumbnail from src, clock, generate_series(1, 80) i returning id)
      insert into post_media (post, hash, embed) select made.id, m.hash, m.embed from made, post_media m, src where m.post = src.id and m.comment is null`);
    await toWatch(pepper);
    await pepper.reload();
    await card(pepper, 'Seeded 80').locator('img').waitFor();
    const grid = pepper.locator('.grid-feed');
    const place = () => card(pepper, 'Seeded 50').evaluate((card) => card.getBoundingClientRect().top);
    await eventually(async () => {
      await grid.evaluate((feed) => (feed.scrollTop += 500));
      return (await card(pepper, 'Seeded 50').count()) === 1;
    }, 'down the grid');
    await card(pepper, 'Seeded 50').evaluate((card) => card.scrollIntoView({ block: 'center' }));
    await wait(800);
    assert((await pepper.locator('.video-card').count()) < 60, 'only those near are drawn');
    const placed = await place();
    await wait(800);
    assert.equal(await place(), placed, 'it stays put');
    await card(pepper, 'Seeded 50').locator('h3 a').click();
    await pepper.getByRole('heading', { name: 'Seeded 50', level: 1 }).waitFor();
    await button(pepper, 'Back').click();
    await card(pepper, 'Seeded 50').waitFor();
    await eventually(async () => Math.abs((await place()) - placed) < 2, 'the same place');
    await shot(pepper, 'watch-many');

    // A browser that won't start a video with its sound: it starts without, and says how to turn it on.
    await pepper.evaluate(() => {
      const play = HTMLMediaElement.prototype.play;
      HTMLMediaElement.prototype.play = function () {
        return this.muted || window.pressed ? play.call(this) : Promise.reject(new DOMException('no', 'NotAllowedError'));
      };
    });
    await card(pepper, 'Seeded 50').locator('h3 a').click();
    await button(pepper, 'Turn the sound on').waitFor();
    await eventually(async () => {
      const now = await playing(pepper);
      return now.muted && !now.paused;
    }, 'playing without sound');
    await pepper.evaluate(() => (window.pressed = true));
    await button(pepper, 'Turn the sound on').click();
    await button(pepper, 'Turn the sound on').waitFor({ state: 'detached' });
    assert.equal((await playing(pepper)).muted, false);

    // In the look from 2007, which has a WATCH of its own: nothing of it is left out, nothing sticks out at the side, and
    // what isn't drawn is as high as what is.
    await pepper.locator('.watch-player video').evaluate((video) => video.pause());
    await pepper.addScriptTag({ url: new URL('themes.js', await pepper.evaluate(() => document.querySelector('script[src$="page.js"]').src)).href });
    const left = await pepper.evaluate(() => {
      const { css, left } = purrlorThemes.clean(purrlorThemes.list().find((look) => look.name === '2027.exe').css);
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(css);
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      return left;
    });
    assert.deepEqual(left, []);
    const usual = pepper.viewportSize();
    const fits = async (what) => {
      await wait(400);
      await shot(pepper, `watch-2007-${what}`);
      const out = await pepper.evaluate(() => [...document.querySelectorAll('.social, .social > header, .grid-feed, .column.watch, .column.watching, .more-from, .comments')]
        .filter((one) => one.scrollWidth > one.clientWidth + 1 && getComputedStyle(one).overflowX !== 'visible').map((one) => `${one.className || one.tagName} ${one.scrollWidth} > ${one.clientWidth}`));
      assert.deepEqual(out, [], what);
    };
    await fits('video');
    await pepper.setViewportSize({ width: 390, height: 800 });
    await fits('video-phone');
    await button(pepper, 'Back').click();
    await pepper.locator('.column.watch .video-card').first().waitFor();
    await fits('list-phone');
    await pepper.setViewportSize(usual);
    await grid.evaluate((feed) => (feed.scrollTop = 0));
    await card(pepper, 'Seeded 80').waitFor();
    await fits('list');
    const heights = await pepper.locator('.column.watch .grid .slot').evaluateAll((all) => [true, false].map((empty) => [...new Set(all.filter((one) => one.matches(':empty') === empty).map((one) => Math.round(one.getBoundingClientRect().height)))]));
    assert(heights[0].length === 1 && heights[1].every((high) => Math.abs(high - heights[0][0]) <= 1), `empty and drawn: ${JSON.stringify(heights)}`);
  },

  /** Stories: adding, watching one after another, what has been seen, and taking one back. */
  async stories() {
    const mochi = await signUp('frogbit');
    await makeSpace(mochi, 'Lily');
    const pepper = await signUp('hornwort');
    await makeSpace(pepper, 'Stem');
    const home = async (page) => {
      await page.getByRole('button', { name: /^Feed/ }).click();
      await page.getByRole('region', { name: 'Stories' }).waitFor();
    };
    const add = async (page, text, file) => {
      await button(page, 'Add to your story').click();
      const window = page.getByRole('dialog', { name: 'Add to your story' });
      if (file) {
        await choose(page, 'Choose a picture or a video', file);
        await window.locator('.chosen li small').waitFor();
      }
      await window.locator('#story-text').fill(text);
      await window.getByRole('button', { name: 'Add', exact: true }).click();
      await window.waitFor({ state: 'detached' });
    };
    await home(mochi);
    await add(mochi, 'Words that stay a day');
    await add(mochi, 'A picture of squares', { name: 'squares.png', mimeType: 'image/png', buffer: png(600, 900) });
    await add(mochi, 'A short film', await clip('story', 3, { size: '360x640' }));
    await eventually(() => sql("select count(*) from stories s join accounts a on a.id = s.account where a.name = 'frogbit'") === '3', 'three stories');
    await button(mochi, 'Watch your story').waitFor();
    await shot(mochi, 'stories-row-own');

    // Home has those one follows, so first that.
    await pepper.goto(`${origin}/u/frogbit`);
    await button(pepper, 'Follow').click();
    await button(pepper, 'Following').waitFor();
    await pepper.goto(`${origin}/following`);
    const theirs = pepper.getByRole('button', { name: "frogbit's story, new" });
    await theirs.waitFor();
    await theirs.click();
    const viewer = pepper.getByRole('dialog', { name: /^Story of/ });
    await viewer.getByText('Words that stay a day').waitFor();
    await viewer.getByText('1 of 3').waitFor();
    assert.equal(await viewer.getByRole('button', { name: 'Delete this story' }).count(), 0);
    // Another's can be reported, and waits while they say why.
    await viewer.getByRole('button', { name: 'Report this story' }).click();
    const report = pepper.getByRole('dialog', { name: 'Report' });
    await report.getByText(/a story of/).waitFor();
    await report.getByRole('button', { name: 'Close' }).click();
    await viewer.getByRole('button', { name: 'Go on' }).click();
    await shot(pepper, 'stories-words');
    // A picture stays five seconds, and holding it keeps it there.
    await pepper.keyboard.press('ArrowRight');
    await viewer.locator('.story-stage img').waitFor();
    const stage = await viewer.locator('.story-stage').boundingBox();
    await pepper.mouse.move(stage.x + stage.width / 2, stage.y + stage.height / 2);
    await pepper.mouse.down();
    await wait(6000);
    assert.match(await viewer.innerText(), /2 of 3/);
    await pepper.mouse.up();
    assert.match(await viewer.innerText(), /2 of 3/);
    await shot(pepper, 'stories-picture');
    // Then by itself to the film, which goes on to its end and closes the lot.
    await viewer.getByText('3 of 3').waitFor({ timeout: 8000 });
    await viewer.locator('.story-stage video').waitFor();
    await viewer.waitFor({ state: 'detached', timeout: 10000 });
    await pepper.getByRole('button', { name: "frogbit's story, seen" }).waitFor();
    await eventually(() => sql("select count(*) from stories_seen v join accounts a on a.id = v.account where a.name = 'hornwort'") === '3', 'seen, on the server');
    assert.equal(new URL(pepper.url()).pathname, '/following');

    // Left third back, elsewhere on, and the browser's back closes it and stays where one was.
    await pepper.getByRole('button', { name: "frogbit's story, seen" }).click();
    await viewer.getByText('1 of 3').waitFor();
    await viewer.locator('.story-stage').click({ position: { x: stage.width * 0.8, y: 100 } });
    await viewer.getByText('2 of 3').waitFor();
    await viewer.locator('.story-stage').click({ position: { x: stage.width * 0.1, y: 100 } });
    await viewer.getByText('1 of 3').waitFor();
    // Hidden, it waits.
    await pepper.evaluate(() => {
      Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await wait(6000);
    assert.match(await viewer.innerText(), /1 of 3/);
    await pepper.evaluate(() => {
      delete document.visibilityState;
      delete document.hidden;
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await pepper.goBack();
    await viewer.waitFor({ state: 'detached' });
    assert.equal(new URL(pepper.url()).pathname, '/following');
    await pepper.getByRole('button', { name: "frogbit's story, seen" }).click();
    await pepper.keyboard.press('Escape');
    await viewer.waitFor({ state: 'detached' });
    assert.equal(new URL(pepper.url()).pathname, '/following');
    // The back button still leads out of the feed, not through closed stories.
    await pepper.goBack();
    await eventually(() => !pepper.url().endsWith('/following'), 'back leaves');

    // One that runs out while it is open makes way for the next.
    await home(pepper);
    await toWatch(pepper);
    sql("update stories set at = (extract(epoch from now()) * 1000)::bigint - 86390000 where text = 'Words that stay a day'");
    await pepper.reload();
    await pepper.locator('.stories button[data-seen]').first().waitFor();
    await pepper.getByRole('button', { name: "frogbit's story, seen" }).click();
    await viewer.getByText('Words that stay a day').waitFor();
    await viewer.getByRole('button', { name: 'Pause' }).click();
    await pepper.getByText('That story has ended.').waitFor({ timeout: 15000 });
    await viewer.getByText('1 of 2').waitFor();
    await pepper.keyboard.press('Escape');

    // One's own can be taken back.
    await mochi.reload();
    await button(mochi, 'Watch your story').click();
    const own = mochi.getByRole('dialog', { name: /^Story of/ });
    // It doesn't move on while they are asked, and does once it may stay.
    await own.getByText('1 of 2').waitFor();
    await own.getByRole('button', { name: 'Delete this story' }).click();
    await wait(6000);
    await own.getByText('1 of 2').waitFor({ timeout: 100 });
    await own.getByRole('button', { name: 'Keep it' }).click();
    await own.getByText('2 of 2').waitFor({ timeout: 8000 });
    await mochi.keyboard.press('ArrowLeft');
    await own.getByText('1 of 2').waitFor();
    await own.getByRole('button', { name: 'Delete this story' }).click();
    await own.getByRole('button', { name: 'Delete it' }).click();
    await own.getByText('of 1').waitFor();
    await eventually(() => sql("select count(*) from stories s join accounts a on a.id = s.account where a.name = 'frogbit' and s.at > (extract(epoch from now()) * 1000)::bigint - 86400000") === '1', 'taken back');
  },

  /** The box for a post puts its one video on WATCH too, and all of it on a phone. */
  async phonewatch() {
    const page = await signUp('butterbur', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true, colorScheme: 'light' });
    await makeSpace(page, 'Bank');
    const fits = async () => assert.equal(await page.evaluate(() => [...document.querySelectorAll('.social *, .story-frame *')].every((part) => part.closest('.places, .stories') || part.getBoundingClientRect().right <= innerWidth + 0.5) && document.documentElement.scrollWidth <= innerWidth), true, 'nothing sticks out');
    await button(page, 'Back to the channels').click().catch(() => {});
    await page.getByRole('button', { name: /^Feed/ }).click();
    await page.waitForURL(`${origin}/following`);
    const form = page.locator('.column > .writer');
    // A picture in the place of a video that was to go on WATCH is a post like any other.
    await choose(page, 'Add pictures or videos', await clip('boxed', 4));
    await form.getByLabel('Put it on WATCH too').check();
    await form.getByLabel('Title', { exact: true }).fill('Not this one');
    await form.locator('.chosen li button').click();
    await choose(page, 'Add pictures or videos', { name: 'cat.png', mimeType: 'image/png', buffer: png(600, 315) });
    await form.locator('.chosen li small').waitFor();
    await write(page, 'Only a picture', 'Everyone');
    await eventually(() => sql("select count(*) from posts where text = 'Only a picture' and title is null") === '1', 'a post like any other');
    sql("delete from posts where text = 'Only a picture'");
    await choose(page, 'Add pictures or videos', await clip('boxed', 4));
    await form.getByLabel('Put it on WATCH too').check();
    await form.getByLabel('Title', { exact: true }).fill('A very-long-title-that-has-no-place-to-break-at-all-and-goes-on-and-on-and-on');
    await form.locator('.thumb-choice img').waitFor();
    await fits();
    await shot(page, 'phone-compose');
    await write(page, 'From the box', 'Everyone');
    await page.locator('.post .video-link img').waitFor();
    await eventually(() => sql("select count(*) from posts p join accounts a on a.id = p.account where a.name = 'butterbur' and title is not null and duration = 4") === '1', 'one post with a video part');
    assert.equal(sql("select count(*) from posts p join accounts a on a.id = p.account where a.name = 'butterbur'"), '1');

    await button(page, 'Back').click();
    await page.locator('.channels').waitFor();
    await button(page, 'WATCH').click();
    await page.locator('.video-card img').first().waitFor();
    assert.equal(await page.locator('.rail').isVisible(), false);
    await button(page, 'Add to your story').click();
    await page.locator('#story-text').fill('From a phone');
    await button(page, 'Add').click();
    await button(page, 'Watch your story').waitFor();
    await eventually(async () => (await page.locator('.story.own button[data-new]').count()) === 1, 'it is there');
    await fits();
    await shot(page, 'phone-watch');
    await button(page, 'Watch your story').click();
    await page.getByRole('dialog', { name: /^Story of/ }).getByText('From a phone').waitFor();
    await fits();
    await shot(page, 'phone-story');
    await button(page, 'Close').click();
    await page.locator('.video-card h3 a').first().click();
    await page.getByRole('heading', { level: 1 }).waitFor();
    await eventually(async () => (await playing(page)).at > 0.3, 'it plays');
    await fits();
    await shot(page, 'phone-video');
    await button(page, 'Back').click();
    await page.waitForURL(`${origin}/watch`);
    await button(page, 'Put a video on WATCH').click();
    await page.getByRole('dialog', { name: 'Put a video on WATCH' }).waitFor();
    await fits();
    await shot(page, 'phone-upload');
  },

  /** Posts: written for each audience, liked, reposted, changed and deleted, and what others then see. */
  async posts() {
    const mochi = await signUp('woodsage');
    await makeSpace(mochi, 'Thicket');
    const link = await invite(mochi);
    const pepper = await signUp('nettle');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const stranger = await signUp('burdock');

    // The rail leads to the feed, and it says what it has nothing of.
    await mochi.getByRole('button', { name: /^Feed/ }).click();
    await mochi.getByText('Nothing here yet.').waitFor();
    assert.equal(new URL(mochi.url()).pathname, '/following');
    await write(mochi, 'Words for **everyone**', 'Everyone');
    await write(mochi, 'Words for followers', 'Followers');
    await write(mochi, 'Words for myself', 'Only me');
    await write(mochi, 'Words for the thicket', 'Thicket');
    await mochi.getByText('Anyone can follow you without asking').waitFor({ state: 'detached' });
    await mochi.getByLabel('Who sees it').selectOption({ label: 'Followers' });
    await mochi.getByText('Anyone can follow you without asking, so this isn\'t private.').waitFor();
    await eventually(() => sql("select count(*) from posts p join accounts a on a.id = p.account where a.name = 'woodsage'") === '4', 'all four are on the server');
    await post(mochi, 'Words for everyone').locator('.text b').waitFor();
    await shot(mochi, 'feed-home');

    // A stranger sees what is public; a member also the Space's; whoever follows also what is for followers.
    const shown = async (page, path) => {
      await page.goto(`${origin}${path}`);
      await post(page, 'Words for everyone').waitFor();
      return (await page.locator('article.post .text').allTextContents()).filter((text) => text.startsWith('Words for')).sort();
    };
    assert.deepEqual(await shown(stranger, '/u/woodsage'), ['Words for everyone']);
    assert.deepEqual(await shown(pepper, '/u/woodsage'), ['Words for everyone', 'Words for the thicket']);
    await button(stranger, 'Follow').click();
    await button(stranger, 'Following').waitFor();
    await post(stranger, 'Words for followers').waitFor();
    assert.deepEqual(await shown(stranger, '/following'), ['Words for everyone', 'Words for followers']);

    // The Space's own posts: a dot says there is something new, and going there takes it away.
    await pepper.goto(`${origin}/`);
    await pepper.locator('.rail .space:not(.dms, .add)').first().click();
    await pepper.getByPlaceholder('Message #general').waitFor();
    const entry = pepper.locator('.channels .channel button', { hasText: 'Posts' });
    await pepper.locator('.channel[data-unread] .dot').waitFor();
    await entry.click();
    await post(pepper, 'Words for the thicket').waitFor();
    await pepper.locator('.channel .dot').waitFor({ state: 'detached' });
    assert.equal(await pepper.locator('article.post').count(), 1, "only the Space's");
    await write(pepper, 'Answering in the thicket');
    await eventually(() => sql("select audience from posts where text = 'Answering in the thicket'") === 'space', 'written there, it is for there');
    await shot(pepper, 'feed-space');

    // Likes show at once, count for others, and can be taken back.
    await pepper.goto(`${origin}/u/woodsage`);
    const liked = post(pepper, 'Words for everyone').getByRole('button', { name: /^Like/ });
    await liked.click();
    await post(pepper, 'Words for everyone').getByRole('button', { name: 'Like, 1', pressed: true }).waitFor();
    await eventually(() => sql("select likes from posts where text = 'Words for **everyone**'") === '1', 'liked');
    await mochi.goto(`${origin}/following`);
    await post(mochi, 'Words for everyone').getByRole('button', { name: 'Like, 1', pressed: false }).waitFor();
    await liked.click();
    await post(pepper, 'Words for everyone').getByRole('button', { name: 'Like', exact: true, pressed: false }).waitFor();
    await eventually(() => sql("select likes from posts where text = 'Words for **everyone**'") === '0', 'taken back');

    // A repost, taken back, then one with words. A Space's post stays in its Space, and the rest can't be reposted.
    assert.equal(await post(pepper, 'Words for the thicket').getByRole('button', { name: /^Repost/ }).count(), 1);
    await post(pepper, 'Words for everyone').getByRole('button', { name: /^Repost/ }).click();
    await button(pepper, 'Repost now').click();
    await post(pepper, 'Words for everyone').getByRole('button', { name: 'Repost, 1' }).waitFor();
    await eventually(() => sql('select count(*) from posts where bare') === '1', 'reposted');
    await stranger.goto(`${origin}/u/nettle`);
    await stranger.locator('.reposted', { hasText: 'nettle' }).waitFor();
    await post(stranger, 'Words for everyone').waitFor();
    await post(pepper, 'Words for everyone').getByRole('button', { name: /^Repost/ }).click();
    await button(pepper, 'Take back your repost').click();
    await eventually(() => sql('select count(*) from posts where bare') === '0', 'taken back');
    await post(pepper, 'Words for everyone').getByRole('button', { name: 'Repost', exact: true }).waitFor();
    await post(pepper, 'Words for everyone').getByRole('button', { name: /^Repost/ }).click();
    await button(pepper, 'Repost with your words').click();
    await pepper.getByRole('textbox', { name: 'Add your words' }).fill('Look at this');
    await pepper.locator('.dialog').getByRole('button', { name: 'Post', exact: true }).click();
    await pepper.locator('.dialog').waitFor({ state: 'detached' });
    await eventually(() => sql("select count(*) from posts where text = 'Look at this' and original is not null") === '1', 'reposted with words');
    await stranger.goto(`${origin}/u/nettle`);
    await post(stranger, 'Look at this').locator('.quoted-post', { hasText: 'Words for everyone' }).waitFor();
    await shot(stranger, 'feed-profile-quote');
    await stranger.goto(`${origin}/u/woodsage`);
    assert.equal(await post(stranger, 'Words for followers').getByRole('button', { name: /^Repost/ }).count(), 0, "what isn't public can't be reposted");

    // Changing the words and who sees it.
    await mochi.goto(`${origin}/following`);
    await post(mochi, 'Words for followers').getByRole('button', { name: 'More' }).click();
    await button(mochi, 'Edit').click();
    await rewrite(mochi, 'Words for followers, mended');
    await post(mochi, 'mended').locator('.about', { hasText: 'edited' }).waitFor();
    await eventually(() => sql("select edited from posts where text = 'Words for followers, mended'") === 't', 'edited');
    await post(mochi, 'mended').getByRole('button', { name: 'More' }).click();
    await button(mochi, 'Change who sees it').click();
    await mochi.locator('.dialog').getByRole('button', { name: 'Only me' }).click();
    await mochi.locator('.dialog').waitFor({ state: 'detached' });
    await post(mochi, 'mended').locator('.about', { hasText: 'Only me' }).waitFor();
    await stranger.goto(`${origin}/u/woodsage`);
    await post(stranger, 'Words for everyone').waitFor();
    assert.equal(await post(stranger, 'mended').count(), 0);

    // Deleting asks first. A repost of it with words stays, and says the original is gone.
    await post(mochi, 'Words for everyone').first().getByRole('button', { name: 'More' }).first().click();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Cancel').click();
    assert.equal(await post(mochi, 'Words for everyone').count() > 0, true);
    await post(mochi, 'Words for everyone').first().getByRole('button', { name: 'More' }).first().click();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await eventually(async () => !(await post(mochi, 'Words for everyone').count()), 'gone from the screen');
    await eventually(() => sql("select count(*) from posts where text = 'Words for **everyone**'") === '0', 'deleted');
    await stranger.goto(`${origin}/u/nettle`);
    await post(stranger, 'Look at this').getByText("What it shared isn't there any more").waitFor();
  },

  /** The pages for people who aren't signed in: what is there for them, what isn't, and getting in from there. */
  async public() {
    const mochi = await signUp('bogbean');
    await makeSpace(mochi, 'Fen');
    await mochi.getByRole('button', { name: /^Feed/ }).click();
    const chooser = mochi.waitForEvent('filechooser');
    await button(mochi, 'Add pictures or videos').click();
    await (await chooser).setFiles({ name: 'fen.png', mimeType: 'image/png', buffer: png(600, 400) });
    await mochi.locator('.chosen li small').waitFor();
    const writer = mochi.locator('.column > .writer');
    await writer.getByLabel('Who sees it').selectOption({ label: 'Everyone' });
    await writer.getByText('Anyone on the web can see this, even without signing in.').waitFor();
    await write(mochi, 'Fen news for the whole web', 'Everyone');
    await write(mochi, 'Fen news for followers', 'Followers');
    await write(mochi, 'Fen news for the Space', 'Fen');
    await eventually(() => sql("select count(*) from posts where text like 'Fen news%'") === '3', 'posted');
    const id = sql("select id from posts where text = 'Fen news for the whole web'");
    const hidden = sql("select id from posts where text = 'Fen news for followers'");

    const visitor = await device('visitor');
    const nothing = async (path) => {
      await visitor.goto(`${origin}${path}`);
      await visitor.getByRole('heading', { name: 'Sign in to see this page' }).waitFor();
      return visitor.locator('.visitor .column').innerText();
    };
    const loaded = () => eventually(() => post(visitor, 'Fen news for the whole web').locator('.files img').first().evaluate((img) => img.naturalWidth > 0), 'its picture');

    // The feed has what is for everyone, with its picture, and nothing else.
    await visitor.goto(`${origin}/feed`);
    await reach(visitor, 'Fen news for the whole web');
    await loaded();
    assert.equal(await visitor.getByText('Fen news for followers').count(), 0);
    assert.equal(await visitor.getByText('Fen news for the Space').count(), 0);
    await button(visitor, 'Join Purrlor').waitFor();
    assert.equal(await post(visitor, 'Fen news for the whole web').getByRole('button', { name: /Like|Repost|Comment|More/ }).count(), 0, 'nothing to do but read');
    await shot(visitor, 'public-feed');

    // A page that is off is the same as no page, and so is a post that isn't for everyone.
    assert.equal(await nothing('/u/bogbean'), await nothing('/u/nobody-at-all'));
    await nothing(`/p/${hidden}`);

    // Its owner switches it on, where the profile is changed.
    await mochi.goto(`${origin}/u/bogbean`);
    await button(mochi, 'Edit profile').click();
    await field(mochi, 'About you').fill('I count frogs.');
    await mochi.locator('#profile-color').fill('#2e7d32');
    await button(mochi, 'Save').click();
    await mochi.locator('.dialog').waitFor({ state: 'detached' });
    await button(mochi, 'Edit profile').click();
    const toggle = mochi.getByRole('switch', { name: /Show my page to people who aren’t signed in/ });
    await mochi.getByText('Off: signed-out visitors see').waitFor();
    assert.equal(await toggle.isChecked(), false);
    await toggle.click();
    await mochi.getByText('Anyone with the link can see your page').waitFor();
    await shot(mochi, 'public-switch');

    await visitor.goto(`${origin}/u/bogbean`);
    await visitor.getByText('I count frogs.').waitFor();
    await post(visitor, 'Fen news for the whole web').waitFor();
    assert.equal(await visitor.getByText('Fen news for followers').count(), 0);
    await shot(visitor, 'public-profile');

    // The badge somebody wears, the colour of their name and the post they have on top show as they do to members.
    sql("with made as (insert into badges (id, text, color, at) values (gen_random_uuid(), 'FROG', '#aa66ff', 0) returning id) insert into badge_given (badge, account, place) select made.id, a.id, 1 from made, accounts a where a.name = 'bogbean'");
    await mochi.goto(`${origin}/everyone`);
    await write(mochi, 'Fen footnote', 'Everyone');
    await mochi.goto(`${origin}/u/bogbean`);
    const pin = async (text) => {
      await post(mochi, text).first().getByRole('button', { name: 'More' }).click();
      await button(mochi, 'Pin to your profile').click();
      await mochi.getByText("It's on top of your profile now.").first().waitFor();
    };
    await pin('Fen news for the whole web');
    await visitor.reload();
    await visitor.locator('.pinned-post').waitFor();
    await post(visitor, 'Fen footnote').waitFor();
    assert.deepEqual(await visitor.locator('article.post .text').allTextContents(), ['Fen news for the whole web', 'Fen footnote'], 'on top, and only there');
    await loaded();
    await visitor.locator('.profile h3 .badge', { hasText: 'FROG' }).waitFor();
    const dressed = async (page, text) => {
      const name = post(page, text).locator('.who-wrote').first();
      await name.locator('.badge', { hasText: 'FROG' }).waitFor();
      assert.match(await name.locator('b').evaluate((name) => getComputedStyle(name).color), /^oklch/, 'the colour they chose');
    };
    await dressed(visitor, 'Fen footnote');
    await shot(visitor, 'public-pinned');
    // One that isn't for everyone is as if there were none.
    await pin('Fen news for followers');
    await eventually(() => sql("select count(*) from profiles where pinned = (select id from posts where text = 'Fen news for followers')") === '1', 'pinned');
    await visitor.reload();
    await post(visitor, 'Fen news for the whole web').waitFor();
    assert.deepEqual(await visitor.locator('article.post .text').allTextContents(), ['Fen footnote', 'Fen news for the whole web']);
    assert.equal(await visitor.locator('.pinned-post').count(), 0);

    await visitor.goto(`${origin}/p/${id}`);
    await post(visitor, 'Fen news for the whole web').waitFor();
    await loaded();
    await visitor.getByRole('button', { name: 'Copy the link' }).waitFor();
    await dressed(visitor, 'Fen news for the whole web');
    await shot(visitor, 'public-post');

    // What another site asks for when the link is pasted there.
    const card = await (await fetch(`${origin}/p/${id}`)).text();
    assert.match(card, /property="og:description" content="Fen news for the whole web"/);
    assert.doesNotMatch(await (await fetch(`${origin}/p/${hidden}`)).text(), /Fen news/);

    // Getting in from there, and back again.
    await button(visitor, 'Sign in').first().click();
    await button(visitor, 'Back to reading').click();
    await post(visitor, 'Fen news for the whole web').waitFor();
    await button(visitor, 'Sign in').first().click();
    await field(visitor, 'Name').fill('bogbean');
    await field(visitor, 'Password').fill(password);
    await visitor.locator('button.main', { hasText: 'Sign in' }).click();
    await visitor.locator('.shell').waitFor();
    assert.equal(new URL(visitor.url()).pathname, `/p/${id}`, 'where they were');

    // On a phone nothing is wider than the screen.
    const phone = await device('passer-by', { viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });
    await phone.goto(`${origin}/feed`);
    await reach(phone, 'Fen news for the whole web');
    assert.equal(await phone.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await shot(phone, 'public-phone');
  },

  /** A new post waits behind a button, and nothing moves until it is pressed. */
  async fresh() {
    const mochi = await signUp('selfheal');
    await makeSpace(mochi, 'Bramble');
    const link = await invite(mochi);
    const pepper = await signUp('vetch');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const space = mochi.url().split('/')[4];
    seedPosts(space, 'selfheal', 12, 'Older');
    const place = () => pepper.locator('.feed').evaluate((feed) => {
      const at = [...feed.querySelectorAll('.slot')].find((slot) => slot.getBoundingClientRect().bottom > feed.getBoundingClientRect().top);
      return [at.dataset.post, Math.round(at.getBoundingClientRect().top), feed.scrollTop];
    });
    await mochi.goto(`${origin}/s/${space}/posts`);
    // Also where the page has to hold itself still.
    for (const query of ['', '?ownanchor']) {
      await pepper.goto(`${origin}/s/${space}/posts${query}`);
      await post(pepper, 'Older 12.').waitFor();
      await pepper.locator('.feed').evaluate((feed) => (feed.scrollTop = 500));
      await wait(500);
      const before = await place();
      await write(mochi, `Fresh one${query}`);
      await write(mochi, `Fresh two${query}`);
      await pepper.getByRole('button', { name: '2 new posts' }).waitFor();
      await wait(500);
      assert.deepEqual(await place(), before, 'the page stays where it was');
      assert.equal(await post(pepper, `Fresh one${query}`).count(), 0);
      await shot(pepper, 'feed-new');
      await pepper.getByRole('button', { name: '2 new posts' }).click();
      await post(pepper, `Fresh two${query}`).waitFor();
      await eventually(async () => (await pepper.locator('.feed').evaluate((feed) => feed.scrollTop)) === 0, `at the top ${query}`);
      await post(pepper, `Fresh one${query}`).waitFor();
      await pepper.getByRole('button', { name: /new post/ }).waitFor({ state: 'detached' });
      assert.equal((await pepper.locator('article.post .text').first().textContent()), `Fresh two${query}`);
    }
  },

  /** A long feed, a page at a time: nothing twice, nothing missing, nothing jumps, and back to the same place. */
  async long() {
    const page = await signUp('sedge');
    await makeSpace(page, 'Marsh');
    const space = page.url().split('/')[4];
    seedPosts(space, 'sedge', 130, 'Entry');
    // What the server says can be held back, and then comes when a story says.
    let held = null;
    const answer = () => {
      const all = held ?? [];
      held = null;
      all.forEach((send) => send());
    };
    await page.exposeFunction('underWay', answer);
    await page.context().routeWebSocket(/\/live/, (socket) => {
      const server = socket.connectToServer();
      server.onMessage((frame) => (held ? held.push(() => socket.send(frame)) : socket.send(frame)));
    });
    const walk = async (way, when, far) => {
      const walked = await page.evaluate(walkFeed, [way, far]);
      assert.deepEqual(walked.jumps, [], `nothing jumps on the way ${when}`);
      assert.deepEqual(walked.gone, [], `nothing goes away on the way ${when}`);
      assert(walked.most <= 40, `only those near the screen are drawn, not ${walked.most}`);
      return walked.numbers;
    };
    const every = Array.from({ length: 130 }, (_, i) => i + 1);
    // The scrolling this browser does by itself, and then the app's own, as where a browser has none.
    for (const query of ['', '?ownanchor']) {
      await page.goto(`${origin}/s/${space}/posts${query}`);
      await post(page, 'Entry 130.').waitFor();
      assert.deepEqual(await walk(1, `down ${query}`), every, `every one, once ${query}`);
      await walk(-1, `up ${query}`);

      // Again, from what this device kept: the server's answer, with newer posts, comes when they are some way down.
      await wait(1000);
      seedPosts(space, 'sedge', 3, 'Newer');
      held = [];
      await page.reload();
      await page.locator('article.post').first().waitFor();
      const seen = await walk(1, `down what was kept ${query}`, 50);
      assert(seen.length > 20, `and goes on, past ${seen.length}`);
      assert.deepEqual(seen, every.slice(-seen.length), `none missing of what was kept ${query}`);
      assert.equal(held, null, 'it was answered on the way');

      // Who is still at the top sees the newest.
      await wait(1000);
      seedPosts(space, 'sedge', 1, `Newest${query}`);
      held = [];
      await page.reload();
      await page.locator('article.post').first().waitFor();
      await wait(300);
      answer();
      await post(page, `Newest${query} 1.`).waitFor();
      await wait(300);
      assert.equal(await page.locator('.feed').evaluate((feed) => feed.scrollTop), 0, `still at the top ${query}`);
      // Also who goes back there in the very moment it comes.
      const top = await page.locator('.feed').evaluate(async (feed) => {
        const frames = async () => {
          for (let frame = 0; frame < 4; frame++) await new Promise((done) => requestAnimationFrame(done));
        };
        const slot = feed.querySelector('.slot');
        feed.scrollTop = 900;
        await frames();
        feed.scrollTop = 0;
        slot.style.paddingTop = '90px';
        await frames();
        slot.style.paddingTop = '';
        await frames();
        return feed.scrollTop;
      });
      assert.equal(top, 0, `back at the top ${query}`);

      // And when they are further down than a page goes.
      await wait(1000);
      seedPosts(space, 'sedge', 3, 'Newer');
      held = [];
      await page.reload();
      await page.locator('article.post').first().waitFor();
      const at = () => page.locator('.feed').evaluate((feed) => {
        const from = (slot) => slot.getBoundingClientRect().top - feed.getBoundingClientRect().top;
        const slot = [...feed.querySelectorAll('.slot')].find((slot) => from(slot) > 0);
        return [slot.textContent.match(/Entry \d+\./)?.[0], Math.round(from(slot))];
      });
      await page.locator('.feed').evaluate((feed) => (feed.scrollTop = feed.scrollHeight * 0.7));
      await eventually(async () => (await at())[0], 'posts are drawn there');
      await wait(500);
      const newest = () => page.locator('.slot').first().getAttribute('data-post');
      const [reading, was] = [await at(), await newest()];
      answer();
      await eventually(async () => (await newest()) !== was, 'the answer is here');
      await wait(500);
      assert.deepEqual(await at(), reading, `they go on where they were reading ${query}`);
      // Something above them that changes in the very moment they scroll isn't taken for their scrolling.
      const off = await page.locator('.feed').evaluate(async (feed) => {
        const slots = [...feed.querySelectorAll('.slot')];
        const first = slots.findIndex((slot) => slot.getBoundingClientRect().top > feed.getBoundingClientRect().top);
        const was = slots[first].getBoundingClientRect().top;
        feed.scrollTop += 50;
        slots[first - 3].style.paddingTop = '90px';
        for (let frame = 0; frame < 4; frame++) await new Promise((done) => requestAnimationFrame(done));
        const now = slots[first].getBoundingClientRect().top;
        slots[first - 3].style.paddingTop = '';
        return Math.round(now + 50 - was);
      });
      assert(Math.abs(off) <= 2, `it holds still while they scroll, and not ${off} off ${query}`);
      await wait(200);
    }
    // To a post and back, to the same place with the same posts.
    await page.locator('.feed').evaluate((feed) => (feed.scrollTop = 4000));
    await wait(600);
    // What isn't drawn yet has no height of its own.
    await eventually(() => page.locator('.feed').evaluate((feed) => {
      const [from, to] = [feed.getBoundingClientRect().top - 600, feed.getBoundingClientRect().bottom + 600];
      return [...feed.querySelectorAll('.slot')].every((slot) => slot.childElementCount || slot.getBoundingClientRect().bottom < from || slot.getBoundingClientRect().top > to);
    }), 'the posts there are drawn');
    await wait(200);
    const place = () => page.locator('.feed').evaluate((feed) => {
      const at = [...feed.querySelectorAll('.slot')].find((slot) => slot.getBoundingClientRect().bottom > feed.getBoundingClientRect().top + 100);
      return [at.dataset.post, Math.round(at.getBoundingClientRect().top)];
    });
    const before = await place();
    const slots = await page.locator('.slot').count();
    const all = () => page.evaluate(() => ({ list: document.querySelector('.feed').getBoundingClientRect().top, scrolled: document.querySelector('.feed').scrollTop, slots: [...document.querySelectorAll('.slot')].map((slot) => `${slot.dataset.post.slice(-4)} ${slot.offsetHeight}${slot.childElementCount ? '' : ' empty'}`) }));
    const was = await all();
    for (const back of ['button', 'browser']) {
      // Playwright's own click scrolls when it has to try twice, and then this isn't the place to come back to.
      await page.locator(`.slot[data-post="${before[0]}"] .when`).dispatchEvent('click');
      await page.waitForURL(/\/p\//);
      await page.locator('article.post').waitFor();
      if (back === 'button') await button(page, 'Back').click();
      else await page.goBack();
      await page.waitForURL(/\/posts/);
      await page.locator('.slot').first().waitFor();
      let after;
      await eventually(async () => {
        after = await place();
        return after[0] === before[0] && Math.abs(after[1] - before[1]) <= 2;
      }, `the same post at the same height, by the ${back}`).catch(async (error) => {
        const look = await all();
        const at = look.slots.findIndex((slot) => slot.startsWith(before[0].slice(-4)));
        throw new Error(`${error.message}: ${after} for ${before}; the list at ${look.list} for ${was.list}, scrolled ${look.scrolled} for ${was.scrolled}, ${look.slots.slice(Math.max(at - 4, 0), at + 3)} for ${was.slots.slice(Math.max(at - 4, 0), at + 3)}`);
      });
      assert.equal(await page.locator('.slot').count(), slots);
    }
    // Reloading a post's page shows it, and "back" from there stays in the app.
    await page.locator(`.slot[data-post="${before[0]}"] .when`).click();
    await page.waitForURL(/\/p\//);
    await page.reload();
    await page.locator('article.post').waitFor();
  },

  /** A post's own page: comments, answers, earlier ones, changing and deleting them. */
  async comments() {
    const mochi = await signUp('rushes');
    await makeSpace(mochi, 'Fen');
    const link = await invite(mochi);
    const pepper = await signUp('bulrush');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const space = mochi.url().split('/')[4];
    await mochi.goto(`${origin}/s/${space}/posts`);
    await write(mochi, 'What grows here?');
    await eventually(() => sql("select count(*) from posts where text = 'What grows here?'") === '1', 'posted');
    const id = sql("select id from posts where text = 'What grows here?'");
    sql(`insert into comments (id, post, n, account, at, text) select gen_random_uuid(), '${id}', i, a.id, (extract(epoch from now()) * 1000)::bigint - (100 - i) * 60000, 'Seeded ' || i from accounts a, generate_series(1, 60) i where a.name = 'rushes';
      update posts set comments = 60 where id = '${id}'`);

    await pepper.goto(`${origin}/s/${space}/posts`);
    await post(pepper, 'What grows here?').getByRole('link', { name: 'Comments, 60' }).click();
    await pepper.waitForURL(`${origin}/p/${id}`);
    const row = (page, text) => page.locator('.comment', { hasText: text });
    await row(pepper, 'Seeded 60').waitFor();
    assert.equal(await pepper.locator('.comment').count(), 50);
    await eventually(() => pepper.evaluate(() => document.activeElement.id.startsWith('comment-')), 'the cursor is in the box');
    await button(pepper, 'Earlier comments').click();
    await eventually(async () => (await pepper.locator('.comment').count()) === 60, 'all sixty');
    assert.equal(await pepper.locator('.comment .text').first().textContent(), 'Seeded 1');
    const box = pepper.getByRole('textbox', { name: 'Write a comment' });
    await box.fill('Mostly reeds');
    await box.press('Enter');
    await row(pepper, 'Mostly reeds').waitFor();
    await eventually(() => sql("select count(*) from comments where text = 'Mostly reeds'") === '1', 'sent');
    assert.equal(await box.inputValue(), '');
    assert.equal(await pepper.locator('.comment').count(), 61, 'the earlier ones stay');

    // Answering, with a picture.
    await mochi.goto(`${origin}/p/${id}`);
    await row(mochi, 'Mostly reeds').getByRole('button', { name: 'Answer bulrush' }).click();
    await mochi.getByText('Answering bulrush').waitFor();
    const chooser = mochi.waitForEvent('filechooser');
    await button(mochi, 'Add pictures or videos').click();
    await (await chooser).setFiles({ name: 'reeds.png', mimeType: 'image/png', buffer: png(600, 400) });
    await mochi.locator('.chosen li small').waitFor();
    await mochi.getByRole('textbox', { name: 'Write a comment' }).fill('And sedges');
    await button(mochi, 'Send').click();
    await row(mochi, 'And sedges').locator('.files img').waitFor();
    await row(mochi, 'And sedges').getByText('Answering bulrush').waitFor();
    await eventually(() => sql("select count(*) from comments where text = 'And sedges' and reply is not null and files is not null") === '1', 'answered');
    await shot(mochi, 'post-page');

    // More than fits can't be sent.
    await box.fill('a'.repeat(2001));
    assert.equal(await button(pepper, 'Send').isDisabled(), true);
    await box.fill('');

    // Their own they can change and delete, and nobody else's. The post's writer may delete any.
    await pepper.reload();
    await row(pepper, 'Mostly reeds').first().waitFor();
    // Another's can only be reported.
    await row(pepper, 'And sedges').getByRole('button', { name: 'Comment', exact: true }).click();
    await button(pepper, 'Report').waitFor();
    assert.equal(await button(pepper, 'Edit').count() + await button(pepper, 'Delete').count(), 0);
    await pepper.locator('.away').click();
    await row(pepper, 'Mostly reeds').first().getByRole('button', { name: 'Comment', exact: true }).click();
    await button(pepper, 'Edit').click();
    await rewrite(pepper, 'Mostly rushes');
    await row(pepper, 'Mostly rushes').getByText('edited').waitFor();
    await eventually(() => sql("select count(*) from comments where text = 'Mostly rushes' and edited") === '1', 'changed');
    await mochi.reload();
    await row(mochi, 'Mostly rushes').getByRole('button', { name: 'Comment', exact: true }).click();
    assert.equal(await button(mochi, 'Edit').count(), 0);
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await row(mochi, 'Mostly rushes').waitFor({ state: 'detached' });
    await eventually(() => sql("select count(*) from comments where text = 'Mostly rushes'") === '0', 'deleted');

    // So many new ones that there would be a hole after those that were asked for: then they are asked for again.
    await button(mochi, 'Earlier comments').click();
    await row(mochi, 'Seeded 1').first().waitFor();
    sql(`insert into comments (id, post, n, account, at, text) select gen_random_uuid(), '${id}', (select max(n) from comments) + i, a.id, (extract(epoch from now()) * 1000)::bigint, 'Later ' || i from accounts a, generate_series(1, 70) i where a.name = 'bulrush';
      update posts set comments = comments + 70 where id = '${id}'`);
    await post(mochi, 'What grows here?').getByRole('button', { name: /^Like/ }).click();
    await row(mochi, 'Later 70').waitFor();
    assert.equal(await row(mochi, 'Seeded').count(), 0);
    await button(mochi, 'Earlier comments').click();
    await row(mochi, 'Later 1').first().waitFor();
    assert.equal(await row(mochi, 'Later').count(), 70, 'none is missing');

    // Deleted from its own page, which then says so.
    await post(mochi, 'What grows here?').getByRole('button', { name: 'More' }).click();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await mochi.getByText("This post isn't there any more, or isn't for you.").waitFor();
    await eventually(() => sql(`select count(*) from posts where id = '${id}'`) === '0', 'deleted');
    await pepper.goto(`${origin}/p/${id}`);
    await pepper.getByText("This post isn't there any more, or isn't for you.").waitFor();
  },

  /** A new picture: choosing the part of it, and that it shows wherever its owner does, at once. Then the menu behind it. */
  async faces() {
    const mochi = await signUp('woodruff');
    await makeSpace(mochi, 'Meadow');
    const link = await invite(mochi);
    const pepper = await signUp('cicely');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    await say(mochi, 'Good morning');
    await pepper.getByText('Good morning').waitFor();
    // Before that there are only letters.
    assert.equal(await pepper.locator('.avatar img').count(), 0);

    await you(mochi, 'Your profile');
    await mochi.waitForURL(`${origin}/u/woodruff`);
    await button(mochi, 'Edit profile').click();
    /** Left half red, right half blue. */
    const halves = async (type = 'image/png') => Buffer.from(await mochi.evaluate(async (type) => {
      const canvas = Object.assign(document.createElement('canvas'), { width: 400, height: 200 });
      const pen = canvas.getContext('2d');
      pen.fillStyle = '#f00';
      pen.fillRect(0, 0, 200, 200);
      pen.fillStyle = '#00f';
      pen.fillRect(200, 0, 200, 200);
      const blob = await new Promise((yes) => canvas.toBlob(yes, type));
      return [...new Uint8Array(await blob.arrayBuffer())];
    }, type));
    const choose = async () => {
      const chooser = mochi.waitForEvent('filechooser');
      await button(mochi, 'Change picture').click();
      await (await chooser).setFiles({ name: 'halves.png', mimeType: 'image/png', buffer: await halves() });
      await mochi.locator('.crop canvas').waitFor();
    };
    await choose();
    await shot(mochi, 'crop');
    // Closed without choosing, nothing is taken.
    await mochi.keyboard.press('Escape');
    await mochi.locator('.crop').waitFor({ state: 'detached' });
    assert.equal(await mochi.locator('.builder-fields .avatar img').count(), 0);
    await choose();
    // Dragged far to the left, the frame is over the right half. It can't leave the picture.
    const box = await mochi.locator('.crop canvas').boundingBox();
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    await mochi.mouse.move(x, y);
    await mochi.mouse.down();
    await mochi.mouse.move(x - 150, y, { steps: 3 });
    await mochi.mouse.move(x - 2000, y, { steps: 3 });
    await mochi.mouse.up();
    await shot(mochi, 'crop-moved');
    await button(mochi, 'Use this part').click();
    await mochi.locator('.builder-fields .avatar img').waitFor();
    await button(mochi, 'Save').click();
    await mochi.locator('.dialog').waitFor({ state: 'detached' });
    const shape = sql("select m.width || ' ' || m.height from profiles p join accounts a on a.id = p.account join media m on m.hash = p.avatar where a.name = 'woodruff'");
    assert.equal(shape, '200 200', 'a square, no larger than that part was');

    /** The colour in the middle of a picture. */
    const colour = (page, where) => page.locator(where).first().evaluate(async (image) => {
      await image.decode();
      const canvas = Object.assign(document.createElement('canvas'), { width: 1, height: 1 });
      const pen = canvas.getContext('2d');
      pen.drawImage(image, 0, 0, 1, 1);
      const [red, , blue] = pen.getImageData(0, 0, 1, 1).data;
      return blue > 200 && red < 60 ? 'blue' : red > 200 && blue < 60 ? 'red' : 'both';
    });
    // In the corner, and for someone else who has done nothing since: beside the message and in the list of members.
    for (const [page, where] of [[mochi, '.self .avatar img'], [mochi, '.profile > .avatar img'], [pepper, '.line .face .avatar img'], [pepper, '.members .avatar img']]) {
      await page.locator(where).first().waitFor();
      assert.equal(await colour(page, where), 'blue', where);
    }
    // And another: turned once, moved by keys, the red is above.
    await button(mochi, 'Edit profile').click();
    await choose();
    await button(mochi, 'Turn').click();
    await mochi.locator('.crop canvas').focus();
    for (let n = 0; n < 40; n += 1) await mochi.keyboard.press('ArrowUp');
    // Saved at once, over a slow line: that waits for the picture.
    await mochi.route(/\/api\/v1\/media/, async (route) => {
      if (route.request().method() === 'POST') await wait(700);
      await route.continue();
    });
    await button(mochi, 'Use this part').click();
    await mochi.locator('.crop').waitFor({ state: 'detached' });
    assert(await button(mochi, 'Save').isDisabled(), 'saving waits for it');
    await button(mochi, 'Save').click();
    await mochi.locator('.dialog').waitFor({ state: 'detached' });
    await eventually(async () => (await colour(pepper, '.line .face .avatar img')) === 'red', 'the newer one comes too');
    await eventually(async () => (await colour(mochi, '.self .avatar img')) === 'red', 'also in the corner');
    await shot(pepper, 'faces');

    // The menu: light and dark, and gone after a choice or a press elsewhere.
    const theme = () => mochi.evaluate(() => document.documentElement.dataset.theme);
    const was = await theme();
    const [other, back] = was === 'dark' ? ['Light look', 'Dark look'] : ['Dark look', 'Light look'];
    await mochi.getByRole('button', { name: 'You and your settings' }).click();
    await mochi.locator('#self-menu').waitFor();
    await shot(mochi, 'self-menu');
    assert.equal(await button(mochi, back).isVisible(), false);
    assert.equal(await mochi.locator('#self-menu').getByRole('button', { name: 'Server admin' }).count(), 0, 'not theirs');
    await button(mochi, other).click();
    await eventually(async () => (await theme()) !== was, 'it changed');
    await mochi.locator('#self-menu').waitFor({ state: 'hidden' });
    await you(mochi, back);
    await eventually(async () => (await theme()) === was, 'and back');
    await mochi.getByRole('button', { name: 'You and your settings' }).click();
    await mochi.keyboard.press('Escape');
    await mochi.locator('#self-menu').waitFor({ state: 'hidden' });

    // A Space has a picture too, which its people see at once.
    await mochi.locator('.rail').getByRole('button', { name: 'Meadow' }).click();
    await mochi.locator('.channels .title').click();
    const chooser = mochi.waitForEvent('filechooser');
    await button(mochi, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'halves.png', mimeType: 'image/png', buffer: await halves() });
    await mochi.locator('.crop canvas').waitFor();
    await button(mochi, 'Use this part').click();
    await mochi.locator('.emblem img').waitFor();
    await shot(mochi, 'space-picture');
    assert.equal(await colour(pepper, '.rail .space > img'), 'both');
    await shot(pepper, 'space-picture-rail');
    await button(mochi, 'Remove it').click();
    await pepper.locator('.rail .space > img').waitFor({ state: 'detached' });
  },

  /** Profiles: what one says of oneself, the page, following people and Spaces. */
  async profiles() {
    const mochi = await signUp('comfrey');
    await makeSpace(mochi, 'Hedge');
    const link = await invite(mochi);
    const pepper = await signUp('mallow');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();

    // One's own, from the window behind the account button.
    await you(mochi, 'Settings');
    await mochi.getByRole('link', { name: 'Your profile' }).click();
    await mochi.waitForURL(`${origin}/u/comfrey`);
    await button(mochi, 'Edit profile').click();
    const dialog = mochi.locator('.dialog');
    await field(mochi, 'Name').fill('Comfrey <b>Green</b>');
    await field(mochi, 'About you').fill('I keep a hedge.\nAnd bees.');
    await mochi.locator('#profile-color').fill('#2e7d32');
    await dialog.getByRole('button', { name: 'Sky', exact: true }).click();
    await dialog.locator('.in-color', { hasText: 'Comfrey <b>Green</b>' }).waitFor();
    assert.equal(await mochi.locator('#profile-color').inputValue(), '#7dd3fc');
    await shot(mochi, 'name-color');
    const pick = async (name, width = 900, height = 300) => {
      const chooser = mochi.waitForEvent('filechooser');
      await dialog.getByRole('button', { name, exact: true }).click();
      await (await chooser).setFiles({ name: 'p.png', mimeType: 'image/png', buffer: png(width, height) });
      if (name.startsWith('Change ')) await button(mochi, 'Use this part').click();
    };
    await pick('Change picture', 200, 200);
    await dialog.locator('.row .avatar img').waitFor();
    await pick('Change banner');
    await dialog.locator('.builder-fields .banner img').waitFor();
    await mochi.getByRole('tab', { name: 'Your page' }).click();
    await button(mochi, 'Add text').click();
    await dialog.getByLabel('Heading').first().fill('The hedge');
    await dialog.getByRole('textbox', { name: 'Text', exact: true }).fill('Hawthorn and sloe.');
    await button(mochi, 'Add links').click();
    await dialog.getByLabel('Name of the link').fill('Cats');
    await dialog.getByLabel('Address', { exact: true }).fill('http://cats.test/');
    await button(mochi, 'Save').click();
    await mochi.getByText('A link has to begin with https://').waitFor();
    await dialog.getByLabel('Address', { exact: true }).fill('https://cats.example/hedge');
    await pick('Add a picture', 600, 400);
    await dialog.locator('.parts .files img').first().waitFor();
    await button(mochi, 'Add a gallery').click();
    await pick('Add pictures', 300, 300);
    await dialog.locator('.picked img').first().waitFor();
    // Links go to the top.
    await button(mochi, 'Move part 2 up').click();
    await shot(mochi, 'profile-editor');
    // Leaving asks first, with so much that isn't saved.
    await mochi.keyboard.press('Escape');
    await mochi.getByText("Your changes aren't saved.").waitFor();
    await shot(mochi, 'profile-leaving');
    await button(mochi, 'Keep editing').click();
    await button(mochi, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    await mochi.locator('.profile h3', { hasText: 'Comfrey <b>Green</b>' }).waitFor();
    await mochi.locator('.profile .banner img').waitFor();
    await mochi.locator('.profile > .avatar img').waitFor();
    // Their name has its colour for others, in a chat and in the list of members.
    await mochi.locator('.rail').getByRole('button', { name: 'Hedge' }).click();
    await mochi.getByPlaceholder('Message #general').waitFor();
    await say(mochi, 'Blue, if you look');
    const inBlue = (name) => name.evaluate((name) => getComputedStyle(name).color.startsWith('oklch'));
    const said = pepper.locator('.line', { hasText: 'Blue, if you look' }).locator('.name');
    await eventually(() => inBlue(said), 'their name is blue');
    assert.ok(await inBlue(pepper.locator('.member .name', { hasText: 'comfrey' })));
    assert.ok(!(await inBlue(pepper.locator('.member .name', { hasText: 'mallow' }))));
    // N is a letter where one writes, and a new post anywhere else.
    const box = pepper.getByPlaceholder('Message #general');
    await box.click();
    await pepper.keyboard.press('n');
    assert.equal(await box.inputValue(), 'n');
    await box.fill('');
    await box.blur();
    await pepper.keyboard.press('n');
    await pepper.waitForURL(`${origin}/following`);
    await pepper.locator('#post-new-text:focus').waitFor();
    assert.equal(await pepper.locator('#post-new-text').inputValue(), '');
    await pepper.locator('.rail').getByRole('button', { name: 'Hedge' }).click();
    // Their own face is in the row of stories, also without a story.
    await mochi.goto(`${origin}/following`);
    await mochi.locator('.story.own .avatar img').waitFor();
    await mochi.getByRole('link', { name: 'You', exact: true }).click();
    await mochi.locator('.profile > .avatar img').waitFor();
    assert.equal(await mochi.locator('.profile').evaluate((profile) => profile.style.getPropertyValue('--tint')), '#7dd3fc');
    // With nothing changed it just closes.
    await button(mochi, 'Edit profile').click();
    await field(mochi, 'About you').waitFor();
    await mochi.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });

    // From a member card, as others see it.
    await pepper.getByRole('button', { name: 'Members', exact: true }).waitFor().catch(() => {});
    await pepper.locator('.members .member', { hasText: 'comfrey' }).click();
    await pepper.getByRole('link', { name: 'See their profile' }).click();
    await pepper.waitForURL(`${origin}/u/comfrey`);
    await pepper.locator('.profile .names', { hasText: '@comfrey' }).waitFor();
    // On a screen this wide the page is on both sides of the posts.
    await pepper.getByRole('heading', { name: 'The hedge' }).waitFor();
    assert.equal(await pepper.getByRole('link', { name: 'Cats' }).getAttribute('href'), 'https://cats.example/hedge');
    const kinds = (side) => pepper.locator('.page-side').nth(side).locator('.block').evaluateAll((all) => all.map((block) => (block.querySelector('.links') ? 'links' : block.tagName === 'FIGURE' ? 'picture' : block.querySelector('.pieces, .albums') ? 'gallery' : 'text')));
    assert.deepEqual([await kinds(0), await kinds(1)], [['links', 'text'], ['picture', 'gallery']]);
    await eventually(() => pepper.evaluate(() => [...document.querySelectorAll('.block img')].length === 2 && [...document.querySelectorAll('.block img')].every((image) => image.naturalWidth > 0)), 'the pictures open for others');
    await shot(pepper, 'profile');

    // Following them and a Space puts their posts in one's feed; unfollowing takes them out.
    await mochi.goto(`${origin}/following`);
    await write(mochi, 'Hedge news', 'Everyone');
    await write(mochi, 'Only the hedge', 'Hedge');
    await eventually(() => sql("select count(*) from posts where text in ('Hedge news', 'Only the hedge')") === '2', 'posted');
    const space = sql("select id from spaces where name = 'Hedge'");
    await pepper.goto(`${origin}/s/${space}/posts`);
    await button(pepper, 'Add to your feed').click();
    await button(pepper, 'In your feed').waitFor();
    await pepper.goto(`${origin}/following`);
    await post(pepper, 'Only the hedge').waitFor();
    assert.equal(await post(pepper, 'Hedge news').count(), 0, 'not followed yet');
    await pepper.goto(`${origin}/u/comfrey`);
    await button(pepper, 'Follow').click();
    await button(pepper, 'Following').waitFor();
    await pepper.goto(`${origin}/following`);
    await post(pepper, 'Hedge news').locator('.who-wrote', { hasText: 'Comfrey <b>Green</b>' }).waitFor();
    await post(pepper, 'Hedge news').locator('header .avatar img').waitFor();
    await pepper.goto(`${origin}/u/mallow`);
    await button(pepper, 'Who you follow').click();
    await pepper.locator('.dialog li', { hasText: 'Comfrey' }).getByRole('button', { name: /^Stop following/ }).click();
    await pepper.getByText('Nobody yet.').waitFor();
    await pepper.locator('.dialog li', { hasText: 'Hedge' }).getByRole('button', { name: 'Follow Hedge' }).click();
    await eventually(() => sql("select count(*) from space_follows f join accounts a on a.id = f.account where a.name = 'mallow'") === '0', 'the Space is left');
    await button(pepper, 'Close').click();
    await pepper.getByRole('link', { name: 'Following', exact: true }).click();
    await pepper.getByText('Nothing here yet.').waitFor();

    // Writing to them from their profile.
    await pepper.goto(`${origin}/u/comfrey`);
    await button(pepper, 'Message').click();
    await pepper.locator('.composer textarea').waitFor();
    assert.equal(sql("select count(*) from spaces d join members m on m.space = d.id join accounts a on a.id = m.account where d.dm is not null and a.name = 'mallow'"), '1');
    // Nobody of that name.
    await pepper.goto(`${origin}/u/nobody-at-all`);
    await pepper.getByText('There is nobody here called @nobody-at-all.').waitFor();
  },
  /** A page with everything on it: made in the editor, and looked at by others, on a phone and by someone signed out. */
  async pages() {
    const mochi = await signUp('tarragon');
    await makeSpace(mochi, 'Orchard');
    await mochi.locator('.channels .title').click();
    await mochi.getByRole('switch', { name: 'Anyone may join' }).click();
    await button(mochi, 'Save').click();
    await eventually(() => sql("select public from spaces where name = 'Orchard'") === 't', 'public');
    await mochi.keyboard.press('Escape');
    const link = await invite(mochi);
    const pepper = await signUp('savory');
    await join_(pepper, link);
    // Whoever is on the page has to follow them back.
    await pepper.goto(`${origin}/u/tarragon`);
    await button(pepper, 'Follow').click();
    await button(pepper, 'Following').waitFor();

    await mochi.goto(`${origin}/u/tarragon`);
    await button(mochi, 'Edit profile').click();
    const dialog = mochi.locator('.dialog');
    await field(mochi, 'About you').fill('Pears, mostly.');
    await mochi.getByRole('tab', { name: 'Look' }).click();
    await button(mochi, 'Y2K Chatroom').click();
    const preview = dialog.locator('.themed');
    await eventually(async () => (await preview.evaluate((page) => page.style.getPropertyValue('--accent'))) === '#ff2f92', 'the look shows at once');
    await mochi.getByLabel('Buttons').fill('#66ffaa');
    await mochi.getByLabel('Headings').selectOption('Pixel');
    await mochi.getByLabel('Text', { exact: true }).first().fill('#2a1640');
    await mochi.getByText('hard to read').waitFor();
    await mochi.getByLabel('Text', { exact: true }).first().fill('#ffffff');
    await mochi.getByText('hard to read').waitFor({ state: 'detached' });
    await shot(mochi, 'builder-look');

    const pick = async (name, file, where = dialog) => {
      const chooser = mochi.waitForEvent('filechooser');
      await where.getByRole('button', { name, exact: true }).click();
      await (await chooser).setFiles(file);
    };
    const picture = { name: 'p.png', mimeType: 'image/png', buffer: png(900, 600) };
    await mochi.getByLabel('Behind everything').selectOption('A picture');
    // Someone goes on in another tab while it is on its way. It arrives all the same.
    const media = /\/api\/v1\/media/;
    const slowly = async (route) => {
      if (route.request().method() === 'POST') await wait(1000);
      // The window may be closed by then.
      await route.continue().catch(() => {});
    };
    await mochi.route(media, slowly);
    await pick('Choose the picture', picture);
    await mochi.getByRole('tab', { name: 'Your page' }).click();
    await dialog.getByText('Waiting for what you chose to arrive').waitFor();
    await preview.locator('img.backdrop').waitFor();
    // And one that can't be taken says so wherever they are.
    await mochi.unroute(media);
    await mochi.route(media, async (route) => {
      if (route.request().method() !== 'POST') return route.continue();
      await wait(700);
      await route.fulfill({ status: 400, json: { code: 'bad_request' } });
    });
    await pick('Add a picture', { ...picture, name: 'torn.png' });
    await mochi.getByRole('tab', { name: 'Look' }).click();
    await mochi.locator('.note.bad', { hasText: 'torn.png didn\'t arrive' }).waitFor();
    await mochi.unroute(media);

    await mochi.getByRole('tab', { name: 'Your page' }).click();
    await button(mochi, 'Remove torn.png').click();
    await button(mochi, 'Add text').click();
    const part = (name) => dialog.locator('.parts > li').filter({ has: mochi.locator('header b', { hasText: name }) });
    await part('Text').getByLabel('Heading').fill('Welcome');
    await part('Text').getByRole('textbox', { name: 'Text' }).fill('Come in, mind the wasps.');
    await button(mochi, 'Add a song').click();
    await part('Song').getByLabel('Link to the song').fill('https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC');
    assert.equal(await button(mochi, 'Add a song').count(), 0, 'one song');
    await button(mochi, 'Add friends').click();
    await part('Top 8').getByRole('searchbox').fill('savory');
    await part('Top 8').locator('.found-person').first().click();
    await part('Top 8').getByText('On your page: savory').waitFor();
    await button(mochi, 'Add Spaces').click();
    await part('Spaces').getByRole('switch', { name: 'Orchard' }).click();
    await button(mochi, 'Add your music').click();
    await pick('Add songs', { name: 'pear_song.wav', mimeType: 'audio/wav', buffer: wav() }, part('Music'));
    await part('Music').getByLabel('By', { exact: true }).fill('The Pears');
    assert.equal(await part('Music').getByLabel('Song 1', { exact: true }).inputValue(), 'pear song');
    await button(mochi, 'Add a gallery').click();
    // Another album beside it meanwhile changes nothing about them.
    await mochi.route(media, slowly);
    await pick('Add pictures', [picture, { ...picture, buffer: png(500, 500) }], part('Gallery'));
    await part('Gallery').locator('.chosen li').first().waitFor();
    await button(mochi, 'Add an album').last().click();
    assert(await button(mochi, 'Remove this album').last().isDisabled(), 'not before they are there');
    await part('Gallery').locator('.picked li').nth(1).waitFor();
    await mochi.unroute(media);
    await button(mochi, 'Remove this album').last().click();
    await eventually(async () => (await button(mochi, 'Remove this album').count()) === 0, 'one album');
    assert.equal(await part('Gallery').locator('.picked li').count(), 2);
    await part('Gallery').getByText('About picture 2').click();
    await part('Gallery').getByRole('switch', { name: /Mature/ }).click();
    await button(mochi, 'Add a guestbook').click();
    await part('Guestbook').getByLabel('Words nobody can write').fill('wasps\n\n plums ');
    await button(mochi, 'Add a line').click();
    // To the other side and back.
    await part('Divider').getByRole('button', { name: /to the other side/ }).click();
    await dialog.getByRole('heading', { name: 'On the right' }).waitFor();
    await part('Divider').getByRole('button', { name: /to the other side/ }).click();
    await shot(mochi, 'builder-page');
    await button(mochi, 'Wide screen').click();
    await dialog.locator('.themed .page-side').first().waitFor();
    await shot(mochi, 'builder-wide');
    await button(mochi, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    assert.equal(sql("select brought from profiles p join accounts a on a.id = p.account where a.name = 'tarragon'"), 'f');
    await mochi.locator('.page-side').getByRole('heading', { name: 'Welcome' }).waitFor();
    // Opened again, nothing of it counts as changed.
    await button(mochi, 'Edit profile').click();
    await field(mochi, 'About you').waitFor();
    await mochi.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
    // What is still on its way does.
    await button(mochi, 'Edit profile').click();
    await mochi.route(media, slowly);
    await pick('Change banner', picture);
    await button(mochi, 'Use this part').click();
    await dialog.getByText('Waiting for what you chose to arrive').waitFor();
    await mochi.keyboard.press('Escape');
    await button(mochi, 'Throw them away').click();
    await dialog.waitFor({ state: 'detached' });
    await mochi.unroute(media);

    // As someone else sees it.
    await pepper.reload();
    const side = pepper.locator('.page-side');
    await side.getByRole('heading', { name: 'Welcome' }).waitFor();
    assert.equal(await pepper.locator('.themed').evaluate((page) => getComputedStyle(page).getPropertyValue('--accent')), '#66ffaa');
    await eventually(() => pepper.locator('img.backdrop').evaluate((image) => image.naturalWidth > 0), 'the picture behind it');
    await eventually(() => pepper.evaluate(() => document.fonts.check('bold 16px "Pixelify Sans"')), 'its font');
    await side.locator('.friends li', { hasText: 'savory' }).waitFor();
    await side.getByRole('button', { name: 'Open Orchard' }).waitFor();
    // Nothing of another site before someone wants it.
    assert.equal(await pepper.locator('iframe').count(), 0);
    await side.locator('.player button').first().waitFor();
    // Covered until pressed.
    await side.getByRole('button', { name: 'Mature. Press to show.' }).click();
    await eventually(() => side.locator('.pieces img').count().then((count) => count === 2), 'both pictures');
    // The music plays on elsewhere in the app, until it is stopped.
    await side.getByRole('button', { name: 'Play pear song' }).click();
    const player = pepper.getByRole('region', { name: 'Music' });
    await player.getByText('The Pears').waitFor();
    await eventually(() => player.locator('audio').evaluate((audio) => audio.currentTime > 0 || audio.ended).catch(() => true), 'it plays');
    // The guestbook, by its rules.
    await side.getByLabel('Write in the guestbook').fill('Lovely wasps');
    await side.getByRole('button', { name: 'Sign' }).click();
    await pepper.locator('.note.bad').first().waitFor();
    await side.getByLabel('Write in the guestbook').fill('Lovely <b>pears</b>');
    await side.getByRole('button', { name: 'Sign' }).click();
    await side.locator('.signatures .words', { hasText: 'Lovely <b>pears</b>' }).waitFor();
    await button(pepper, 'Hide effects').click();
    assert.equal(await pepper.locator('.falling').count(), 0);
    // It stays so, however soon the page is left.
    await pepper.reload();
    await button(pepper, 'Show effects').waitFor();
    assert.equal(await pepper.locator('.falling').count(), 0);
    await shot(pepper, 'page');

    // A link to one picture and one song opens the page at it, for whoever may see it.
    await pepper.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    const copied = async (what) => {
      await side.getByRole('button', { name: `Copy a link to ${what}` }).first().click();
      return pepper.evaluate(() => navigator.clipboard.readText());
    };
    const [art, song] = [await copied('the picture'), await copied('pear song')];
    assert.match(art, /\/u\/tarragon\/art\/[0-9a-f]{16}$/);
    assert.match(song, /\/u\/tarragon\/music\/[0-9a-f]{16}$/);
    await pepper.goto(art);
    await pepper.getByRole('dialog').locator('img').first().waitFor();
    await pepper.keyboard.press('Escape');
    await pepper.locator('.pieces li[data-linked]').waitFor();
    await pepper.goto(song);
    const onScreen = (row) => eventually(() => row.evaluate((row) => row.getBoundingClientRect().top > 0 && row.getBoundingClientRect().bottom < innerHeight), 'it is on the screen');
    await pepper.locator('.tracks li[data-linked]', { hasText: 'pear song' }).waitFor();
    await onScreen(pepper.locator('.tracks li[data-linked]'));
    await shot(pepper, 'page-linked');
    // Another tab is theirs to choose, and the link is forgotten with the page.
    await pepper.getByRole('button', { name: 'Pictures', exact: true }).click();
    await wait(800);
    assert.equal(await pepper.getByRole('button', { name: 'Pictures', exact: true }).getAttribute('aria-pressed'), 'true');
    sql("update accounts set public_page = true where name = 'tarragon'");
    const passer = await device('someone with a link', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true });
    await passer.goto(song);
    const linked = passer.locator('.tracks li[data-linked]');
    await linked.waitFor();
    await onScreen(linked);
    await shot(passer, 'page-linked-phone');
    await passer.goto(art);
    await passer.getByRole('dialog').locator('img').first().waitFor();
    assert.match(await (await fetch(art)).text(), /og:image" content="[^"]*\?of=tarragon"/);
    sql("update accounts set public_page = false where name = 'tarragon'");
    await pepper.reload();
    await button(pepper, 'Show effects').click();
    await pepper.locator('.falling').waitFor({ state: 'attached' });
    // A page keeps to itself: what is around it is as it was.
    assert.notEqual(await pepper.locator('.rail').evaluate((rail) => getComputedStyle(rail).getPropertyValue('--accent')), '#66ffaa');

    // Its owner takes what was written out again.
    await mochi.reload();
    await mochi.locator('.signatures li').waitFor();
    await mochi.getByRole('button', { name: /^Remove what/ }).click();
    await mochi.getByText('Nobody has signed it yet.').waitFor();
    assert.equal(sql("select count(*) from guestbook g join accounts a on a.id = g.account where a.name = 'tarragon'"), '0');

    // On a phone the parts are behind a button of their own, and nothing is wider than the screen.
    const phone = await device('tarragon-phone', { viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });
    await phone.goto(`${origin}/u/tarragon`);
    await phone.getByRole('heading', { name: 'Sign in to see this page' }).waitFor();
    sql("update accounts set public_page = true where name = 'tarragon'");
    await phone.reload();
    await phone.getByText('Pears, mostly.').waitFor();
    assert.equal(await phone.getByRole('heading', { name: 'Welcome' }).isVisible().catch(() => false), false);
    await button(phone, 'Page').click();
    await phone.getByRole('heading', { name: 'Welcome' }).waitFor();
    await phone.getByText('Sign in to read and sign this guestbook.').waitFor();
    assert.equal(await phone.locator('.pieces li').count(), 1, 'nothing mature for people who aren\'t signed in');
    await phone.getByText('1 mature picture on this page is hidden unless you’re signed in.').waitFor({ state: 'attached' });
    assert.equal(await phone.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await shot(phone, 'page-phone');

    // The editor on a phone: the page as it will be is behind a button.
    const small = await device('tarragon-small', { viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });
    await small.goto(origin);
    await field(small, 'Name').fill('tarragon');
    await field(small, 'Password').fill(password);
    await small.locator('button.main', { hasText: 'Sign in' }).click();
    await small.locator('.shell').waitFor();
    // As if it had come from the old Purrlor.
    sql("update profiles set brought = true where account = (select id from accounts where name = 'tarragon')");
    await small.goto(`${origin}/u/tarragon`);
    await button(small, 'Look it over').click();
    await field(small, 'About you').waitFor();
    await shot(small, 'builder-phone');
    await button(small, 'Preview').click();
    await small.locator('.dialog .themed .profile').waitFor();
    await shot(small, 'builder-phone-preview');
    await button(small, 'Edit').click();
    assert.equal(await small.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    // Saving says that it is right as it is, and the card is gone.
    await button(small, 'Save').click();
    await small.locator('.dialog').waitFor({ state: 'detached' });
    await small.locator('.brought').waitFor({ state: 'detached' });
    // Back to the app's own look.
    await button(mochi, 'Edit profile').click();
    await mochi.getByRole('tab', { name: 'Look' }).click();
    await button(mochi, "The app's own").click();
    await button(mochi, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    assert.equal(await mochi.locator('.themed[data-look]').count(), 0);
    assert.equal(sql("select style is null from profiles p join accounts a on a.id = p.account where a.name = 'tarragon'"), 't');
  },

  /** A page that is made over days: its draft, emotes on it, taking it down, the look of someone else's, sharing, and
   *  one that an admin has hidden. */
  async drafts() {
    const zest = await signUp('zest');
    await makeSpace(zest, 'Zoo');
    await zest.locator('.channels .title').click();
    await zest.getByRole('tab', { name: 'Emotes' }).click();
    const chooser = zest.waitForEvent('filechooser');
    await button(zest, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'zebra.png', mimeType: 'image/png', buffer: png(64, 64) });
    await zest.waitForFunction(() => [...document.querySelectorAll('dialog input')].some((input) => input.value === 'zebra'));
    await button(zest, 'Add the emote').click();
    await zest.locator('.things li', { hasText: ':zebra:' }).waitFor();
    const zaatar = await signUp('zaatar');

    const dialog = zest.locator('.dialog');
    const edit = async (tab = 'Your page') => {
      await button(zest, 'Edit profile').click();
      await zest.getByRole('tab', { name: tab }).click();
    };
    const part = (name) => dialog.locator('.parts > li').filter({ has: zest.locator('header b', { hasText: name }) });
    const kept = () => sql("select count(*) from page_drafts d join accounts a on a.id = d.account where a.name = 'zest'") === '1';
    const notice = dialog.locator('.drafted');
    await zest.goto(`${origin}/u/zest`);
    await edit();
    assert.equal(await notice.count(), 0, 'nothing is changed yet');
    await button(zest, 'Add text').click();
    await part('Text').getByLabel('Heading').fill('Stripes');
    await part('Text').getByRole('textbox', { name: 'Text' }).fill('All **about** them :zebra:');
    await notice.getByText('The draft is saved.').waitFor();
    assert(kept());
    await shot(zest, 'draft');
    // Gone on with after a reload, whatever closed the window. Nobody else has seen it.
    await zest.reload();
    await zaatar.goto(`${origin}/u/zest`);
    await button(zaatar, 'Follow').waitFor();
    assert.equal(await zaatar.getByText('Stripes').count(), 0);
    await edit();
    assert.equal(await part('Text').getByLabel('Heading').inputValue(), 'Stripes');

    // Emotes on a button and as a line.
    await button(zest, 'Add links').click();
    await part('Links').getByLabel('Name of the link').fill('My zebras');
    await part('Links').getByLabel('Address').fill('https://example.com/zebras');
    await part('Links').getByRole('button', { name: 'Choose an emote' }).click();
    await part('Links').getByRole('button', { name: 'zebra', exact: true }).click();
    await button(zest, 'Add a line').click();
    await part('Divider').getByLabel('Looks like').selectOption('emotes');
    await part('Divider').getByRole('button', { name: 'zebra', exact: true }).click();
    await eventually(async () => (await dialog.locator('.themed .emote-line .emote').count()) === 7, 'a line of emotes');
    await shot(zest, 'draft-emotes');

    // The name goes out at once, the page waits.
    await zest.getByRole('tab', { name: 'You', exact: true }).click();
    await field(zest, 'Name').fill('Zest the Great');
    await button(zest, 'Keep the page for later').click();
    await dialog.waitFor({ state: 'detached' });
    await zest.locator('.profile h3', { hasText: 'Zest the Great' }).waitFor();
    await zaatar.reload();
    await zaatar.locator('.profile h3', { hasText: 'Zest the Great' }).waitFor();
    assert.equal(await zaatar.getByText('Stripes').count(), 0);
    assert(kept());

    // Out with it, in a look of its own.
    await edit('Look');
    await button(zest, 'Arcade').click();
    await button(zest, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    await eventually(() => !kept(), 'the draft is done with');
    await zaatar.reload();
    const side = zaatar.locator('.page-side');
    await side.getByRole('heading', { name: 'Stripes' }).first().waitFor();
    await side.locator('b, strong', { hasText: 'about' }).first().waitFor();
    await eventually(() => side.locator('.links .emote img').evaluate((image) => image.naturalWidth > 0), 'the emote on the button');
    assert.equal(await side.locator('.emote-line .emote').count(), 7);
    await shot(zaatar, 'page-emotes');

    // Its link, and its look for one's own page.
    await zaatar.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await button(zaatar, 'Share').click();
    await zaatar.locator('.note', { hasText: 'Copied.' }).waitFor();
    assert.equal(await zaatar.evaluate(() => navigator.clipboard.readText()), `${origin}/u/zest`);
    await button(zaatar, 'Use this look').click();
    const theirs = zaatar.locator('.dialog');
    await eventually(async () => (await theirs.locator('.themed').evaluate((page) => page.style.getPropertyValue('--accent')).catch(() => '')) === '#39ff88', 'in the look of the other');
    assert.equal(sql("select style is null from profiles p join accounts a on a.id = p.account where a.name = 'zaatar'") || 't', 't', 'and nobody sees it yet');
    await button(zaatar, 'Save').click();
    await theirs.waitFor({ state: 'detached' });
    await eventually(() => sql("select style is not null from profiles p join accounts a on a.id = p.account where a.name = 'zaatar'") === 't', 'it is theirs');

    // A draft that is thrown away.
    await zest.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await button(zest, 'Share').click();
    await zest.getByText('Only people who are signed in can open it').waitFor();
    await edit();
    await part('Text').getByLabel('Heading').fill('Spots');
    await notice.getByText('The draft is saved.').waitFor();
    await button(zest, 'Throw the draft away').click();
    await button(zest, 'Throw it away').click();
    await notice.waitFor({ state: 'detached' });
    await zest.getByRole('tab', { name: 'Your page' }).click();
    await eventually(async () => (await part('Text').getByLabel('Heading').inputValue().catch(() => '')) === 'Stripes', 'back to what others see');
    assert(!kept());
    // And the page off, with what was built kept.
    await button(zest, 'Take my page down').click();
    await button(zest, 'Take it down').click();
    await zest.locator('.note', { hasText: 'Your page is down.' }).waitFor();
    assert(kept());
    assert.equal(sql("select style is null from profiles p join accounts a on a.id = p.account where a.name = 'zest'"), 't');
    await zest.getByRole('tab', { name: 'Your page' }).click();
    assert.equal(await part('Text').getByLabel('Heading').inputValue(), 'Stripes');
    await button(zest, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    await zest.locator('.page-side').getByRole('heading', { name: 'Stripes' }).first().waitFor();

    // An admin hides it: its owner is told why others don't see it.
    server.run('pages', 'hide', 'zest');
    await zaatar.reload();
    await button(zaatar, 'Follow').waitFor();
    assert.equal(await zaatar.getByText('Stripes').count(), 0);
    await zest.reload();
    await zest.getByText('An admin has hidden your page.').waitFor();
    await zest.locator('.page-side').getByRole('heading', { name: 'Stripes' }).first().waitFor();
    await shot(zest, 'page-hidden');
  },

  /** A look around without an account: a made-up server in the page, and nothing of it reaches the real one. */
  async tour() {
    const page = await device('tourist');
    await page.goto(origin);
    const asked = [];
    page.on('request', (request) => new URL(request.url()).pathname.startsWith('/api/') && asked.push(new URL(request.url()).pathname));
    page.on('websocket', (socket) => asked.push(socket.url()));
    await button(page, 'Take a look around without one').click();
    await page.locator('.shell').waitFor();
    const bar = page.locator('.tour');
    await bar.getByText('all of it is made up').waitFor();
    await page.getByText('Cat Café').first().waitFor();
    await shot(page, 'tour-home');

    // A Space: what was written, and writing oneself. Someone answers.
    await page.locator('.rail').getByRole('button', { name: /Cat Café/ }).click();
    await page.locator('.channels button', { hasText: 'general' }).click();
    await message(page, 'could you bring the good blanket').waitFor();
    await page.getByText('The one with the train').waitFor();
    await say(page, 'Hello from **outside**');
    await message(page, 'Hello from outside').waitFor();
    await message(page, 'ooh, tell me more').waitFor();
    await message(page, 'Hello from outside').getByRole('button', { name: /❤️/ }).waitFor();
    await shot(page, 'tour-chat');

    // Posts, their pictures and people.
    await page.goto(`${origin}/feed`);
    await post(page, 'two owls and a moon').first().waitFor();
    await eventually(() => post(page, 'New piece: two owls').locator('img').first().evaluate((image) => image.naturalWidth > 0), 'its picture');
    await write(page, 'Just looking');
    await post(page, 'Just looking').waitFor();
    await shot(page, 'tour-feed');
    await page.goto(`${origin}/u/luna`);
    await page.getByText('Night-time artist').waitFor();
    await button(page, 'Follow').click();
    await button(page, 'Following').waitFor();
    await shot(page, 'tour-profile');
    for (const path of ['/activity', '/dms', '/home', '/watch', '/settings']) {
      await page.goto(origin + path);
      await page.locator('.shell').waitFor();
      await bar.waitFor();
      await wait(400);
    }

    // What only a real server can do says so.
    await page.goto(origin);
    await page.locator('.rail').getByRole('button', { name: /Cat Café/ }).click();
    await page.locator('.channels button', { hasText: 'Lounge' }).first().click();
    await button(page, 'Join the call').click();
    await bar.getByText('That needs an account of your own.').waitFor();
    await shot(page, 'tour-needs');

    // On a phone.
    const phone = await device('tourist on a phone', { viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });
    await phone.goto(`${origin}/everyone?tour`);
    await post(phone, 'look at these two').first().waitFor();
    assert.equal(await phone.evaluate(() => document.documentElement.scrollWidth <= innerWidth && document.documentElement.scrollHeight <= innerHeight), true);
    await shot(phone, 'tour-phone');

    await button(page, 'Leave the tour').click();
    await bar.waitFor({ state: 'detached' });
    await button(page, 'Take a look around without one').or(button(page, 'Sign in')).first().waitFor();
    assert.deepEqual([...new Set(asked)].filter((path) => !/\/api\/v1\/(server|auth\/me|public\/.*)$/.test(path)), [], 'nothing of it goes to the server');
    assert.deepEqual(await page.evaluate(() => indexedDB.databases().then((all) => all.length && new Promise((yes) => { const open = indexedDB.open('purrlor'); open.onsuccess = () => { const all = open.result.transaction('pieces').objectStore('pieces').count(); all.onsuccess = () => yes(all.result); }; }))), 0, 'nothing is saved');
  },

  /** Activity: what others did, marked until it is seen, and a notification that leads to the post. */
  // Signing up with a code and a confirmed address, the mail server for it, and the welcome guide.
  async joining() {
    // A server of its own: what one needs to sign up is the same for everybody on it.
    const mail = await mailbox();
    const there = await start('joining', { PURRLOR_WEB: web });
    try {
      there.sql('alter table accounts alter column welcomed set default false');
      const fill = async (page, name, more = {}) => {
        await page.goto(there.origin);
        await button(page, 'Make an account').first().click();
        await field(page, 'Name').fill(name);
        await field(page, 'Password').fill(password);
        for (const [label, text] of Object.entries(more)) await field(page, label).fill(text);
        await button(page, 'Make account').click();
      };
      const boss = await device('chief');
      await fill(boss, 'chief');
      // The welcome guide, from the first step to the last.
      const guide = boss.locator('.welcome');
      await guide.getByText('how people will see you').waitFor();
      await shot(boss, 'welcome');
      await field(boss, 'Your name').fill('The Chief');
      await choose(boss, 'Choose a picture', [{ name: 'me.png', mimeType: 'image/png', buffer: png(64, 64) }]);
      await button(boss, 'Use this part').click();
      await boss.getByText("That's you now.").waitFor();
      await button(boss, 'Next').click();
      await boss.getByRole('heading', { name: 'Join a Space' }).waitFor();
      await shot(boss, 'welcome-spaces');
      await button(boss, 'Next').click();
      await guide.getByText('Each Space is a community').waitFor();
      await shot(boss, 'welcome-places');
      await button(boss, 'Back').click();
      await button(boss, 'Next').click();
      await button(boss, 'Next').click();
      await shot(boss, 'welcome-done');
      await button(boss, 'Start exploring').click();
      await guide.waitFor({ state: 'detached' });
      await eventually(() => there.sql("select p.display from profiles p join accounts a on a.id = p.account where a.name = 'chief' and p.avatar is not null") === 'The Chief', 'the name and the picture are kept');
      // Seen once is seen, and it can be opened again.
      await boss.reload();
      await button(boss, 'Show me around').waitFor();
      await wait(1000);
      assert.equal(await guide.count(), 0);
      await button(boss, 'Show me around').click();
      await guide.waitFor();
      await button(boss, 'Skip').click();

      there.sql("update accounts set admin = true where name = 'chief'");
      await boss.goto(`${there.origin}/admin/features`);
      const joining = boss.getByRole('region', { name: 'Joining' });
      assert(await joining.getByRole('switch', { name: 'Confirm an email address first' }).isDisabled(), 'there is no mail server yet');
      const post = boss.getByRole('region', { name: 'Mail' });
      await field(post, 'Mail server').fill(mail.address.replace('smtp://', ''));
      await field(post, 'Sent from').fill('purr@cats.example');
      await button(post, 'Save').click();
      await field(post, 'Send a test to').fill('chief@cats.example');
      await button(post, 'Send a test').click();
      await eventually(() => mail.mails.some(({ to }) => to === 'chief@cats.example'), 'the test arrives');
      await joining.getByRole('switch', { name: 'Confirm an email address first' }).click();
      await eventually(() => there.sql('select sign_up_email from settings') === 't', 'addresses have to be confirmed');
      await button(joining, 'Make one up').click();
      const secret = await field(joining, 'Sign-up code').inputValue();
      assert.match(secret, /^[0-9a-f]{12}$/);
      await button(joining, 'Save').click();
      await eventually(() => there.sql('select sign_up_code from settings') === secret, 'the code is kept');
      await shot(boss, 'joining-settings');

      const kitten = await device('kitten');
      await fill(kitten, 'kitten', { 'Email address': 'kitten@cats.example', 'Sign-up code': 'guess' });
      await kitten.getByText("That sign-up code isn't right.").waitFor();
      await shot(kitten, 'joining-form');
      await field(kitten, 'Sign-up code').fill(secret);
      await button(kitten, 'Make account').click();
      await kitten.getByRole('heading', { name: 'Look at your mail' }).waitFor();
      const { text } = await eventually(() => mail.mails.find(({ to }) => to === 'kitten@cats.example'), 'the code arrives');
      const digits = /^Subject: (\d{6})/m.exec(text)[1];
      await field(kitten, 'Code from the mail').fill(digits === '000000' ? '000001' : '000000');
      await button(kitten, 'Make account').click();
      await kitten.getByText("That code isn't right.").waitFor();
      await shot(kitten, 'joining-mail');
      await field(kitten, 'Code from the mail').fill(digits);
      await button(kitten, 'Make account').click();
      await kitten.locator('.welcome').waitFor();
      await button(kitten, 'Skip').click();

      // The admin sees the address, and nobody else is told it.
      await boss.goto(`${there.origin}/admin/people`);
      await boss.getByRole('button', { name: 'What you can do with kitten' }).click();
      await boss.getByText('kitten@cats.example').waitFor();
      await button(boss, 'Email address').click();
      await boss.getByLabel(/^New address/).fill('cat@cats.example');
      await boss.getByRole('dialog').getByRole('button', { name: 'Email address', exact: true }).click();
      await boss.getByText('cat@cats.example').waitFor();
    } finally {
      mail.close();
      await there.drop();
    }
  },

  // A look of one's own, everything closer together, less to draw, the clock and the picture behind one's feeds.
  async looks() {
    const page = await signUp('foxglove');
    await makeSpace(page, 'Wardrobe');
    for (const text of ['One', 'Two']) await say(page, text);
    const clock = page.locator('.members .clock b');
    const then = await clock.textContent();
    assert.match(then, /^\d\d:\d\d:\d\d$/);
    await eventually(async () => (await clock.textContent()) !== then, 'the clock goes');
    await shot(page, 'looks-usual');
    const settings = async () => {
      await you(page, 'Settings');
      await page.getByRole('tab', { name: 'Look' }).click();
      await page.locator('.wardrobe').waitFor();
    };
    const now = () => page.evaluate(() => [getComputedStyle(document.body).backgroundColor, document.documentElement.dataset.theme].join(' '));
    const usual = await now();
    await settings();
    for (const name of await page.locator('.wardrobe button').allTextContents()) {
      await page.locator('.wardrobe').getByRole('button', { name, exact: true }).click();
      await page.locator('.wardrobe button[aria-pressed="true"]', { hasText: name }).waitFor();
      // Text has to stand out from what is behind it, and weak text too.
      const weak = await page.evaluate(() => {
        const probe = document.body.appendChild(document.createElement('i'));
        const light = (color) => {
          probe.style.color = `var(--${color})`;
          const [r, g, b] = getComputedStyle(probe).color.match(/[\d.]+/g).map((part) => (part / 255 <= 0.03928 ? part / 255 / 12.92 : ((part / 255 + 0.055) / 1.055) ** 2.4));
          return r * 0.2126 + g * 0.7152 + b * 0.0722;
        };
        const stands = (one, other) => { const [a, b] = [light(one), light(other)].sort((a, b) => b - a); return (a + 0.05) / (b + 0.05); };
        const pairs = ['text', 'soft', 'faint', 'accent'].flatMap((what) => ['bg', 'side', 'panel', 'raised'].map((on) => [what, on])).concat([['on-accent', 'accent']]);
        const bad = pairs.filter(([a, b]) => stands(a, b) < 4.4).map((pair) => `${pair.join(' on ')} ${stands(...pair).toFixed(2)}`);
        probe.remove();
        return bad;
      });
      assert.deepEqual(weak, [], name);
      await page.keyboard.press('Escape');
      await page.locator('dialog').waitFor({ state: 'detached' });
      await shot(page, `looks-${name.toLowerCase().replaceAll(' ', '-')}`);
      await settings();
    }
    await page.locator('.wardrobe').getByRole('button', { name: 'Silver', exact: true }).click();
    await eventually(async () => (await now()).endsWith('light'), 'a light one');
    await wait(1500);
    await page.goto(`${origin}/`);
    assert.match(await now(), /light$/, 'before anything is drawn');
    await page.locator('.shell').waitFor();
    await eventually(async () => (await now()).endsWith('light'), 'and after');

    // One's own, and what it may not do.
    await settings();
    await page.getByText('Write it yourself').isVisible();
    await field(page, 'CSS').fill('.rail { outline: 3px solid red; } input[value^="a"] { color: red; } @media all { a[href*="x"], b { color: red; } }');
    await button(page, 'Put it on').click();
    await eventually(async () => (await page.locator('.left-out li').count()) === 2, 'two are left out');
    assert.equal(await page.locator('.rail').evaluate((rail) => getComputedStyle(rail).outlineWidth), '3px');
    await shot(page, 'looks-left-out');
    // One made for the old app.
    await page.locator('.wardrobe ~ details input[type=file]').setInputFiles({ name: 'mine.css', mimeType: 'text/css', buffer: Buffer.from(':root { --nu-color-bg-secondary: #102030; --nu-color-accent: #ffee00; } [data-nu-role="chat"] { color: red; }') });
    await eventually(async () => (await field(page, 'CSS').inputValue()).includes('#102030'), 'read from the file');
    await button(page, 'Put it on').click();
    await eventually(async () => (await now()) === 'rgb(16, 32, 48) dark', 'the old names count');
    await page.locator('.left-out').waitFor({ state: 'detached' });
    await button(page, 'Take it off').click();
    await eventually(async () => (await now()) === usual, 'as it was');

    // Less to draw, and closer together.
    await button(page, 'Less to draw').click();
    await page.getByRole('switch', { name: 'IRC mode' }).or(page.getByLabel('IRC mode')).first().click();
    await page.keyboard.press('Escape');
    await wait(1500);
    await page.goto(`${origin}/`);
    await page.locator('.rail .clock').waitFor();
    await page.locator('.rail .space:not(.dms, .add)').first().click();
    await message(page, 'Two').waitFor();
    assert.equal(await page.evaluate(() => `${document.documentElement.dataset.drawing} ${document.documentElement.dataset.density} ${document.getAnimations().length}`), 'safe irc 0');
    assert((await page.locator('.members').boundingBox()).width < 200);
    await shot(page, 'looks-irc');

    // Behind the feeds, on each device, and for nobody else.
    await settings();
    const chooser = page.waitForEvent('filechooser');
    await button(page, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'p.png', mimeType: 'image/png', buffer: png(900, 600) });
    await field(page, 'How dim it is').fill('30');
    await page.keyboard.press('Escape');
    await eventually(() => sql('select dim from feed_pictures') === '30', 'kept');
    await page.goto(`${origin}/everyone`);
    await page.locator('.behind img').waitFor();
    assert.equal(await page.locator('.behind').evaluate((behind) => behind.style.getPropertyValue('--dimmed')), '0.3');
    await write(page, 'With a view', 'Everyone');
    await post(page, 'With a view').waitFor();
    await shot(page, 'looks-feed');
    await settings();
    await button(page, 'Take it away').click();
    await page.keyboard.press('Escape');
    await page.locator('.behind').waitFor({ state: 'detached' });
  },

  async artists() {
    const mochi = await signUp('larkspur');
    const pepper = await signUp('campion');
    await pepper.goto(`${origin}/u/larkspur`);
    await button(pepper, '0 Followers').waitFor();
    await button(pepper, 'Follow').click();
    await button(pepper, '1 Follower').waitFor();
    await mochi.goto(`${origin}/watch`);
    await putOnWatch(mochi, await clip('sheet', 2), 'How I draw');
    await card(mochi, 'How I draw').first().waitFor();

    // Who follows them, and following back from there.
    await mochi.goto(`${origin}/u/larkspur`);
    await button(mochi, '1 Follower').click();
    const circle = mochi.getByRole('dialog', { name: 'Followers of larkspur' });
    await circle.getByText('campion').first().waitFor();
    await button(circle, 'Follow').click();
    await button(circle, 'Following').waitFor();
    await mochi.keyboard.press('Escape');
    await button(mochi, '1 Following').click();
    await mochi.getByRole('dialog', { name: 'Who you follow' }).getByText('campion').first().waitFor();
    await mochi.keyboard.press('Escape');

    // Their videos in a list, and what they take.
    await button(mochi, 'Edit profile').click();
    const dialog = mochi.locator('.dialog');
    await mochi.getByRole('tab', { name: 'Your page' }).click();
    const part = (name) => dialog.locator('.parts > li').filter({ has: mochi.locator('header b', { hasText: name }) });
    await button(mochi, 'Add your videos').click();
    await part('Video lists').getByLabel('Name of the list').fill('Lessons');
    await part('Video lists').getByLabel('How I draw').check();
    await button(mochi, 'Add commissions').click();
    const art = part('Commissions');
    assert.equal(await button(mochi, 'Add commissions').count(), 0, 'once on a page');
    await art.getByLabel('A note').fill('Back in March');
    await button(art, 'Add a type').click();
    await art.getByLabel('Type', { exact: true }).fill('Icon');
    await button(mochi, 'Save').click();
    await mochi.getByText('needs a name and a price').waitFor();
    await art.getByLabel('Price', { exact: true }).fill('$20');
    await art.getByLabel('Places').fill('3');
    await art.getByLabel('Of those open').selectOption('2');
    const chooser = mochi.waitForEvent('filechooser');
    await button(art, 'Choose an example').click();
    await (await chooser).setFiles({ name: 'icon.png', mimeType: 'image/png', buffer: png(300, 200) });
    await button(art, 'No example').waitFor();
    await button(art, 'Add a commission').click();
    await art.getByLabel('What', { exact: true }).fill('Two cats');
    await art.getByLabel('Stage', { exact: true }).selectOption('Sketch');
    await art.getByLabel('Client').selectOption({ label: 'campion @campion' });
    await shot(mochi, 'artists-editor');
    await button(mochi, 'Save').click();
    await dialog.waitFor({ state: 'detached' });
    await card(mochi, 'How I draw').waitFor();
    await mochi.getByText('Commissions: closed').first().waitFor();
    await mochi.getByText('campion (others see “Client”)').waitFor();
    // People who aren't signed in see the videos that are for everyone too, and can watch them.
    sql("update accounts set public_page = true where name = 'larkspur'");
    const visitor = await device('larkspur-visitor');
    await visitor.goto(`${origin}/u/larkspur`);
    const listed = visitor.locator('.video-list').filter({ has: visitor.locator('h4', { hasText: 'Lessons' }) });
    await listed.locator('.video-card', { hasText: 'How I draw' }).waitFor();
    assert.equal(await visitor.title(), 'larkspur on Purrlor');
    await listed.getByRole('link', { name: 'How I draw' }).click();
    await visitor.locator('video').waitFor();
    await visitor.context().close();

    // The client may be named, and is told when they open again.
    await pepper.goto(`${origin}/u/larkspur`);
    await pepper.getByText('2 of 3 open').waitFor();
    // A link to one kind of commission.
    await pepper.context().grantPermissions(['clipboard-read', 'clipboard-write']);
    await pepper.locator('.offers').getByRole('button', { name: /^Copy a link to/ }).first().click();
    await pepper.goto(await pepper.evaluate(() => navigator.clipboard.readText()));
    await pepper.locator('.offers li[data-linked]').waitFor();
    assert(await button(pepper, 'Request a commission').isDisabled(), 'closed');
    await pepper.getByRole('switch', { name: 'Show my name on this' }).click();
    await eventually(() => sql("select title from commission_agreed") === 'Two cats', 'agreed');
    await pepper.getByRole('switch', { name: 'Tell me when commissions open' }).click();
    await eventually(() => sql("select count(*) from commission_waits") === '1', 'waiting');
    await mochi.reload();
    await mochi.locator('.jobs').getByText('campion', { exact: true }).waitFor();
    await button(mochi, 'Open').click();
    await mochi.getByText('Commissions: open').first().waitFor();
    await mochi.getByLabel('Status note').fill('Two places');
    await mochi.getByLabel('Status note').press('Tab');
    await mochi.locator('.block').getByText('Two places').waitFor();
    await shot(mochi, 'artists-page');
    await pepper.locator('.rail').getByRole('button', { name: /^Notifications/ }).click();
    await pepper.getByText('takes commissions again').click();
    await pepper.waitForURL(`${origin}/u/larkspur`);
    await button(pepper, 'Request a commission').click();
    const form = pepper.getByRole('dialog', { name: 'Request a commission' });
    await form.getByLabel('What would you like?').fill('A cat in a hat');
    await form.getByLabel('Budget').fill('25');
    await shot(pepper, 'artists-request');
    await button(form, 'Send request').click();
    await seen(pepper, 'A cat in a hat');

    // Who is in a picture.
    await pepper.goto(`${origin}/following`);
    const box = pepper.locator('.column > .writer');
    const picking = pepper.waitForEvent('filechooser');
    await box.getByRole('button', { name: 'Add pictures or videos' }).click();
    await (await picking).setFiles({ name: 'us.png', mimeType: 'image/png', buffer: png(900, 600) });
    await button(box, 'Tag people in us.png').click();
    const tagger = pepper.getByRole('dialog', { name: 'Who is in it' });
    const picture = tagger.locator('.picture');
    const { width, height } = await picture.boundingBox();
    await picture.click({ position: { x: width / 4, y: height / 2 } });
    await tagger.getByLabel('Who is this?').fill('lark');
    await tagger.getByLabel('Who is this?').press('Enter');
    await tagger.locator('.tag-at', { hasText: 'larkspur' }).waitFor();
    await shot(pepper, 'artists-tagger');
    await button(tagger, 'Done').click();
    await box.getByText('1 tagged').waitFor();
    await write(pepper, 'The two of us');
    await post(pepper, 'The two of us').getByRole('button', { name: /^1 person tagged/ }).click();
    const spot = await post(pepper, 'The two of us').locator('.tag-at').evaluate((tag) => [parseFloat(tag.style.left), parseFloat(tag.style.top)].map(Math.round));
    assert.deepEqual(spot, [25, 50]);
    await shot(pepper, 'artists-tagged');
    await mochi.locator('.rail').getByRole('button', { name: /^Notifications/ }).click();
    // The same may be said for a moment in a corner of the window, too.
    await mochi.getByRole('link', { name: /tagged you in a picture The two of us/ }).click().catch(async (error) => {
      throw new Error(`${error.message}\n${mochi.url()}\n${(await mochi.locator('main').innerText()).slice(0, 900)}`);
    });
    await post(mochi, 'The two of us').getByRole('button', { name: 'Like', exact: true }).click();
    await post(mochi, 'The two of us').getByRole('button', { name: 'Like, 1' }).waitFor();

    // What one likes, for oneself alone.
    await eventually(() => sql("select count(*) from post_likes l join accounts a on a.id = l.account where a.name = 'larkspur'") === '1', 'liked');
    await mochi.goto(`${origin}/u/larkspur`);
    await button(mochi, 'Likes').click();
    await post(mochi, 'The two of us').waitFor();
    await pepper.goto(`${origin}/u/larkspur`);
    await button(pepper, 'Posts').waitFor();
    assert.equal(await button(pepper, 'Likes').count(), 0, 'not for others');
  },

  async activity() {
    const mochi = await signUp('sowthistle', { on: await wholeBrowser(), permissions: ['notifications'] });
    const pepper = await signUp('plantain');
    const read = await fakePush(mochi, '/push/sowthistle');
    await turnOnNotifications(mochi);
    await mochi.keyboard.press('Escape');
    await mochi.goto(`${origin}/following`);
    await write(mochi, 'A small thistle', 'Everyone');
    await eventually(() => sql("select count(*) from posts where text = 'A small thistle'") === '1', 'posted');
    const id = sql("select id from posts where text = 'A small thistle'");
    await lookAway(mochi, true);
    await settled(mochi);

    await pepper.goto(`${origin}/p/${id}`);
    await post(pepper, 'A small thistle').getByRole('button', { name: /^Like/ }).click();
    const box = pepper.getByRole('textbox', { name: 'Write a comment' });
    await box.fill('Prickly, @sowthistle');
    await box.press('Enter');
    await mochi.getByRole('button', { name: /^Notifications, \d+ new/ }).waitFor();
    // The like and the comment have one of their own each.
    assert.equal((await shown(mochi, `post-${id}`))?.url, `/p/${id}`);

    // A click on it opens the post, and it goes away.
    await lookAway(mochi, false);
    await mochi.context().serviceWorkers()[0].evaluate(async (tag) => {
      const [notification] = await registration.getNotifications({ tag });
      dispatchEvent(new NotificationEvent('notificationclick', { notification }));
    }, `post-${id}`);
    await mochi.waitForURL(`${origin}/p/${id}`);
    await mochi.locator('.comment', { hasText: 'Prickly' }).waitFor();
    await eventually(async () => !(await notifications(mochi)).some((one) => one.tag === `post-${id}` || one.tag === `likes-${id}`), 'put away');

    await mochi.locator('.rail').getByRole('button', { name: /^Notifications/ }).click();
    await mochi.waitForURL(`${origin}/activity`);
    await mochi.getByRole('heading', { name: 'Notifications' }).waitFor();
    await mochi.locator('.activity li', { hasText: 'liked your post' }).waitFor();
    await mochi.locator('.activity li', { hasText: /commented on your post|mentioned you/ }).waitFor();
    await mochi.locator('.activity li[data-new]').first().waitFor();
    await shot(mochi, 'activity');
    await mochi.locator('.rail').getByRole('button', { name: 'Notifications', exact: true }).waitFor();
    assert.equal(await mochi.locator('.rail [aria-current="true"]').getAttribute('title'), 'Notifications');
    await mochi.reload();
    await mochi.locator('.activity li').first().waitFor();
    assert.equal(await mochi.locator('.activity li[data-new]').count(), 0, 'seen is remembered');

    // Older ones stay when something new comes, and what is being read doesn't move.
    sql(`insert into activity (id, account, at, what, by, post, seen) select gen_random_uuid(), a.id, 0, 'mention', b.id, '${id}', true from accounts a, accounts b, generate_series(1, 90) where a.name = 'sowthistle' and b.name = 'plantain'`);
    await mochi.reload();
    await button(mochi, 'Show older').click();
    await eventually(async () => (await mochi.locator('.activity li').count()) === 92, 'all of them');
    const place = () => mochi.evaluate(() => { const feed = document.querySelector('.feed'); const row = feed.querySelectorAll('li')[feed.querySelectorAll('li').length - 40]; return row.getBoundingClientRect().top; });
    await mochi.evaluate(() => { const feed = document.querySelector('.feed'); feed.querySelectorAll('li')[52].scrollIntoView(); });
    await wait(300);
    const was = await place();
    await box.fill('Still prickly');
    await box.press('Enter');
    await eventually(async () => (await mochi.locator('.activity li').count()) === 93, 'one more, and none lost');
    await wait(300);
    assert.ok(Math.abs((await place()) - was) < 2, 'it stood still');
    await mochi.reload();
    await mochi.locator('.activity li').first().waitFor();
    await mochi.locator('.activity .happened').first().click();
    await mochi.waitForURL(`${origin}/p/${id}`);

    // Likes of one post are told together, also along the bottom, and what somebody says about it leads to that.
    sql(`with cats as (insert into accounts (id, name, password) values (gen_random_uuid(), 'okra', ''), (gen_random_uuid(), 'otter', ''), (gen_random_uuid(), 'ocelot', '') returning id) insert into activity (id, account, at, what, by, post, seen) select gen_random_uuid(), a.id, 1, 'like', cats.id, '${id}', true from accounts a, cats where a.name = 'sowthistle'`);
    await post(pepper, 'A small thistle').getByRole('button', { name: /^Repost/ }).click();
    await button(pepper, 'Repost with your words').click();
    await pepper.getByRole('textbox', { name: 'Add your words' }).fill('Mind the prickles');
    await pepper.getByRole('dialog').getByRole('button', { name: 'Post', exact: true }).click();
    await eventually(() => sql("select count(*) from posts where text = 'Mind the prickles'") === '1', 'quoted');
    await mochi.goto(`${origin}/activity`);
    await mochi.locator('.activity li', { hasText: /(okra|otter|ocelot) and 2 others liked your post/ }).waitFor();
    await mochi.locator('.ticker li', { hasText: 'plantain quoted your post' }).first().waitFor();
    await shot(mochi, 'activity-together');
    await mochi.locator('.activity').locator('..').getByRole('button', { name: 'Mentions', exact: true }).click();
    await mochi.locator('.activity li', { hasText: 'mentioned you' }).first().waitFor();
    assert.equal(await mochi.locator('.activity li', { hasText: /liked|quoted/ }).count(), 0, 'only who speaks to them');
    await mochi.locator('.activity').locator('..').getByRole('button', { name: 'All', exact: true }).click();
    await mochi.locator('.activity li', { hasText: 'plantain @plantain quoted your post' }).locator('a').click();
    await mochi.locator('article.post', { hasText: 'Mind the prickles' }).waitFor();
    assert.notEqual(mochi.url(), `${origin}/p/${id}`);
  },

  /** A post written offline is sent later, a draft is kept, and a refused post says so. */
  async later() {
    const page = await signUp('charlock');
    await page.goto(`${origin}/following`);
    await write(page, 'Before the fog', 'Everyone');
    await eventually(() => sql("select count(*) from posts where text = 'Before the fog'") === '1', 'posted');
    await page.reload();
    await post(page, 'Before the fog').waitFor();
    // The feed is kept a moment later.
    await wait(2000);
    const context = page.context();
    let blocked = true;
    // What the server says of the post, while it isn't to arrive yet.
    let held = null;
    await context.routeWebSocket(/live/, (socket) => {
      if (blocked) return socket.close();
      const server = socket.connectToServer();
      server.onMessage((news) => (held && Buffer.from(news).includes('Before the fog') ? held.push(() => socket.send(news)) : socket.send(news)));
    });
    await page.reload();
    // What was there is kept, and opens. What was never opened here isn't.
    await post(page, 'Before the fog').waitFor();
    await post(page, 'Before the fog').getByRole('link', { name: 'Comments' }).click();
    await page.getByText('No comments yet.').waitFor();
    // Back again, while the server takes its time: it stays, and nobody says that it is gone.
    await page.evaluate(() => {
      window.said = false;
      new MutationObserver(() => (window.said ||= document.body.textContent.includes("This post isn't there any more"))).observe(document.body, { subtree: true, childList: true, characterData: true });
    });
    held = [];
    blocked = false;
    await wait(1200);
    await page.evaluate(() => dispatchEvent(new Event('online')));
    await eventually(() => held.length, 'the server has answered');
    await wait(500);
    assert.equal(await post(page, 'Before the fog').count(), 1, 'it is still there');
    const late = held;
    held = null;
    late.forEach((send) => send());
    await wait(500);
    assert.equal(await post(page, 'Before the fog').count(), 1);
    assert.equal(await page.evaluate(() => window.said), false, 'never said to be gone');
    blocked = true;
    await page.goto(`${origin}/everyone`);
    await page.getByText("You're offline, and this feed wasn't opened here lately").waitFor();
    await page.goto(`${origin}/following`);
    await write(page, 'From inside the fog');
    await page.locator('article.unsent', { hasText: 'From inside the fog' }).getByText("Waiting. It is sent when you're back.").waitFor();
    await shot(page, 'feed-offline');
    // Saved, a moment later.
    await wait(800);
    await page.reload();
    await page.locator('article.unsent', { hasText: 'From inside the fog' }).waitFor();
    // Changed meanwhile: what is kept gives way to what the server says.
    sql("update posts set text = 'Before the thick fog' where text = 'Before the fog'");
    blocked = false;
    // The network is back, and nobody has to do anything. An attempt that hangs since a second isn't waited for.
    await wait(1200);
    await page.evaluate(() => dispatchEvent(new Event('online')));
    await post(page, 'From inside the fog').locator('.who-wrote').waitFor();
    await post(page, 'Before the thick fog').waitFor();
    assert.equal(await post(page, 'Before the fog').count(), 0);
    assert.equal(await page.locator('article.post', { hasText: 'From inside the fog' }).count(), 1, 'once');
    assert.equal(sql("select count(*) from posts where text = 'From inside the fog'"), '1');

    // A draft is still there after leaving.
    const box = page.getByRole('textbox', { name: 'Write a post' });
    await box.fill('Half a thought');
    await page.locator('.rail').getByRole('button', { name: /^Notifications/ }).click();
    await page.waitForURL(`${origin}/activity`);
    await page.locator('.rail').getByRole('button', { name: 'Feed', exact: true }).click();
    await eventually(async () => (await box.inputValue()) === 'Half a thought', 'the draft is back');
    await box.fill('');

    // Refused by the server: it says so, and can be tried again or thrown away.
    await button(page, 'Back').count();
    await page.goto(`${origin}/`);
    await makeSpace(page, 'Fogbank');
    await page.getByRole('button', { name: /^Feed/ }).click();
    await post(page, 'Before the thick fog').waitFor();
    sql("delete from members where account = (select id from accounts where name = 'charlock')");
    await write(page, 'For a Space that is gone', 'Fogbank');
    const refused = page.locator('article.unsent', { hasText: 'For a Space that is gone' });
    await refused.getByText('Not posted.').waitFor();
    await refused.getByRole('button', { name: 'Try again' }).click();
    await refused.getByText('Not posted.').waitFor();
    await refused.getByRole('button', { name: 'Discard' }).click();
    await refused.waitFor({ state: 'detached' });
  },

  /** Who may do what in a Space's posts, and what a post can hold. */
  async rules() {
    const mochi = await signUp('orache');
    await makeSpace(mochi, 'Verge');
    const link = await invite(mochi);
    const pepper = await signUp('burnet');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const space = mochi.url().split('/')[4];
    await mochi.goto(`${origin}/s/${space}/posts`);

    // Someone is offered after an `@`, and the mention is marked for them.
    const box = mochi.locator('.column > .writer textarea');
    await box.fill('Hello @bur');
    await mochi.locator('.writer .suggestions button', { hasText: 'burnet' }).click();
    await eventually(async () => (await box.inputValue()).startsWith('Hello @burnet'), 'completed');
    await box.pressSequentially(' see http://cats.test/cat');
    await mochi.locator('.writer').getByRole('button', { name: 'Post', exact: true }).click();
    await eventually(() => sql("select count(*) from posts where text like 'Hello @burnet%' and embeds is not null") === '1', 'posted, with a preview');
    await pepper.goto(`${origin}/s/${space}/posts`);
    await post(pepper, 'Hello').locator('.mention.me', { hasText: '@burnet' }).waitFor();
    await post(pepper, 'Hello').locator('.embed .title', { hasText: 'A cat on a <b>wall</b>' }).waitFor();
    await shot(pepper, 'post-embed');
    assert.equal(await button(pepper, 'Remove this preview').count(), 0);
    assert.equal(await post(pepper, 'Hello').getByRole('button', { name: 'More' }).count(), 1);
    await post(pepper, 'Hello').getByRole('button', { name: 'More' }).click();
    assert.equal(await button(pepper, 'Edit').count() + (await button(pepper, 'Delete').count()) + (await button(pepper, 'Change who sees it').count()), 0, "not theirs to change");
    // The menu is done with by keyboard too.
    await pepper.keyboard.press('Escape');
    await button(pepper, 'Copy the link').waitFor({ state: 'detached' });
    await mochi.reload();
    await post(mochi, 'Hello').getByRole('button', { name: 'Remove this preview' }).click();
    await mochi.locator('.embed').waitFor({ state: 'detached' });
    await pepper.reload();
    await post(pepper, 'Hello').waitFor();
    // What was kept of the feed is there first, and then the server's.
    await pepper.locator('.embed').waitFor({ state: 'detached' });

    // Before others have commented it can go to anyone, and after that only to fewer.
    const choices = async () => {
      await post(mochi, 'Hello').getByRole('button', { name: 'More' }).click();
      await button(mochi, 'Change who sees it').click();
      await mochi.locator('.choices button').first().waitFor();
      const all = await mochi.locator('.choices button').allTextContents();
      await button(mochi, 'Close').click();
      return all;
    };
    assert.deepEqual(await choices(), ['Everyone', 'People who are signed in', 'Followers', 'Only me', 'Verge']);
    await post(pepper, 'Hello').getByRole('link', { name: 'Comments' }).click();
    await pepper.getByRole('textbox', { name: 'Write a comment' }).fill('Hello yourself');
    await button(pepper, 'Send').click();
    await eventually(() => sql("select count(*) from comments where text = 'Hello yourself'") === '1', 'commented');
    await mochi.reload();
    assert.deepEqual(await choices(), ['Only me', 'Verge']);

    // A timeout stops writing and liking, and says until when.
    await pepper.goto(`${origin}/s/${space}/posts`);
    await pepper.locator('.column > .writer').waitFor();
    await mochi.goto(`${origin}/s/${space}`);
    await mochi.locator('.member', { hasText: 'burnet' }).click();
    await button(mochi, 'Time out').click();
    await pepper.getByText('You are timed out until').waitFor();
    assert.equal(await pepper.locator('.column > .writer').count(), 0);
    assert.equal(await post(pepper, 'Hello').getByRole('button', { name: /^Like/ }).isDisabled(), true);
    await post(pepper, 'Hello').getByRole('link', { name: /^Comments/ }).click();
    await pepper.locator('.comments').getByText('You are timed out until').waitFor();
  },

  /** On a phone: one pane at a time, with a way back, and nothing sticking out. */
  async narrow() {
    const page = await signUp('goosegrass', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true, colorScheme: 'light' });
    await makeSpace(page, 'Ditch');
    const fits = async () => assert.equal(await page.evaluate(() => [...document.querySelectorAll('.social *')].every((part) => part.closest('.places') || part.getBoundingClientRect().right <= innerWidth + 0.5) && document.documentElement.scrollWidth <= innerWidth), true, 'nothing sticks out');
    await button(page, 'Back to the channels').click().catch(() => {});
    await page.getByRole('button', { name: /^Feed/ }).click();
    await page.waitForURL(`${origin}/following`);
    assert.equal(await page.locator('.rail').isVisible(), false);
    await write(page, 'A very-long-word-that-has-no-place-to-break-at-all-and-goes-on-and-on-and-on-and-on-and-on', 'Everyone');
    const chooser = page.waitForEvent('filechooser');
    await button(page, 'Add pictures or videos').click();
    await (await chooser).setFiles({ name: 'wide.png', mimeType: 'image/png', buffer: png(1600, 500) });
    await page.locator('.chosen li small').waitFor();
    await write(page, 'With a picture http://cats.test/cat', 'Everyone');
    await post(page, 'With a picture').locator('.embed img').waitFor().catch(() => {});
    await post(page, 'With a picture').locator('.files img').waitFor();
    await fits();
    await shot(page, 'phone-feed');
    await post(page, 'With a picture').locator('.when').click();
    await page.waitForURL(/\/p\//);
    await fits();
    await shot(page, 'phone-post');
    await button(page, 'Back').click();
    await page.waitForURL(`${origin}/following`);
    await page.getByRole('link', { name: 'You', exact: true }).click();
    await post(page, 'With a picture').waitFor();
    await fits();
    await shot(page, 'phone-profile');
    await page.getByRole('link', { name: 'Following', exact: true }).click();
    await button(page, 'Back').click();
    await page.locator('.channels').waitFor();
    await page.locator('.channels .channel button', { hasText: 'Posts' }).click();
    await page.waitForURL(/\/posts$/);
    await fits();
    await button(page, 'Back').click();
    await page.locator('.channels').waitFor();
    await shot(page, 'phone-list-posts');
  },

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
    await sayOnPhone(pepper, '@everyone me too');
    await seen(mochi, 'me too');
    assert.equal(await message(mochi, 'me too').locator('.mention').count(), 0, 'not theirs to use');

    // Nothing from pond: it goes quiet, and counts nothing.
    await pepper.locator('.channel button', { hasText: 'pond' }).first().click();
    await pepper.getByPlaceholder('Message #pond').waitFor();
    await button(pepper, 'Notifications here').click();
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
    await second.locator('.rail .space:not(.dms, .add)').first().click();
    await second.locator('.channel[data-quiet]', { hasText: 'pond' }).waitFor();
    await second.locator('.channels .title').click();
    await eventually(async () => (await second.getByLabel('Notify me about').inputValue()) === 'all', 'the Space is at all messages');
    await second.keyboard.press('Escape');
    // A change to how one signs in can't be missed on the other devices.
    await you(second, 'Settings');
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
    const pepper = await signUp('hyssop', { on: await wholeBrowser(), permissions: ['notifications'] });
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();
    const read = await fakePush(pepper, '/push/hyssop');
    await turnOnNotifications(pepper);
    await shot(pepper, 'notification-settings');
    await pepper.keyboard.press('Escape');
    await eventually(() => sql("select count(*) from push_subscriptions where endpoint = 'http://cats.test/push/hyssop'") === '1', 'subscribed');
    const address = pepper.url();

    await lookAway(pepper, true);
    await settled(pepper);
    await say(mochi, 'Are you there, @hyssop?');
    const first = await shown(pepper, address.split('/').at(-1));
    assert.equal(first?.title, 'tansy in #general · Herbs');
    assert.equal(first.body, 'Are you there, @hyssop?');
    assert.equal(first.url, new URL(address).pathname);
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
    await pepper.evaluate(() => navigator.serviceWorker.ready.then(() => true));
    // One that is still starting never hears it, so it is handed over until it is there: it shows only once.
    const deliver = (data, there, what) => eventually(async () => {
      await devtools.send('ServiceWorker.deliverPushMessage', { origin, registrationId: registration, data: JSON.stringify(data) });
      await wait(1500);
      return (await notifications(pepper)).find(there);
    }, what);
    const arrived = await deliver(notice, () => true, 'the worker shows it');
    assert.deepEqual([arrived.title, arrived.url], ['tansy in #general · Herbs', new URL(address).pathname]);
    // An address elsewhere is never followed, whatever a push says.
    const other = await deliver({ title: 'x', tag: 'other', url: 'https://elsewhere.invalid/a' }, (one) => one.tag === 'other', 'the worker shows the other');
    assert.equal(other.url, '/', 'only our own addresses');
    assert.equal((await notifications(pepper)).length, 2);
    // A click opens the channel in the tab that is there.
    await pepper.goto(`${origin}/`);
    await button(pepper, 'Make or join a Space').first().waitFor();
    await button(pepper, 'Make or join a Space').first().click();
    await field(pepper, 'Name of a new Space').fill('Elsewhere');
    await button(pepper, 'Make it').click();
    await pepper.getByPlaceholder('Message #general').waitFor();
    await eventually(async () => context.serviceWorkers()[0], 'a worker');
    // Again if need be: the app was in that channel a moment ago, and puts away what is read there.
    await deliver({ ...notice, tag: 'clicked' }, (one) => one.tag === 'clicked', 'shown');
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
    await you(pepper, 'Settings');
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
    await sayOnPhone(pepper, '<img src=x onerror=alert(1)> ||secret||');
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
    await button(message(pepper, 'Nice try, really'), 'edited').waitFor();
    await say(mochi, 'Oops');
    await seen(pepper, 'Oops');
    await message(mochi, 'Oops').hover();
    await button(mochi, 'Delete').click();
    await button(mochi, 'Delete it').click();
    await pepper.locator('.text.gone').waitFor();
    assert.equal((await texts(pepper)).includes('Oops'), false);
    await shot(mochi, 'talk');

    // What was begun is there again after leaving, and one goes on behind it.
    await mochi.locator('.composer textarea').fill('Half a');
    await button(mochi, 'Posts').click();
    await mochi.locator('.composer textarea').waitFor({ state: 'detached' });
    await mochi.goBack();
    await mochi.locator('.composer textarea').waitFor();
    await mochi.waitForFunction(() => document.activeElement?.matches('.composer textarea'));
    await mochi.keyboard.type(' thought');
    assert.equal(await mochi.locator('.composer textarea').inputValue(), 'Half a thought');
    await mochi.locator('.composer textarea').fill('');

    // Another channel: what comes in the first one is unread until it is looked at.
    await button(mochi, 'New channel').click();
    await field(mochi, 'Name').fill('naps');
    await button(mochi, 'Make it').click();
    await mochi.getByPlaceholder('Message #naps').waitFor();
    await sayOnPhone(pepper, 'Anyone here?');
    await sayOnPhone(pepper, 'Hello?');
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
    await second.locator('.rail .space:not(.dms, .add)').first().click();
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
    // Also when the page is left right after the last letter.
    await mochi.locator('.composer textarea').fill('not yet, but soon');
    await mochi.reload();
    await mochi.waitForFunction(() => document.querySelector('.composer textarea')?.value === 'not yet, but soon');
  },

  /** Words one listens for, answers, follows, sounds, the line along the bottom, and muting a post. */
  async listening() {
    const saxifrage = await signUp('saxifrage');
    await makeSpace(saxifrage, 'Meadow');
    const link = await invite(saxifrage);
    const milkwort = await signUp('milkwort');
    await join_(milkwort, link);
    // What would be heard, as nothing is played here.
    const ear = (page) => page.evaluate(() => { window.heard = []; window.purrlorSound = (...sound) => window.heard.push(sound.join(' ')); });
    const heard = (page) => page.evaluate(() => window.heard.splice(0));
    await ear(saxifrage);
    await ear(milkwort);

    await you(saxifrage, 'Settings');
    await saxifrage.getByRole('tab', { name: 'Notifications' }).click();
    await field(saxifrage, 'Word or phrase').fill('honey*');
    await button(saxifrage, 'Add').click();
    await saxifrage.getByRole('list', { name: 'Words you listen for' }).getByText('honey*').waitFor();
    await field(saxifrage, 'Word or phrase').fill('*');
    await button(saxifrage, 'Add').click();
    await saxifrage.getByText('That would be every word there is.').waitFor();
    await saxifrage.getByLabel('New followers').uncheck();
    await eventually(() => sql("select words || follows::text from hearing h join accounts a on a.id = h.account where a.name = 'saxifrage'") !== '', 'kept');
    await shot(saxifrage, 'listening-settings');
    await saxifrage.getByLabel('Sound', { exact: true }).selectOption('glass');
    await eventually(async () => (await heard(saxifrage)).includes('glass true 0.5'), 'it is played when chosen');
    await saxifrage.keyboard.press('Escape');

    // Somewhere else than in the channel, she is told.
    await wait(1500);
    await saxifrage.goto(`${origin}/following`);
    await ear(saxifrage);
    await settled(saxifrage);
    await say(milkwort, 'Who wants honeycomb?');
    assert.deepEqual(await heard(milkwort), ['marimba false 0.5'], 'her own message');
    await eventually(async () => (await heard(saxifrage)).join() === 'glass true 0.5', 'it came');
    await saxifrage.getByRole('button', { name: 'Notifications, 1 new' }).first().waitFor();
    const ticker = saxifrage.getByRole('complementary', { name: "What's new" });
    await ticker.getByText('said a word you listen for in #general').waitFor();
    await shot(saxifrage, 'ticker');
    await saxifrage.locator('.rail').getByRole('button', { name: /^Notifications/ }).click();
    await saxifrage.locator('.activity li', { hasText: 'said a word you listen for in #general' }).locator('a').click();
    await seen(saxifrage, 'Who wants honeycomb?');

    // An answer.
    await say(saxifrage, 'Me!');
    await seen(milkwort, 'Me!');
    await milkwort.goto(`${origin}/following`);
    await message(saxifrage, 'Who wants honeycomb?').hover();
    await message(saxifrage, 'Who wants honeycomb?').getByRole('button', { name: 'Reply', exact: true }).click();
    await say(saxifrage, 'All of it');
    await milkwort.getByRole('button', { name: 'Notifications, 1 new' }).first().waitFor();
    await milkwort.goto(`${origin}/activity`);
    await milkwort.locator('.activity li', { hasText: 'answered you in #general' }).waitFor();

    // A follow is on the page, though she doesn't want to be told.
    await milkwort.goto(`${origin}/u/saxifrage`);
    await button(milkwort, 'Follow').click();
    await saxifrage.goto(`${origin}/activity`);
    await saxifrage.locator('.activity li', { hasText: 'milkwort @milkwort followed you' }).waitFor();
    await shot(saxifrage, 'activity-kinds');
    await saxifrage.locator('.activity li', { hasText: 'followed you' }).locator('a').click();
    await saxifrage.waitForURL(`${origin}/u/milkwort`);

    // Nothing more of a muted post.
    await saxifrage.goto(`${origin}/following`);
    await write(saxifrage, 'Bees', 'Everyone');
    await post(saxifrage, 'Bees').getByRole('button', { name: 'More' }).click();
    await button(saxifrage, 'Mute its notifications').click();
    await eventually(() => sql('select count(*) from post_mutes') !== '0', 'muted');
    await post(saxifrage, 'Bees').getByRole('button', { name: 'More' }).click();
    await button(saxifrage, 'Unmute its notifications').waitFor();
    await saxifrage.keyboard.press('Escape');

    // The line along the bottom can go.
    await ticker.waitFor();
    await you(saxifrage, 'Settings');
    await saxifrage.getByRole('tab', { name: 'Notifications' }).click();
    await saxifrage.getByLabel(/^Show what's new along the bottom/).uncheck();
    await saxifrage.keyboard.press('Escape');
    await eventually(async () => await ticker.count() === 0, 'gone');
    await wait(1500);
    await saxifrage.reload();
    await saxifrage.locator('.rail').waitFor();
    await wait(3000);
    assert.equal(await ticker.count(), 0, 'and stays gone');
  },

  /** No connection: the saved copy is there at once, what is written waits, and it arrives once. */
  // Who is there, who writes, and how far others have read.
  async here() {
    const [mira, nori] = await Promise.all(['mira', 'nori'].map((name) => signUp(name)));
    await makeSpace(mira, 'The Window Sill');
    await join_(nori, await invite(mira));
    await nori.getByPlaceholder('Message #general').waitFor();
    if (!(await mira.locator('.members').isVisible())) await mira.getByRole('button', { name: 'Members' }).first().click();
    const row = mira.locator('.members .member').filter({ hasText: 'nori' });
    await row.locator('.at[data-state="online"]').waitFor();

    await you(nori, 'Set a status');
    await field(nori, 'Status').fill('Watching birds');
    await field(nori, 'While you write, others see').fill('chirping');
    await button(nori, 'Save').click();
    await row.locator('.words', { hasText: 'Watching birds' }).waitFor();
    await you(nori, 'Away');
    await row.locator('.at[data-state="away"]').waitFor();
    await row.click();
    await mira.locator('.standing', { hasText: 'Away: Watching birds' }).waitFor();
    await shot(mira, 'here-card');
    await mira.keyboard.press('Escape');

    // Writing, and that it is over once it is sent.
    await nori.locator('.composer textarea').pressSequentially('A bird');
    await mira.locator('.writers', { hasText: 'nori is chirping' }).waitFor();
    await shot(mira, 'here-writing');
    await nori.locator('.composer textarea').press('Enter');
    await seen(mira, 'A bird');
    assert.equal((await mira.locator('.writers').textContent()).trim(), '', 'they are done writing');
    // It ends by itself for someone who goes on to something else.
    await mira.locator('.composer textarea').pressSequentially('Where');
    await nori.locator('.writers', { hasText: 'mira is typing' }).waitFor();
    await mira.locator('.composer textarea').fill('');
    await nori.locator('.writers span').waitFor({ state: 'detached' });

    await say(mira, 'On the fence');
    const read = message(mira, 'On the fence').locator('.seen');
    await read.waitFor();
    assert.equal(await read.getAttribute('title'), 'Read by nori');
    assert.equal(await mira.locator('.seen').count(), 1, 'one is only under the last one read');
    await shot(mira, 'here-read');

    // With receipts off, and then invisible.
    await you(nori, 'Watching birds');
    await nori.getByRole('switch', { name: 'Show what you have read' }).click();
    await button(nori, 'Save').click();
    await eventually(() => sql("select receipts from statuses s join accounts a on a.id = s.account where a.name = 'nori'") === 'f', 'receipts are off');
    await say(mira, 'Still there?');
    await seen(nori, 'Still there?');
    await wait(2500);
    assert.equal(await message(mira, 'Still there?').locator('.seen').count(), 0, 'nobody sees that it was read');
    await you(nori, 'Invisible');
    await mira.locator('.members section[data-out] .member').filter({ hasText: 'nori' }).waitFor();
    assert.equal(await row.locator('.words').count(), 0);
    // It is theirs, not the device's.
    await nori.reload();
    await nori.locator('.self .at[data-state="offline"]').waitFor();
    await you(nori, 'Online');
    await row.locator('.at[data-state="online"]').waitFor();
    await nori.close();
    await mira.locator('.members section[data-out] .member').filter({ hasText: 'nori' }).waitFor({ timeout: 15_000 });
  },

  // What people like to be called, everywhere and at once, and that nobody passes for someone else by it.
  async called() {
    const kale = await signUp('kale');
    await makeSpace(kale, 'Kitchen');
    const link = await invite(kale);
    const kerria = await signUp('kerria');
    await join_(kerria, link);
    await kerria.getByPlaceholder('Message #general').waitFor();
    await say(kerria, 'The soup is on');
    await seen(kale, 'The soup is on');
    const like = async (page, name, display) => {
      const before = page.url();
      await page.goto(`${origin}/u/${name}`);
      await button(page, 'Edit profile').click();
      await field(page, 'Name').fill(display);
      await button(page, 'Save').click();
      await page.locator('.dialog').waitFor({ state: 'detached' });
      await page.goto(before);
      await page.getByPlaceholder(/Message/).waitFor();
    };
    const last = () => sql(`select last from logs where id like '%${kale.url().split('/')[4]}'`);
    const before = last();
    await like(kerria, 'kerria', 'Kerria Gold');

    // Above what was written already, in the list, while typing, and when mentioned. Her account shows when pointing at it.
    const name = message(kale, 'The soup is on').locator('.name');
    await name.filter({ hasText: 'Kerria Gold' }).waitFor();
    assert.equal(await name.getAttribute('title'), '@kerria:localhost');
    const members = kale.getByRole('complementary', { name: 'Members' });
    await members.getByRole('button', { name: /Kerria Gold/ }).waitFor();
    assert.equal(last(), before, 'nothing of it is in the log of the Space');
    await members.getByRole('searchbox').fill('gold');
    assert.equal(await members.locator('.member').count(), 1);
    await members.getByRole('searchbox').fill('');
    await kerria.locator('.composer textarea').pressSequentially('hm');
    await kale.getByText('Kerria Gold is typing…').waitFor();
    await kerria.locator('.composer textarea').fill('');
    await say(kale, 'Is it hot, @kerria gold?');
    const chip = message(kale, 'Is it hot').locator('.mention');
    await chip.filter({ hasText: '@Kerria Gold' }).waitFor();
    assert.equal(await chip.getAttribute('title'), '@kerria:localhost');
    await message(kerria, 'Is it hot').locator('.mention.me').waitFor();
    assert.equal(sql("select text from messages where text like 'Is it hot%'"), 'Is it hot, @kerria?');
    await message(kerria, 'Is it hot').hover();
    await message(kerria, 'Is it hot').getByRole('button', { name: 'React with 👍' }).click();
    await message(kale, 'Is it hot').getByRole('button', { name: /Kerria Gold reacted with 👍/ }).waitFor();
    await shot(kale, 'called');

    // In DMs and their titles.
    await members.getByRole('button', { name: /Kerria Gold/ }).click();
    const card = kale.getByRole('dialog', { name: 'Kerria Gold' });
    await card.getByText('@kerria:localhost').waitFor();
    await button(kale, 'Write to Kerria Gold').click();
    await kale.getByPlaceholder('Message Kerria Gold').waitFor();
    await say(kale, 'Keep me a bowl');
    await button(kerria, 'Direct messages, 1 unread').click();
    await kerria.locator('.channel.dm button', { hasText: 'kale' }).click();
    await seen(kerria, 'Keep me a bowl');

    // Someone who takes her name is told apart, and so is she.
    const kudzu = await signUp('kudzu');
    await join_(kudzu, link);
    await kudzu.getByPlaceholder('Message #general').waitFor();
    await like(kudzu, 'kudzu', 'KERRIA gold');
    await say(kudzu, 'It is me');
    await kale.goBack();
    await message(kale, 'It is me').getByRole('button', { name: 'KERRIA gold (@kudzu)' }).waitFor();
    await message(kale, 'The soup is on').getByRole('button', { name: 'Kerria Gold (@kerria)' }).waitFor();
    await shot(kale, 'called-alike');
    // The name in this Space goes first.
    await members.getByRole('button', { name: /@kudzu/ }).click();
    await field(kale, 'Nickname in this Space').fill('Weed');
    await button(kale, 'Save the nickname').click();
    await kale.getByRole('dialog', { name: 'Weed' }).waitFor();
    await kale.keyboard.press('Escape');
    await message(kale, 'It is me').getByRole('button', { name: 'Weed', exact: true }).waitFor();
    await message(kale, 'The soup is on').getByRole('button', { name: 'Kerria Gold', exact: true }).waitFor();

    // It is there without a connection, also of those the server wasn't asked about since.
    await wait(1500);
    await kale.context().routeWebSocket(/live/, (socket) => socket.close());
    await kale.reload();
    await message(kale, 'The soup is on').getByRole('button', { name: 'Kerria Gold', exact: true }).waitFor();
    await message(kale, 'It is me').getByRole('button', { name: 'Weed', exact: true }).waitFor();
    await kale.locator('.offline').waitFor();
  },

  // What is offered while writing: at the cursor, by the arrow keys, and ordinary emoji by their names.
  async suggestions() {
    const kohlrabi = await signUp('kohlrabi');
    await makeSpace(kohlrabi, 'Plot');
    const link = await invite(kohlrabi);
    for (const name of ['knapweed', 'knotgrass']) await join_(await signUp(name), link);
    const box = kohlrabi.locator('.composer textarea');
    const people = kohlrabi.getByRole('listbox', { name: 'Mentions' });
    const chosen = () => kohlrabi.locator('.suggestions [aria-selected="true"]').textContent();
    await kohlrabi.locator('.member', { hasText: 'knotgrass' }).waitFor();

    // In the middle of what is written, and nothing but the letters that were begun goes.
    await box.fill('Ask  about the kettle');
    await box.press('Home');
    for (let step = 0; step < 4; step++) await box.press('ArrowRight');
    await box.pressSequentially('@kn');
    await people.getByRole('option', { name: '@knapweed' }).waitFor();
    await box.press('ArrowDown');
    assert.equal(await chosen(), '@knotgrass');
    await box.press('ArrowDown');
    await box.press('ArrowUp');
    await box.press('Enter');
    assert.equal(await box.inputValue(), 'Ask @knotgrass about the kettle');
    // By any part of a name, and none for what the cursor isn't in.
    await box.fill('@weed');
    await people.getByRole('option', { name: '@knapweed' }).waitFor();
    await box.press('Home');
    await people.waitFor({ state: 'detached' });
    await box.press('End');
    await people.waitFor();
    await box.press('Tab');
    assert.equal(await box.inputValue(), '@knapweed ');
    for (const all of ['everyone', 'everynyan', 'room']) {
      await box.fill(`@${all.slice(0, 5)}`);
      await people.getByRole('option', { name: `@${all}` }).waitFor();
    }

    // Escape closes what is offered, and only then the reply.
    await box.fill('');
    await say(kohlrabi, 'Who waters them?');
    await message(kohlrabi, 'Who waters them?').hover();
    await button(kohlrabi, 'Reply').click();
    await box.pressSequentially('@k');
    await people.waitFor();
    await box.press('Escape');
    await people.waitFor({ state: 'detached' });
    await kohlrabi.locator('.composer .replying').waitFor();
    await box.pressSequentially('n');
    await people.waitFor();
    await box.press('Escape');
    await box.press('Escape');
    await kohlrabi.locator('.composer .replying').waitFor({ state: 'detached' });

    // Emoji: their names come when they are first wanted.
    const fetched = () => kohlrabi.evaluate(() => performance.getEntriesByType('resource').some((one) => one.name.includes('emoji.js')));
    assert.equal(await fetched(), false);
    await box.fill('Good :smiling_f');
    const emoji = kohlrabi.getByRole('listbox', { name: 'Emotes' });
    await emoji.getByRole('option', { name: /smiling face with halo/ }).waitFor();
    await shot(kohlrabi, 'emoji-offers');
    await box.fill('Good :smiling_face_with_ha');
    await eventually(async () => await emoji.getByRole('option').count() === 1, 'only that one');
    await box.press('Enter');
    assert.equal(await box.inputValue(), 'Good 😇 ');
    // A time and a face aren't the names of any.
    await box.fill('At 12:30 :)');
    assert.equal(await emoji.count(), 0);

    // The same under a post.
    await kohlrabi.goto(`${origin}/s/${kohlrabi.url().split('/')[4]}/posts`);
    const post = kohlrabi.locator('.column > .writer textarea');
    await post.fill('With ');
    await post.pressSequentially('@kn');
    await people.waitFor();
    await post.press('ArrowDown');
    await post.press('Enter');
    assert.equal(await post.inputValue(), 'With @knotgrass ');
  },

  // Commands, what someone does, what was said before, code, every emoji, stickers, and swiping to reply.
  async wording() {
    const linden = await signUp('linden');
    await makeSpace(linden, 'Bower');
    const link = await invite(linden);
    const alder = await signUp('alder', phone);
    await joinOnPhone(alder, link);
    const box = linden.locator('.composer textarea');

    // The commands are offered from the first letter, and only those one may use.
    await box.pressSequentially('/');
    const offered = () => linden.getByRole('listbox', { name: 'Commands' }).getByRole('option').evaluateAll((all) => all.map((one) => one.querySelector('b').textContent).join(' '));
    assert.equal(await offered(), '/me /shrug /spoiler /nick /bug /topic /invite /kick /ban /unban /leave');
    await shot(linden, 'commands');
    await box.pressSequentially('m');
    await box.press('Enter');
    await linden.waitForFunction(() => document.querySelector('.composer textarea').value === '/me ');
    await box.pressSequentially('waves at **everyone**');
    await box.press('Enter');
    const doing = alder.locator('.text.doing');
    await doing.waitFor();
    assert.equal(await doing.textContent(), 'linden waves at everyone');
    await alder.locator('.composer textarea').fill('/');
    await eventually(async () => await alder.getByRole('option').count() === 7, 'a member has fewer');
    await alder.locator('.composer textarea').fill('/kick @linden');
    await button(alder, 'Send').click();
    await alder.getByText("You can't use /kick here.").waitFor();
    assert.equal(await alder.locator('.composer textarea').inputValue(), '/kick @linden', 'it stays to be changed');
    await alder.locator('.composer textarea').fill('');
    await say(linden, '/topic All about trees');
    await linden.locator('header .topic', { hasText: 'All about trees' }).waitFor();
    await say(linden, '/shrug who knows');
    await seen(alder, 'who knows ¯\\＿(ツ)＿/¯');
    await say(linden, '//etc/hosts');
    await seen(alder, '/etc/hosts');
    await say(linden, '/spoiler the cat did it');
    await button(alder, 'Show the spoiler').waitFor();
    await say(linden, '/meow');
    await linden.getByText('There is no /meow.').waitFor();
    await box.fill('');
    await say(linden, '/nick Lin');
    await linden.getByText('You are called Lin here now.').waitFor();
    await alder.locator('.line .name', { hasText: 'Lin' }).first().waitFor();

    // What was said before.
    await say(linden, 'Three pears');
    await seen(alder, 'Three pears');
    await wait(200);
    await box.press('ArrowUp');
    await linden.locator('.editor textarea').fill('Four pears');
    await linden.locator('.editor textarea').press('Enter');
    await button(message(linden, 'Four pears'), 'edited').click();
    await linden.locator('.versions li').nth(1).waitFor();
    assert.deepEqual(await linden.locator('.versions .text').allTextContents(), ['Three pears', 'Four pears']);
    await shot(linden, 'versions');
    await linden.keyboard.press('Escape');

    await say(linden, '```rust\nlet naps = 3; // a day\n```');
    await alder.locator('.code-word', { hasText: 'let' }).waitFor();
    assert.equal(await alder.locator('pre', { hasText: 'naps' }).textContent(), 'let naps = 3; // a day');

    // Every emoji, by name.
    await button(linden, 'Emoji').click();
    await linden.getByLabel('Find an emoji').pressSequentially('hedge');
    await eventually(async () => await linden.locator('.emoji-list button').count() === 1, 'one is called that');
    await shot(linden, 'emoji');
    await linden.keyboard.press('Enter');
    await linden.waitForFunction(() => document.querySelector('.composer textarea').value === '🦔');
    await button(linden, 'Emoji').click();
    await linden.getByRole('group', { name: 'Used lately' }).getByRole('button', { name: '🦔' }).waitFor();
    await button(linden, 'Emoji').click();
    await box.fill('');
    // And to react with.
    await message(linden, 'Four pears').hover();
    await button(message(linden, 'Four pears'), 'Add reaction').click();
    await linden.getByLabel('Find an emoji').fill('pear');
    await linden.locator('.emoji-list').getByRole('button', { name: 'pear', exact: true }).click();
    await message(alder, 'Four pears').locator('.reaction', { hasText: '🍐' }).waitFor();

    // A sticker is a message of its own, and leaves what is being written.
    await linden.locator('.channels .title').click();
    await linden.getByRole('tab', { name: 'Emotes' }).click();
    const chooser = linden.waitForEvent('filechooser');
    await button(linden, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'leaf.png', mimeType: 'image/png', buffer: png(128, 128) });
    await linden.getByLabel('Used as').selectOption('sticker');
    await button(linden, 'Add the sticker').click();
    await linden.locator('.things li', { hasText: ':leaf:' }).getByText('Sticker').waitFor();
    await linden.keyboard.press('Escape');
    await box.fill('not yet');
    await button(linden, 'Emoji').click();
    await linden.getByRole('tab', { name: 'Stickers' }).click();
    await shot(linden, 'stickers');
    await button(linden, 'Send leaf').click();
    await alder.locator('.text.sticker .emote img').waitFor();
    assert.equal((await alder.locator('.text.sticker .emote').boundingBox()).width, 160);
    assert.equal(await box.inputValue(), 'not yet');

    // A message swiped to the right on a phone is replied to. Up and down still scrolls.
    const touch = await alder.context().newCDPSession(alder);
    const swipe = async (x, y) => {
      const at = await message(alder, 'Four pears').locator('.text').boundingBox();
      const point = (part) => [{ x: 60 + x * part, y: at.y + 8 + y * part }];
      await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: point(0) });
      for (const part of [0.2, 0.5, 0.8, 1]) await touch.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: point(part) });
      await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    };
    await swipe(40, 0);
    await swipe(20, -90);
    await wait(300);
    assert.equal(await alder.locator('.replying').count(), 0, 'not far enough, or not sideways');
    await swipe(100, 4);
    await alder.locator('.replying', { hasText: 'Four pears' }).waitFor();
    await shot(alder, 'swiped');

    // Someone is asked to come, and says yes.
    const sloe = await signUp('sloe');
    await eventually(() => sql("select count(*) > 0 from key_packages k join devices s on s.session = k.session join accounts a on a.id = s.account where a.name = 'sloe'") === 't', 'sloe can get DMs');
    const bower = new URL(linden.url()).pathname;
    await say(linden, '/invite @sloe');
    await linden.getByText('can accept it under Notifications').waitFor();
    await sloe.getByRole('button', { name: /^Notifications, 1 new/ }).click();
    await sloe.locator('.activity li', { hasText: 'invites you to Bower' }).waitFor();
    await shot(sloe, 'invited');
    await button(sloe, 'Accept').click();
    await sloe.getByPlaceholder('Message #general').waitFor();
    await button(linden, 'Direct messages').click();
    await button(linden, 'New message').click();
    await linden.getByRole('switch', { name: 'sloe' }).click();
    await button(linden, 'Write to them').click();
    await linden.getByPlaceholder('Message sloe').waitFor();
    await say(linden, 'Hello sloe');
    await button(sloe, 'Direct messages, 1 unread').click();
    await sloe.locator('.channel.dm button', { hasText: 'linden' }).click();
    await seen(sloe, 'Hello sloe');
    // In a DM the server doesn't know what was said before, but this device does.
    await say(linden, 'A secret pear');
    await seen(sloe, 'A secret pear');
    await wait(200);
    await linden.locator('.composer textarea').press('ArrowUp');
    await linden.locator('.editor textarea').fill('A secret plum');
    await linden.locator('.editor textarea').press('Enter');
    await button(message(sloe, 'A secret plum'), 'edited').click();
    await sloe.locator('.versions li', { hasText: 'A secret pear' }).waitFor();
    assert.equal(sql("select count(*) from message_versions where text like '%secret%'"), '0');
    await sloe.keyboard.press('Escape');

    await linden.goto(origin + bower);
    await linden.getByPlaceholder('Message #general').waitFor();
    await say(linden, '/kick @alder for now');
    await linden.getByText('alder is removed.').waitFor();
    await eventually(() => sql("select count(*) from members m join accounts a on a.id = m.account where a.name = 'alder'") === '0', 'gone');
  },

  // News that is shown once, a channel that asks first, and things put in order by dragging.
  async news() {
    const [hazel, rowan] = await Promise.all(['hazel', 'rowan'].map((name) => signUp(name)));
    await makeSpace(hazel, 'Orchard');
    await join_(rowan, await invite(hazel));
    await rowan.getByPlaceholder('Message #general').waitFor();
    assert.equal(await rowan.locator('.channels').getByRole('button', { name: 'News' }).count(), 0, 'there is none');

    await button(hazel.locator('.channels'), 'News').click();
    await hazel.getByText('No news yet.').waitFor();
    await button(hazel, 'Write').click();
    await hazel.getByRole('textbox', { name: 'News' }).fill('The **apples** are ripe');
    await button(hazel, 'Save').click();
    await hazel.locator('.news .text b', { hasText: 'apples' }).waitFor();
    await shot(hazel, 'news');

    // Opening the Space shows it, and then the channel as ever.
    const fresh = rowan.locator('.channels').getByRole('button', { name: 'News, not seen yet' });
    await fresh.waitFor();
    await button(rowan, 'Home').click();
    await button(rowan.locator('.rail'), 'Orchard').click();
    await rowan.locator('.news .text b', { hasText: 'apples' }).waitFor();
    assert.ok(rowan.url().endsWith('/news'));
    await fresh.waitFor({ state: 'detached' });
    await button(rowan, 'Continue to #general').click();
    await rowan.getByPlaceholder('Message #general').waitFor();
    await eventually(() => sql("select p.news = s.news from posts_seen p join spaces s on s.id = p.space join accounts a on a.id = p.account where a.name = 'rowan'") === 't', 'the server knows');
    await button(rowan, 'Home').click();
    await button(rowan.locator('.rail'), 'Orchard').click();
    await rowan.getByPlaceholder('Message #general').waitFor();

    // A small change is shown to nobody again.
    const change = async (text, again) => {
      await button(hazel, 'Edit').click();
      await hazel.getByRole('textbox', { name: 'News' }).fill(text);
      if (!again) await hazel.getByRole('switch', { name: 'Show it to everyone again' }).click();
      await button(hazel, 'Save').click();
      await hazel.locator('.news .text', { hasText: text }).waitFor();
    };
    await change('The apples are ripe!', false);
    await wait(500);
    assert.equal(await fresh.count(), 0);
    await change('The pears are ripe', true);
    await fresh.waitFor();

    // A channel that is marked asks first, once on each device.
    for (const name of ['cellar', 'attic']) {
      await button(hazel, 'New channel').click();
      await field(hazel, 'Name').fill(name);
      await button(hazel, 'Make it').click();
      await hazel.getByPlaceholder(`Message #${name}`).waitFor();
    }
    await hazel.getByRole('button', { name: 'Settings of cellar' }).click();
    await hazel.getByRole('dialog').getByRole('switch', { name: 'NSFW' }).click();
    await hazel.getByRole('dialog').getByRole('switch', { name: 'No players' }).click();
    await button(hazel.getByRole('dialog'), 'Save').click();
    await hazel.getByText('Saved.').waitFor();
    await hazel.keyboard.press('Escape');
    await hazel.locator('.channels .channel', { hasText: 'cellar' }).getByText('NSFW').waitFor();
    assert.equal(sql("select nsfw and no_players from channels where name = 'cellar'"), 't');
    const cellar = rowan.locator('.channels .channel', { hasText: 'cellar' }).getByRole('button').first();
    await cellar.click();
    await rowan.getByText('Do not open this at work').waitFor();
    assert.equal(await rowan.getByPlaceholder('Message #cellar').count(), 0);
    await shot(rowan, 'news-door');
    await button(rowan, 'Go back').click();
    await rowan.getByPlaceholder('Message #general').waitFor();
    await cellar.click();
    await button(rowan, "I'm 18 or older, continue").click();
    await rowan.getByPlaceholder('Message #cellar').waitFor();
    // The browser puts its copy away a moment later.
    await wait(1500);
    await rowan.reload();
    await rowan.getByPlaceholder('Message #cellar').waitFor();

    // Dragged to other places, which everyone sees.
    const channels = (page) => page.locator('.channels [data-drag="channel"], .channels .category').evaluateAll((all) => all.map((one) => one.querySelector('span').textContent));
    const order = (page, wanted, why) => eventually(async () => (await channels(page)).join() === wanted.join(), why, async () => channels(page));
    const named = (page, name) => page.locator('[data-drag]').filter({ has: page.getByText(name, { exact: true }) });
    const drag = async (page, one, to, low) => {
      const [from, there] = [await one.boundingBox(), await to.boundingBox()];
      await page.mouse.move(from.x + 30, from.y + from.height / 2);
      await page.mouse.down();
      await page.mouse.move(from.x + 40, from.y + from.height / 2 + 8, { steps: 2 });
      await page.mouse.move(there.x + 30, there.y + there.height * (low ? 0.8 : 0.2), { steps: 4 });
      await shot(page, 'news-drag');
      await page.mouse.up();
    };
    await order(hazel, ['general', 'cellar', 'attic'], 'as they were made');
    await drag(hazel, named(hazel, 'attic'), named(hazel, 'general'), false);
    await order(hazel, ['attic', 'general', 'cellar'], 'the last goes first');
    await hazel.getByPlaceholder('Message #attic').waitFor();
    await drag(hazel, named(hazel, 'attic'), named(hazel, 'general'), true);
    await order(hazel, ['general', 'attic', 'cellar'], 'and after the next');
    await button(hazel, 'New channel').click();
    await field(hazel, 'Name').fill('Upstairs');
    await field(hazel, 'Kind').selectOption({ label: 'Category: a heading that channels go under' });
    await button(hazel, 'Make it').click();
    await named(hazel, 'Upstairs').waitFor();
    await drag(hazel, named(hazel, 'attic'), named(hazel, 'Upstairs'), true);
    await order(hazel, ['general', 'cellar', 'Upstairs', 'attic'], 'into a category');
    await eventually(() => sql("select p.name from channels c join channels p on p.id = c.parent where c.name = 'attic'") === 'Upstairs', 'it is in there');
    // With the keys too.
    await named(hazel, 'cellar').getByRole('button').first().focus();
    await hazel.keyboard.press('Alt+ArrowUp');
    await order(hazel, ['cellar', 'general', 'Upstairs', 'attic'], 'one up');

    // One's own order of Spaces, on all of one's devices.
    await makeSpace(hazel, 'Barn');
    const spaces = () => hazel.locator('.rail [data-drag="space"]').evaluateAll((all) => all.map((one) => one.title).join());
    assert.equal(await spaces(), 'Barn,Orchard');
    await drag(hazel, hazel.locator('.rail [title="Orchard"]'), hazel.locator('.rail [title="Barn"]'), false);
    await eventually(async () => await spaces() === 'Orchard,Barn', 'their order');
    await hazel.locator('.channels .title', { hasText: 'Barn' }).waitFor();
    await eventually(() => sql("select cardinality(o.spaces) from space_order o join accounts a on a.id = o.account where a.name = 'hazel'") === '2', 'kept');
    await hazel.reload();
    await hazel.locator('.rail [title="Barn"]').waitFor();
    assert.equal(await spaces(), 'Orchard,Barn');
  },

  // The calendar of a Space, and messages that come back.
  async calendar() {
    const [cowslip, bryony] = await Promise.all(['cowslip', 'bryony'].map((name) => signUp(name)));
    await makeSpace(cowslip, 'Cinema');
    await join_(bryony, await invite(cowslip));
    await bryony.getByPlaceholder('Message #general').waitFor();
    await button(cowslip, 'New channel').first().click();
    await field(cowslip, 'Name').fill('sofa');
    await button(cowslip, 'Make it').click();
    await cowslip.locator('.channels .channel', { hasText: 'sofa' }).waitFor();

    // Planned for tomorrow evening, wherever this runs.
    const local = (at) => { const there = new Date(at - new Date(at).getTimezoneOffset() * 60_000); return there.toISOString().slice(0, 16); };
    const tomorrow = new Date(); tomorrow.setDate(tomorrow.getDate() + 1); tomorrow.setHours(20, 0, 0, 0);
    await button(cowslip, 'Events').click();
    await cowslip.getByText('Nothing is planned yet.').waitFor();
    await button(cowslip, 'New event').click();
    await field(cowslip, 'Title').fill('Film night');
    await field(cowslip, 'Starts').fill(local(tomorrow.getTime()));
    await field(cowslip, 'Ends (optional)').fill(local(tomorrow.getTime() - 60_000));
    await button(cowslip, 'Create event').click();
    await cowslip.getByText('The end has to be after the start.').waitFor();
    await field(cowslip, 'Ends (optional)').fill(local(tomorrow.getTime() + 7_200_000));
    await field(cowslip, 'Where').selectOption({ label: '#sofa' });
    await field(cowslip, 'Announce in a channel (optional)').selectOption({ label: '#general' });
    await shot(cowslip, 'calendar-new');
    await button(cowslip, 'Create event').click();
    const event = (page) => page.getByRole('article', { name: 'Film night' });
    await event(cowslip).getByText('Tomorrow at 20:00 to 22:00').waitFor();

    // Told of in the channel, as it is now.
    await event(bryony).waitFor();
    await event(bryony).getByRole('button', { name: 'Going' }).click();
    await event(cowslip).getByText('1 going').waitFor();
    await event(cowslip).getByRole('button', { name: 'Interested', exact: true }).click();
    await event(bryony).getByText('1 going · 1 interested').click();
    await bryony.getByRole('dialog').getByText('cowslip').waitFor();
    await bryony.keyboard.press('Escape');
    await shot(bryony, 'calendar-told');
    await button(event(cowslip), 'Edit').click();
    await field(cowslip, 'What is it about? (optional)').fill('Bring a cushion');
    await button(cowslip, 'Save').click();
    await event(bryony).getByText('Bring a cushion').waitFor();
    assert.equal(await event(bryony).getByRole('button', { name: 'Edit' }).count(), 0, 'only who may changes it');

    await button(event(bryony), 'Show the calendar').click();
    const saving = bryony.waitForEvent('download');
    await button(bryony, 'Export').click();
    const file = readFileSync(await (await saving).path(), 'utf8');
    assert.match(file, /^BEGIN:VCALENDAR\r\n[^]*SUMMARY:Film night\r\n[^]*LOCATION:#sofa in Cinema\r\n[^]*END:VCALENDAR\r\n$/);
    await button(bryony, 'Month').click();
    if (tomorrow.getMonth() !== new Date().getMonth()) await button(bryony, 'Next month').click();
    await bryony.locator('.day-box:not([data-other])', { hasText: 'Film night' }).click();
    await event(bryony).waitFor();
    await shot(bryony, 'calendar-month');

    // It begins: who goes is told wherever they are, and one press takes them there.
    await bryony.goto(origin + '/activity');
    await button(event(cowslip), 'Edit').click();
    await field(cowslip, 'Starts').fill(local(Date.now() - 60_000));
    await field(cowslip, 'Ends (optional)').fill(local(Date.now() + 7_200_000));
    await button(cowslip, 'Save').click();
    await event(cowslip).getByText('On now').waitFor({ timeout: 20_000 });
    await bryony.locator('.due .card', { hasText: 'It begins now' }).waitFor({ timeout: 30_000 });
    await bryony.getByText('Loading…').waitFor({ state: 'detached' });
    await wait(400);
    await shot(bryony, 'calendar-due');
    await button(bryony.locator('.due'), 'Dismiss').click();
    await bryony.reload();
    await bryony.locator('.shell').waitFor();
    await button(cowslip, 'Cancel event').click();
    await cowslip.getByRole('dialog').getByRole('button', { name: 'Cancel event' }).click();
    await cowslip.getByText('Nothing is planned yet.').waitFor();

    // A message that comes back.
    await bryony.goto(origin + new URL(cowslip.url()).pathname.replace(/events$/, ''));
    await bryony.getByPlaceholder('Message #general').waitFor();
    await bryony.getByText('New event: Film night').waitFor();
    await button(cowslip.locator('.channels'), 'general').click();
    await say(cowslip, 'Water the plants');
    await seen(bryony, 'Water the plants');
    await message(bryony, 'Water the plants').hover();
    await message(bryony, 'Water the plants').getByRole('button', { name: 'Remind me' }).click();
    await button(bryony, 'In 1 hour').click();
    await you(bryony, 'Reminders');
    await bryony.getByRole('dialog').getByText('Water the plants').waitFor();
    await shot(bryony, 'reminders');
    await bryony.keyboard.press('Escape');
    await eventually(() => sql('select count(*) from reminders') === '1', 'the server knows');
    assert.equal(await bryony.locator('.due').count(), 0, 'not yet');
    // Timers from before it can't be stopped any more, which the page then complains about.
    meant.add('bryony');
    await bryony.clock.install();
    await bryony.clock.fastForward(3_700_000);
    await bryony.locator('.due .card', { hasText: 'Water the plants' }).waitFor({ timeout: 20_000 });
    await button(bryony.locator('.due'), 'Open').click();
    await bryony.locator('.row.found', { hasText: 'Water the plants' }).waitFor();
    await eventually(() => sql('select count(*) from reminders') === '0', 'done with');
  },

  // Liking comments, and who liked what.
  async likes() {
    const ivy = await signUp('hedera');
    await ivy.goto(`${origin}/everyone`);
    await write(ivy, 'Who likes ivy?', 'Everyone');
    await post(ivy, 'Who likes ivy?').waitFor();
    await post(ivy, 'Who likes ivy?').getByRole('link', { name: 'Comments' }).click();
    await ivy.getByPlaceholder('Write a comment').fill('I do');
    await button(ivy, 'Send').click();
    await ivy.locator('.comment:not(.unsent)', { hasText: 'I do' }).waitFor();
    const oak = await signUp('quercus');
    await oak.goto(ivy.url());
    const heart = (page) => page.locator('.comment').getByRole('button', { name: /^Like the comment of hedera/ });
    await heart(oak).click();
    await oak.locator('.comment .like[data-on]', { hasText: '1' }).waitFor();
    await post(oak, 'Who likes ivy?').getByRole('button', { name: /^Like/ }).first().click();
    await button(oak, 'Liked by 1 person').waitFor();
    await ivy.reload();
    await ivy.locator('.comment .like:not([data-on])', { hasText: '1' }).waitFor();
    await ivy.locator('.comment').getByRole('button', { name: 'Comment', exact: true }).click();
    await button(ivy, 'See who likes it').click();
    const window = ivy.locator('.dialog', { hasText: 'Liked by' });
    await window.getByText('quercus').first().waitFor();
    await shot(ivy, 'likes-window');
    await window.getByRole('button', { name: 'Follow', exact: true }).click();
    await window.getByRole('button', { name: 'Following', exact: true }).waitFor();
    await ivy.keyboard.press('Escape');
    await shot(ivy, 'likes-post');
    await ivy.goto(`${origin}/activity`);
    await ivy.getByText('liked your comment').waitFor();
    await heart(oak).click();
    await oak.locator('.comment .like:not([data-on])').waitFor();
  },

  // Hashtags, looking for posts, and the one on top of a profile.
  async found() {
    const fern = await signUp('maidenhair');
    await fern.goto(`${origin}/everyone`);
    await write(fern, 'A walk in the #Woods, see #fungi', 'Everyone');
    await write(fern, 'Found three chanterelles in the #woods', 'Everyone');
    await write(fern, 'Issue #1 in C# is no tag', 'Everyone');
    await post(fern, 'Issue #1').waitFor();
    assert.equal(await post(fern, 'Issue #1').locator('.hashtag').count(), 0);
    const moss = await signUp('sphagnum');
    await moss.goto(`${origin}/everyone`);
    await moss.locator('.trending .hashtag', { hasText: '#woods' }).waitFor();
    await shot(moss, 'found-trending');
    // The posts of other stories may have pushed it off the first page there.
    await moss.goto(`${origin}/u/maidenhair`);
    await post(moss, 'see #fungi').locator('.hashtag', { hasText: '#Woods' }).click();
    await moss.getByText('Posts with #woods').waitFor();
    assert.equal(new URL(moss.url()).pathname, '/search/%23woods');
    await post(moss, 'chanterelles').waitFor();
    assert.equal(await moss.locator('article.post').count(), 2);
    await shot(moss, 'found-tag');
    await moss.getByRole('searchbox', { name: 'Search posts' }).fill('chanter maidenhair');
    await moss.getByRole('searchbox', { name: 'Search posts' }).press('Enter');
    await eventually(async () => await moss.locator('article.post').count() === 1, 'the one that has both');
    await moss.reload();
    await post(moss, 'chanterelles').waitFor();
    await moss.getByRole('searchbox', { name: 'Search posts' }).fill('zzyzx');
    await moss.getByRole('searchbox', { name: 'Search posts' }).press('Enter');
    await moss.getByText('No posts you can see have that.').waitFor();

    // A repost is found by the words of what it quotes.
    await moss.goto(`${origin}/u/maidenhair`);
    await post(moss, 'chanterelles').getByRole('button', { name: 'Repost' }).click();
    await button(moss, 'Repost with your words').click();
    const quoting = moss.getByRole('dialog', { name: 'Repost with your words' });
    await quoting.locator('textarea').fill('Dinner is saved');
    await quoting.getByRole('button', { name: /^(Post|Repost)$/ }).click();
    await quoting.waitFor({ state: 'detached' });
    await eventually(() => sql("select count(*) from posts where text = 'Dinner is saved'") === '1', 'reposted');
    await fern.goto(`${origin}/search/dinner%20chanterelles`);
    await post(fern, 'Dinner is saved').waitFor();
    assert.equal(await fern.locator('article.post').count(), 1);
    await shot(fern, 'found-quote');
    await fern.goto(`${origin}/u/maidenhair`);

    await post(fern, 'A walk in').getByRole('button', { name: 'More' }).click();
    await button(fern, 'Pin to your profile').click();
    await fern.getByText("It's on top of your profile now.").waitFor();
    await moss.goto(`${origin}/u/maidenhair`);
    await moss.locator('.pinned-post').waitFor();
    await post(moss, 'Issue #1').waitFor();
    assert.deepEqual((await moss.locator('article.post .text').allTextContents()).map((text) => text.slice(0, 6)), ['A walk', 'Issue ', 'Found '], 'on top, and only there');
    await shot(moss, 'found-pinned');
    await fern.goto(`${origin}/u/maidenhair`);
    await post(fern, 'A walk in').getByRole('button', { name: 'More' }).click();
    await button(fern, 'Take off the top of your profile').click();
    await fern.locator('.pinned-post').waitFor({ state: 'detached' });
  },

  // A program that writes into a channel.
  async webhooks() {
    const fig = await signUp('tormentil');
    await makeSpace(fig, 'Workshop');
    const sage = await signUp('brooklime');
    await join_(sage, await invite(fig));
    await button(fig, 'Settings of general').click();
    await fig.getByRole('tab', { name: 'Webhooks' }).click();
    await field(fig, "A new webhook's name").fill('Builds');
    const chooser = fig.waitForEvent('filechooser');
    await button(fig, 'Choose a picture (optional)').click();
    await (await chooser).setFiles({ name: 'crane.png', mimeType: 'image/png', buffer: png(64, 64) });
    await fig.getByText('crane.png', { exact: true }).waitFor();
    await button(fig, 'Make the webhook').click();
    const address = await fig.locator('.made-hook .address').textContent();
    await fig.locator('.hook', { hasText: 'made by tormentil' }).waitFor();
    await shot(fig, 'webhooks-made');
    const post = (body, to = address) => fetch(to, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    assert(address.startsWith(origin), address);
    assert.equal((await post({ content: 'x' }, `${address}0`)).status, 404);
    assert.equal((await post({ content: 'Build **42** passed' })).status, 204);
    assert.equal((await post({ content: 'Build 43 passed' })).status, 204);
    assert.equal((await post({ text: 'A new star', username: 'brooklime' })).status, 204);
    // It says what wrote it, also when that calls itself what somebody here is called.
    const star = sage.locator('.line', { hasText: 'A new star' });
    await star.locator('.app-tag').waitFor();
    assert.equal(await sage.locator('.line .app-tag').count(), 2, 'those of one name are together');
    await star.hover();
    assert.equal(await star.getByRole('button', { name: /^(Edit|Delete|Report)$/ }).count(), 0);
    await shot(sage, 'webhooks-said');
    await sage.reload();
    await star.locator('.app-tag').waitFor();
    await button(fig, 'Delete Builds').click();
    await button(fig, 'Delete the webhook').click();
    await eventually(async () => (await post({ content: 'x' })).status === 404, 'its address is dead');
  },

  // Voice messages, and sending messages on: between channels, into a DM and out of one.
  async spoken() {
    const on = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--mute-audio'] });
    try {
      const [kiki, lumi] = await Promise.all(['kiki', 'lumi'].map((name) => signUp(name, { on, permissions: ['microphone', 'clipboard-read', 'clipboard-write'] })));
      await makeSpace(kiki, 'The Radio');
      await join_(lumi, await invite(kiki));
      const speakUp = async (page) => {
        await button(page, 'Record a voice message').click();
        await page.locator('.recorder b', { hasText: '0:01' }).waitFor();
      };
      // Thrown away, nothing is sent.
      await speakUp(kiki);
      await button(kiki, 'Throw the recording away').click();
      await speakUp(kiki);
      await shot(kiki, 'spoken-recording');
      await button(kiki, 'Send the recording').click();
      const heard = lumi.locator('.line .spoken');
      await heard.waitFor();
      assert.equal(await heard.count(), 1);
      assert.match(await heard.locator('small').textContent(), /^0:0[1-4]$/);
      assert(new Set(await heard.locator('.wave i').evaluateAll((all) => all.map((bar) => bar.style.height))).size > 1, 'the wave shows how loud it is');
      assert.equal(sql("select count(*) from messages m join accounts a on m.by = '@' || a.name || ':localhost' where a.name = 'kiki' and files is not null"), '1');
      await button(heard, 'Play the voice message').click();
      await heard.locator('.wave i[data-on]').first().waitFor();
      await button(heard, 'Play the voice message').waitFor();
      // From its middle, though a recording doesn't know how long it is.
      await heard.locator('.wave i').nth(30).click();
      await eventually(async () => (await heard.locator('.wave i[data-on]').count()) >= 24, 'it is at its middle');
      await shot(lumi, 'spoken-played');

      // On to a DM, where everything is encrypted, and back out of it.
      await lumi.locator('.members, .chat').first().waitFor();
      await lumi.goto(`${origin}/dms`);
      await button(lumi, 'Write to someone').click();
      await lumi.getByRole('searchbox', { name: 'Find someone' }).fill('kiki');
      await lumi.locator('.found-person', { hasText: 'kiki' }).click();
      await button(lumi, 'Write to them').click();
      await lumi.getByPlaceholder('Message kiki').waitFor();
      await lumi.locator('.rail').getByRole('button', { name: /The Radio/ }).click();
      await lumi.locator('.line .row').filter({ has: lumi.locator('.spoken') }).hover();
      await button(lumi, 'Forward').click();
      const window = lumi.getByRole('dialog', { name: 'Forward to' });
      await window.getByRole('searchbox').fill('kik');
      await shot(lumi, 'spoken-forward');
      await button(window, 'Forward to kiki').click();
      await window.getByText('Sent', { exact: true }).waitFor();
      await shot(lumi, 'spoken-forward');
      await lumi.keyboard.press('Escape');
      await kiki.goto(`${origin}/dms`);
      await kiki.locator('.channel.dm button', { hasText: 'lumi' }).click();
      const secret = kiki.locator('.line .spoken');
      await secret.waitFor();
      await button(secret, 'Play the voice message').click();
      await secret.locator('.wave i[data-on]').first().waitFor();
      assert.equal(sql("select count(distinct mm.hash) from message_media mm join messages m on m.id = mm.message join accounts a on m.by like '@' || a.name || ':%' where a.name in ('kiki', 'lumi')"), '2', 'the one in the DM is encrypted anew');
      await kiki.locator('.line .row').filter({ has: kiki.locator('.spoken') }).hover();
      await button(kiki, 'Forward').click();
      await kiki.getByRole('button', { name: 'Forward to #general' }).click();
      await kiki.getByRole('dialog').getByText('Sent', { exact: true }).waitFor();
      await kiki.keyboard.press('Escape');
      await kiki.locator('.rail').getByRole('button', { name: /The Radio/ }).click();
      await eventually(async () => (await kiki.locator('.line .spoken').count()) === 2, 'it is in the channel again');
      await button(kiki.locator('.line .spoken').last(), 'Play the voice message').click();
      await kiki.locator('.line .spoken').last().locator('.wave i[data-on]').first().waitFor();
      // Words, within the Space.
      await say(kiki, 'Tune in at eight');
      await seen(kiki, 'Tune in at eight');
      await message(kiki, 'Tune in at eight').hover();
      await button(kiki, 'Forward').click();
      await kiki.getByRole('button', { name: 'Forward to #general' }).click();
      await kiki.keyboard.press('Escape');
      await eventually(async () => (await message(kiki, 'Tune in at eight').count()) === 2, 'the words went on');
    } finally {
      await on.close();
    }
  },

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
    // Signing out leaves nothing behind, also with another tab open.
    const third = await context.newPage();
    listen('olive, tab 3', third);
    await third.goto(second.url());
    await seen(third, 'Now I save');
    await you(second, 'Settings');
    await button(second, 'Sign out').click();
    await field(second, 'Password').waitFor({ timeout: 15000 });
    await wait(1500);
    const left = () => second.evaluate(() => new Promise((done) => {
      const open = indexedDB.open('purrlor');
      open.onsuccess = () => (open.result.transaction('pieces').objectStore('pieces').getAll().onsuccess = (event) => done(event.target.result.reduce((all, piece) => all + (typeof piece === 'number' ? '' : new TextDecoder('latin1').decode(piece.buffer ?? piece)), '')));
    }));
    assert.equal(/From the|Now I save|olive/.test(await left()), false, 'nothing is left of them');
    await field(third, 'Password').waitFor();
    await third.close();
    await wait(500);
    assert.equal(/From the|Now I save|olive/.test(await left()), false, 'nor once the other tab is closed');
  },

  /** Roles, a private channel, invites, a timeout and a ban. */
  async space() {
    const basil = await signUp('basil');
    await makeSpace(basil, 'Pantry');
    // A link to a Space so new that this device's saved copy doesn't have it goes there, and not to another one.
    await makeSpace(basil, 'Kitchen');
    await basil.locator('.channels .title', { hasText: 'Kitchen' }).waitFor();
    const kitchen = new URL(basil.url()).pathname;
    await basil.goto(origin + kitchen.split('/').slice(0, 3).join('/') + '/posts');
    await basil.getByText('Posts in Kitchen').waitFor();
    await wait(500);
    assert.ok(basil.url().endsWith('/posts'), 'it stays there');
    await basil.goto(origin + kitchen);
    await basil.getByPlaceholder('Message #general').waitFor();
    // To one they aren't in, there is nowhere to go, and it doesn't load for ever.
    await basil.goto(`${origin}/s/${randomUUID()}`);
    await basil.getByPlaceholder('Message #general').waitFor();
    await basil.goto(origin + kitchen);
    await basil.locator('.channels .title', { hasText: 'Kitchen' }).waitFor();
    const link = await invite(basil);
    const clove = await signUp('clove');
    await join_(clove, link);

    // A channel's own picture, for everyone in there.
    const sign = (page) => page.locator('.channel', { hasText: 'general' }).locator('.channel-picture img');
    await basil.locator('.channel', { hasText: 'general' }).hover();
    await button(basil, 'Settings of general').click();
    const chooser = basil.waitForEvent('filechooser');
    await button(basil, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'pan.png', mimeType: 'image/png', buffer: png(64, 64) });
    await basil.locator('.crop canvas').waitFor();
    await button(basil, 'Use this part').click();
    await sign(clove).waitFor();
    await clove.waitForFunction(() => document.querySelector('.channel-picture img')?.naturalWidth > 0);
    await shot(clove, 'channel-picture');
    await button(basil, 'Remove it').click();
    await sign(clove).waitFor({ state: 'detached' });
    await basil.keyboard.press('Escape');
    await basil.locator('.dialog').waitFor({ state: 'detached' });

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
    // Kicked, one can come back. Banned, one can't.
    await button(basil, 'Kick').click();
    await clove.getByText('Welcome to Purrlor').waitFor();
    await basil.locator('.member', { hasText: 'clove' }).waitFor({ state: 'detached' });
    await join_(clove, link);
    await clove.getByPlaceholder('Message #general').waitFor();
    await basil.locator('.member', { hasText: 'clove' }).click();
    await field(basil, 'Reason, for the audit log').fill('burnt the soup');
    await button(basil, 'Ban').click();
    await clove.getByText('Welcome to Purrlor').waitFor();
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
      await you(page, 'Settings');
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
    // Still the same one when the window was closed meanwhile, and so are the codes.
    await page.keyboard.press('Escape');
    await settings();
    assert.equal(await page.locator('form code').textContent(), secret);
    await field(page, 'Code').fill(totp(secret));
    await button(page, 'Turn it on').click();
    await page.locator('.codes li').first().waitFor();
    const codes = await page.locator('.codes li').allTextContents();
    assert.equal(codes.length, 10);
    await page.keyboard.press('Escape');
    await settings();
    assert.deepEqual(await page.locator('.codes li').allTextContents(), codes);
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
    // It worked once. The next one works too.
    await settings();
    await leave();
    await enter();
    await button(page, 'Use a recovery code').click();
    await field(page, 'Recovery code').fill(codes[0]);
    await button(page, 'Continue').click();
    await page.getByText("That code isn't right.").waitFor();
    assert.equal(await page.locator('.shell').count(), 0);
    await field(page, 'Recovery code').fill(codes[1]);
    await button(page, 'Continue').click();
    await page.locator('.shell').waitFor();
    await seenIt();

    await settings();
    await button(page, 'Add a passkey').click();
    await page.locator('.things li').waitFor();
    await page.getByText('8 left').waitFor();
    await shot(page, 'security');
    await page.getByRole('tab', { name: 'Devices' }).click();
    await page.getByText('This device').waitFor();
    await page.getByRole('button', { name: /^Rename / }).click();
    await page.getByLabel('Name of this device').fill('The kitchen one');
    await page.keyboard.press('Enter');
    await page.locator('.things b', { hasText: 'The kitchen one' }).waitFor();
    await page.getByText(/^Chrom.*This device/).waitFor();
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
      // The newest few are drawn first, and there is nothing to scroll yet.
      await reader.waitForFunction(() => { const list = document.querySelector('.scroller'); return list.scrollHeight > list.clientHeight + 200; });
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

    // On a slow network someone is at the very top before older messages come. They stay with what they were reading.
    const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, storageState: await page.context().storageState() });
    await context.routeWebSocket(/\/live/, (socket) => {
      const server = socket.connectToServer();
      server.onMessage((frame) => setTimeout(() => socket.send(frame), 1500));
    });
    const reader = await context.newPage();
    listen('nutmeg, far away', reader);
    await reader.goto(`${origin}/s/${space}/${channel}`);
    await seen(reader, 'Message 1200.');
    const [was, is] = await reader.evaluate(async () => {
      const list = document.querySelector('.scroller');
      const frame = () => new Promise((done) => requestAnimationFrame(done));
      const first = () => list.querySelector('.line .text');
      // All that is here already comes at once. Then there is a wait.
      for (let held = null, since = performance.now(); performance.now() - since < 500; ) {
        list.scrollTop = 0;
        await frame();
        if (held !== first() || list.scrollTop > 0) [held, since] = [first(), performance.now()];
      }
      const row = first();
      const at = row.getBoundingClientRect().top;
      const end = performance.now() + 20000;
      while (first() === row && performance.now() < end) await frame();
      return [at, first() === row ? 'nothing came' : row.getBoundingClientRect().top];
    });
    assert(Math.abs(was - is) < 40, `at the top: from ${was} to ${is}`);
    await context.close();

    // Their own first page knows nothing of what was seeded behind its back.
    const other = await browser.newContext({ storageState: await page.context().storageState() });
    other.setDefaultTimeout(PATIENCE);
    const author = await other.newPage();
    listen('nutmeg, writing', author);
    await author.goto(`${origin}/s/${space}/${channel}`);
    await seen(author, 'Message 1200.');
    await standStill(author);
    await other.close();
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
    // A fourth one, who shares nothing with them but the server, reads what is written from now on.
    const fennel = await signUp('fennel');
    await button(mochi, 'Who is in this').click();
    await button(mochi, 'Add people').click();
    await field(mochi, 'Find someone').fill('fenn');
    await mochi.locator('.found-person', { hasText: '@fennel' }).click();
    await mochi.getByText('To: fennel').waitFor();
    await button(mochi, 'Add them').click();
    await mochi.getByPlaceholder(/fennel/).waitFor();
    await say(mochi, 'Now we are four');
    await button(fennel, 'Direct messages, 1 unread').click();
    await fennel.locator('.channel.dm button').first().click();
    await seen(fennel, 'Now we are four');
    await say(fennel, 'Hello, I am new');
    await Promise.all([mochi, tofu].map((page) => seen(page, 'Hello, I am new')));
    await tab.locator('.channel.dm button', { hasText: 'fennel' }).click();
    await seen(tab, 'Hello, I am new');
    await seen(tab, 'All three of us');
    await fennel.reload();
    await seen(fennel, 'Hello, I am new');
    assert.equal(await fennel.getByText(/All three of us|So it is/).count(), 0, 'nothing from before they came');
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

    // What is reported from here goes to the server's admins with what it said, which nobody there can check.
    const letters = mochi.waitForEvent('filechooser');
    await button(mochi, 'Attach files').click();
    await (await letters).setFiles([{ name: 'threat.txt', mimeType: 'text/plain', buffer: letter }]);
    await mochi.waitForFunction(() => !document.querySelector('.chosen progress'));
    await mochi.getByPlaceholder('Message Night watch').press('Enter');
    await tab.getByText('threat.txt').first().hover();
    await tab.getByRole('toolbar', { name: 'This message' }).getByRole('button', { name: 'Report' }).click();
    const report = tab.getByRole('dialog', { name: 'Report' });
    await report.getByText("The server can't read your DMs").waitFor();
    await report.getByRole('button', { name: 'Send report' }).click();
    await tab.getByText('Reported. Thank you.').waitFor();
    sql("update accounts set admin = true where name = 'laurel'");
    await tab.goto(`${origin}/reports`);
    const reports = tab.getByRole('list', { name: 'Reports' });
    await reports.getByText('threat.txt').waitFor();
    await reports.getByText("The server can't read DMs").waitFor();
    await shot(tab, 'dm-reported');
  },

  /** In a DM too: threads, polls and pictures that are covered. Each of the two then reads it all on a second device. */
  async whispers() {
    const mochi = await signUp('vervain');
    await makeSpace(mochi, 'Vale');
    const link = await invite(mochi);
    const luna = await signUp('verbena');
    await join_(luna, link);
    await luna.getByPlaceholder('Message #general').waitFor();

    // In a channel one picture of two is covered, and nothing of it is fetched.
    const pictures = [{ name: 'ending.png', mimeType: 'image/png', buffer: png(120, 80) }, { name: 'plain.png', mimeType: 'image/png', buffer: png(90, 60) }];
    const attach = async (page) => {
      await choose(page, 'Attach files', [...pictures, { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('Buy tuna.') }]);
      await page.waitForFunction(() => document.querySelectorAll('.chosen li').length === 3 && !document.querySelector('.chosen progress'));
      const mark = button(page, 'Mark ending.png as spoiler');
      await mark.click();
      await page.locator('.chosen button[aria-pressed="true"]').waitFor();
      assert.equal(await button(page, 'Mark notes.txt as spoiler').count(), 0, 'there is nothing to see in it');
    };
    const isCovered = async (page, text) => {
      const row = message(page, text);
      await row.locator('.files img').waitFor();
      await page.waitForFunction(() => [...document.querySelectorAll('.files img')].at(-1).naturalWidth === 90);
      assert.deepEqual([await row.locator('.files img').count(), await row.getByText('notes.txt').count()], [1, 1]);
      return row.getByRole('button', { name: 'Spoiler Show' });
    };
    await attach(mochi);
    await shot(mochi, 'spoiler-chosen');
    await say(mochi, 'The film');
    const plate = await isCovered(luna, 'The film');
    await shot(luna, 'spoiler-covered');
    await plate.click();
    await button(luna, 'Look at ending.png').locator('img').waitFor();
    await isCovered(mochi, 'The film');
    assert.equal(sql("select count(*) from messages where position('spoiler'::bytea in files) > 0"), '1');

    await luna.locator('.member', { hasText: 'vervain' }).click();
    await button(luna, 'Write to vervain').click();
    await luna.getByPlaceholder('Message vervain').waitFor();
    await say(luna, 'Where shall we hide it?');
    await button(mochi, 'Direct messages, 1 unread').click();
    await mochi.locator('.channel.dm button', { hasText: 'verbena' }).click();
    await seen(mochi, 'Where shall we hide it?');

    // A thread.
    const answer = async (panel, text) => {
      await panel.getByRole('textbox', { name: 'Reply in the thread' }).fill(text);
      await panel.getByRole('textbox', { name: 'Reply in the thread' }).press('Enter');
      await panel.locator('.text', { hasText: text }).waitFor();
    };
    const thread = (page) => page.getByRole('complementary', { name: 'Thread' });
    await message(mochi, 'Where shall we hide it?').hover();
    await message(mochi, 'Where shall we hide it?').getByRole('button', { name: 'Reply in thread' }).click();
    await thread(mochi).locator('h2 span').waitFor();
    assert.equal(await thread(mochi).locator('h2 span').textContent(), 'verbena');
    await answer(thread(mochi), 'Under the hazel');
    await message(luna, 'Where shall we hide it?').getByRole('button', { name: /1 reply/ }).click();
    await thread(luna).locator('.text', { hasText: 'Under the hazel' }).waitFor();
    await answer(thread(luna), 'Too wet there');
    await thread(mochi).locator('.text', { hasText: 'Too wet there' }).waitFor();
    assert.equal(await luna.locator('main .text', { hasText: 'Under the hazel' }).count(), 0, 'not among the others');
    await shot(mochi, 'dm-thread');
    await button(mochi, 'Close the thread').click();
    await button(luna, 'Close the thread').click();

    // A poll.
    await button(luna, 'Create a poll').click();
    const window = luna.getByRole('dialog', { name: 'Create poll' });
    await window.getByText("The server can't read the question or the answers.").waitFor();
    await window.getByLabel('Question').fill('Who digs?');
    await window.getByLabel('Answer 1', { exact: true }).fill('Badger');
    await window.getByLabel('Answer 2', { exact: true }).fill('Magpie');
    await shot(luna, 'dm-poll-new');
    await window.getByRole('button', { name: 'Create poll' }).click();
    const poll = (page) => page.getByRole('group', { name: 'Poll: Who digs?' });
    await poll(mochi).getByRole('button', { name: /Magpie/ }).click();
    await poll(luna).getByRole('button', { name: /Magpie.*1 · 100%/ }).waitFor();
    await poll(luna).getByRole('button', { name: /Badger/ }).click();
    await poll(mochi).getByRole('button', { name: /Badger.*1 · 50%/ }).waitFor();
    await shot(mochi, 'dm-poll');

    await attach(luna);
    await say(luna, 'The map');
    await (await isCovered(mochi, 'The map')).click();
    await button(mochi, 'Look at ending.png').locator('img[src^="blob:"]').waitFor();
    await luna.waitForFunction(() => !document.querySelector('[data-sending]'));
    const inside = "from messages where secret is not null and ";
    for (const word of ['hazel', 'Badger', 'digs', 'ending.png', 'spoiler']) {
      assert.equal(sql(`select count(*) ${inside}(text ilike '%${word}%' or position('${word}'::bytea in secret) + position('${word}'::bytea in coalesce(files, '')) + position('${word}'::bytea in coalesce(marks, '')) > 0)`), '0', `the server has no ${word}`);
    }

    // A second device each, let in by the first one's word.
    const second = async (name, first, other) => {
      const page = await device(`${name}, phone`);
      await page.goto(origin);
      await field(page, 'Name').fill(name);
      await field(page, 'Password').fill(password);
      await button(page, 'Sign in').click();
      await page.locator('.shell').waitFor();
      const seenIt = button(page, "I've seen this");
      if (await seenIt.waitFor({ timeout: 1500 }).then(() => true, () => false)) await seenIt.click();
      await page.getByRole('button', { name: /^Direct messages/ }).first().click();
      await page.locator('.channel.dm button', { hasText: other }).click();
      await page.getByText("This device can't open this message.").first().waitFor();
      assert.equal(await page.locator('.poll').count(), 0, 'a poll that is closed is no empty one');
      await button(page, 'Unlock them').first().click();
      await button(page, 'Ask my other devices').click();
      const code = await page.locator('.digits').textContent();
      await button(first, 'Look at it').click();
      await field(first, 'The code it shows').fill(code);
      await button(first, 'Let it in').click();
      await page.getByText('This device can open your direct messages.').waitFor();
      await page.keyboard.press('Escape');
      await first.keyboard.press('Escape');
      // The new device says once more that it came.
      await button(page, "I've seen this").click();
      await seen(page, 'Where shall we hide it?');
      await poll(page).getByRole('button', { name: /Badger.*1 · 50%/ }).waitFor();
      await isCovered(page, 'The map');
      assert.equal(await page.locator('main .text', { hasText: 'Under the hazel' }).count(), 0);
      await message(page, 'Where shall we hide it?').getByRole('button', { name: /2 replies/ }).click();
      for (const text of ['Under the hazel', 'Too wet there']) await thread(page).locator('.text', { hasText: text }).waitFor();
      return page;
    };
    const [phone, tablet] = [await second('vervain', mochi, 'verbena'), await second('verbena', luna, 'vervain')];
    await shot(tablet, 'dm-second');
    await answer(thread(phone), 'By the wall then');
    await thread(tablet).locator('.text', { hasText: 'By the wall then' }).waitFor();
    await button(tablet, 'Close the thread').click();
    await button(tablet, 'Threads').click();
    const list = tablet.getByRole('dialog', { name: 'Threads' });
    await list.getByText('Where shall we hide it?').waitFor();
    await list.getByText('3 replies').waitFor();
    await tablet.keyboard.press('Escape');
    await poll(luna).getByRole('button', { name: 'End poll' }).click();
    await luna.getByRole('dialog', { name: 'End this poll?' }).getByRole('button', { name: 'End poll' }).click();
    await poll(phone).getByText('Ended').waitFor();
  },

  /** Taking along what is one's own, and closing the account. */
  async yours() {
    const mochi = await signUp('teasel');
    await makeSpace(mochi, 'Meadow');
    const luna = await signUp('sorbet');
    await join_(luna, await invite(mochi));
    await say(luna, 'Only four leaves count');
    await seen(mochi, 'Only four leaves count');
    await luna.locator('.member', { hasText: 'teasel' }).click();
    await button(luna, 'Write to teasel').click();
    await luna.getByPlaceholder('Message teasel').waitFor();
    await say(luna, 'I found one');
    await mochi.getByRole('button', { name: 'Direct messages, 1 unread' }).click();
    await mochi.locator('.channel.dm button', { hasText: 'sorbet' }).click();
    await seen(mochi, 'I found one');
    await say(mochi, 'Where?');
    await seen(luna, 'Where?');

    await you(luna, 'Settings');
    await luna.getByRole('tab', { name: 'Your data' }).click();
    let coming = luna.waitForEvent('download');
    await button(luna, 'Download my data').click();
    const zip = await coming;
    assert.equal(zip.suggestedFilename(), 'purrlor-data.zip');
    const tested = await promisify(execFile)('python3', ['-c', 'import sys, zipfile; z = zipfile.ZipFile(sys.argv[1]); print(z.testzip(), *z.namelist(), sep="\\n"); print(z.read([n for n in z.namelist() if n.startswith("messages/")][0]).decode())', await zip.path()]);
    assert(/^None\nREADME.txt\naccount.json\n/.test(tested.stdout) && tested.stdout.includes('Only four leaves count'), tested.stdout);
    coming = luna.waitForEvent('download');
    await button(luna, 'Download my direct messages').click();
    const direct = JSON.parse(readFileSync(await (await coming).path(), 'utf8'));
    assert.deepEqual(direct.conversations.map((talk) => [talk.name, talk.messages.map((said) => said.text)]), [['teasel', ['I found one']]]);
    await shot(luna, 'your-data');
    await luna.keyboard.press('Escape');
    // With a file in one, everything is in a ZIP file, and the file can be read.
    const chooser = luna.waitForEvent('filechooser');
    await button(luna, 'Attach files').click();
    await (await chooser).setFiles({ name: 'clover/four.png', mimeType: 'image/png', buffer: png(20, 20) });
    await luna.locator('.chosen li small').waitFor();
    await say(luna, 'Look');
    await seen(mochi, 'Look');
    await you(luna, 'Settings');
    await luna.getByRole('tab', { name: 'Your data' }).click();
    coming = luna.waitForEvent('download');
    await button(luna, 'Download my direct messages').click();
    const taken = await promisify(execFile)('python3', ['-c', 'import sys, zipfile, json; z = zipfile.ZipFile(sys.argv[1]); said = json.loads(z.read("messages.json"))["conversations"][0]["messages"]; print(z.testzip(), *z.namelist(), said[-1]["files"][0]["file"], z.read(z.namelist()[1]).hex(), sep="\\n")', await (await coming).path()]);
    const [fine, , inside, named, bytes] = taken.stdout.trim().split('\n');
    assert.deepEqual([fine, inside, named], ['None', named, inside]);
    assert(inside.startsWith('files/1 ') && bytes.startsWith('89504e47'), taken.stdout);
    // The DM behind the window still goes on.
    await luna.keyboard.press('Escape');
    await say(mochi, 'Tell me');
    await seen(luna, 'Tell me');

    await you(luna, 'Settings');
    await luna.getByRole('tab', { name: 'Your data' }).click();
    await button(luna, 'Delete my account…').click();
    await luna.getByText("This can't be undone").waitFor();
    await shot(luna, 'close-account');
    await button(luna, 'Delete it for good').click();
    await button(luna, 'Make an account').waitFor();
    await field(luna, 'Name').fill('sorbet');
    await field(luna, 'Password').fill(password);
    await button(luna, 'Sign in').click();
    await luna.locator('[role=alert]').first().waitFor();
    assert.equal(sql("select gone is not null from accounts where name = 'sorbet'"), 't');
    await mochi.locator('.rail').getByRole('button', { name: 'Meadow' }).click();
    await seen(mochi, 'Only four leaves count');
    assert.equal(await mochi.locator('.member', { hasText: 'sorbet' }).count(), 0);
  },

  /** Messages from the old Purrlor: the file it makes, brought, stopped halfway, read, and let go. */
  async old() {
    const page = await signUp('bramble');
    await makeSpace(page, 'Hedge');
    const day = 24 * 60 * 60 * 1000;
    const at = Date.UTC(2026, 4, 1, 12);
    const files = [png(320, 160), Buffer.from('not a picture at all'), Buffer.from([137, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3])];
    const place = (one, name, type) => ({ name, type, from: files.slice(0, one).reduce((all, file) => all + file.length, 0), size: files[one].length });
    const long = Array.from({ length: 2450 }, (_, n) => ({ at: at + n * 60_000, by: n % 7 > 3 ? 'Bramble' : 'Fern', ...(n % 7 > 3 && { me: true }), text: `Line ${n} of the long talk` }));
    const talks = [
      { name: 'Fern', dm: true, people: ['Fern'], messages: [
        { at, by: 'Fern', text: 'Where is the **acorn**?', reacted: [['🌰', ['Bramble', 'Fern']]] },
        { at: at + 1000, by: 'Bramble', me: true, text: '> Fern: Where is the **acorn**?\nUnder the stone', files: [place(0, 'map.png', 'image/png')] },
        { at: at + day, by: 'Fern', text: '', files: [place(1, 'notes.txt', 'text/plain')] },
        { at: at + day + 1000, by: 'Fern', text: 'And these', files: [place(2, 'torn.png', 'image/png')], lost: [] },
        { at: at + day + 2000, by: 'Fern', text: '', lost: ['gone.mp4'] },
      ] },
      { name: 'Den: secrets', dm: false, people: ['Fern', 'Moss'], messages: long },
    ];
    const pack = (index, raw = files) => {
      const words = Buffer.from(JSON.stringify(index));
      const size = Buffer.alloc(4);
      size.writeUInt32BE(words.length);
      return Buffer.concat([Buffer.from('purrlor messages 1\n'), size, words, ...raw]);
    };
    const book = pack({ id: randomUUID(), from: 'old.example', at, talks });
    const settings = async () => {
      await you(page, 'Settings');
      await page.getByRole('tab', { name: 'Messages' }).click();
    };
    const give = async (buffer) => {
      const chooser = page.waitForEvent('filechooser');
      await button(page, 'Open the file').click();
      await (await chooser).setFiles([{ name: 'purrlor-messages.purrlor', mimeType: '', buffer }]);
    };
    await settings();
    await give(Buffer.from('PK some zip file that is something else'));
    await page.getByText("That isn't a file from Move my messages.").waitFor();
    await give(pack({ id: randomUUID(), talks: [] }));
    await page.getByText('There are no messages in that file.').waitFor();
    // Stopped on the way, and gone on with after a reload. The rest waits until then, or all of it could be here first.
    await page.evaluate(() => {
      const bring = window.purrlor.bringPiece;
      const stopped = new Promise((go) => (window.goOn = go));
      window.purrlor.bringPiece = (id, talk, piece) => (talk === 1 && piece > 3 ? stopped.then(() => bring(id, talk, piece)) : bring(id, talk, piece));
    });
    await give(book);
    await page.keyboard.press('Escape');
    await page.locator('.bringing .where', { hasText: 'Den: secrets' }).waitFor();
    await shot(page, 'old-bringing');
    await page.locator('.bringing').getByRole('button', { name: 'Stop' }).click();
    await page.evaluate(() => window.goOn());
    await page.getByText('Open the same file again to go on.').waitFor();
    const early = Number(sql("select count(*) from old_messages o join accounts a on a.id = o.account where a.name = 'bramble'"));
    assert(early < 27, `it stopped, with ${early} pieces`);
    await page.reload();
    await page.locator('.shell').waitFor();
    await settings();
    await give(book);
    await page.getByText('All your old messages are here.', { exact: true }).waitFor({ timeout: 30_000 });
    assert.equal(sql("select count(*) from old_messages o join accounts a on a.id = o.account where a.name = 'bramble'"), '27', 'the list, one piece and 25');
    assert.equal(sql("select count(*) from old_messages where position('acorn'::bytea in sealed) > 0 or position('Fern'::bytea in sealed) > 0"), '0', 'the server can read none of it');
    // Bringing it again adds nothing.
    await page.locator('.bringing').getByRole('button', { name: 'Close', includeHidden: true }).evaluate((close) => close.click());
    await give(book);
    await page.getByText('All your old messages are here.', { exact: true }).waitFor();
    assert.equal(sql("select count(*) from old_messages o join accounts a on a.id = o.account where a.name = 'bramble'"), '27');

    await button(page, 'Read your old messages').click();
    await page.locator('.bringing').getByRole('button', { name: 'Close' }).click();
    const talk = (name) => page.locator('.channel.dm button', { hasText: name }).click();
    await talk('Fern');
    await page.locator('.piece b', { hasText: 'acorn' }).first().waitFor();
    await page.waitForFunction(() => document.querySelector('.files img')?.naturalWidth === 320);
    await page.getByText("gone.mp4 didn't come along.").waitFor();
    await page.getByText("torn.png didn't come along.").waitFor();
    const saving = page.waitForEvent('download');
    await button(page, 'Save notes.txt').click();
    assert.equal(readFileSync(await (await saving).path(), 'utf8'), 'not a picture at all');
    assert.equal(await page.locator('.piece .day').count(), 2);
    await page.locator('.piece .reaction[title="Bramble, Fern"]', { hasText: '🌰 2' }).waitFor();
    await shot(page, 'old-talk');
    // A long one, from its end back to its start, without a gap.
    await talk('Den: secrets');
    await page.getByText('Line 2449 of the long talk').waitFor();
    assert.equal(await page.getByText('Line 2000 of', { exact: false }).count(), 0, 'only as much as is looked at');
    assert(await page.evaluate(() => { const list = document.querySelector('.scroller'); return list.scrollHeight - list.clientHeight - list.scrollTop < 3; }), 'it opens at its end');
    for (let turn = 0; turn < 200 && !(await page.getByText('Line 0 of the long talk').count()); turn += 1) {
      await page.evaluate(() => document.querySelector('.scroller').scrollBy(0, -3000));
      await wait(30);
    }
    const lines = await page.locator('.piece .text').allTextContents();
    assert.deepEqual(lines, long.map((line) => line.text), 'every line once, in order');

    // Moved once more some days later, from a browser that could read more: a file of its own, with what was written since,
    // one from the middle, an edit, and a file that was lost. It is broken off on the way, too.
    const kept = () => sql("select string_agg(distinct hash, ',' order by hash) from old_message_files f join accounts a on a.id = f.account where a.name = 'bramble'").split(',');
    const had = kept();
    const more = [...long.slice(0, 1020), { at: long[1019].at + 5, by: 'Moss', text: 'Between two lines' }, ...long.slice(1020),
      ...Array.from({ length: 1500 }, (_, n) => ({ at: at + (2450 + n) * 60_000, by: 'Fern', text: `Line ${2450 + n} of the long talk`, ...(n === 1400 && { files: [place(1, 'late.txt', 'text/plain')] }) }))];
    const [fern] = talks;
    const later = pack({ id: randomUUID(), from: 'old.example', at: at + 90 * day, talks: [
      { ...fern, room: '!fern:old.example', messages: [{ ...fern.messages[0], text: 'Where is the **walnut**?' }, ...fern.messages.slice(1, 4), { at: at + day + 2000, by: 'Fern', text: '', files: [place(1, 'gone.mp4', 'text/plain')] }] },
      { ...talks[1], dm: true, room: '!den:old.example', messages: more },
    ] });
    await page.reload();
    await page.locator('.shell').waitFor();
    await settings();
    await page.evaluate(() => {
      const bring = window.purrlor.bringFile;
      window.purrlor.bringFile = (...about) => about[4] !== 'late.txt' && bring(...about);
    });
    await give(later);
    await page.keyboard.press('Escape');
    const noted = () => Number(sql("select count(*) from old_messages o join accounts a on a.id = o.account where a.name = 'bramble'"));
    await eventually(() => noted() >= 38, 'it has come as far as the file');
    await page.locator('.bringing').getByRole('button', { name: 'Stop' }).click();
    await page.getByText('Open the same file again to go on.').waitFor();
    for (let turn = 0; turn < 2; turn += 1) {
      await page.reload();
      await page.locator('.shell').waitFor();
      await settings();
      await give(later);
      await page.getByText('All your old messages are here. One file in them was too large or damaged.', { exact: true }).or(page.getByText('All your old messages are here.', { exact: true })).waitFor({ timeout: 30_000 });
      assert.equal(noted(), 43, 'the list, one piece and 41, with nothing left behind');
    }
    await page.keyboard.press('Escape');
    await page.goto(`${origin}/old-messages`);
    await talk('Fern');
    await page.locator('.piece b', { hasText: 'walnut' }).first().waitFor();
    assert.equal(await page.locator('.channels .channel.dm').count(), 2, 'each conversation is there once');
    assert.equal(await page.locator('.piece .line').count(), 5);
    await button(page, 'Save gone.mp4').waitFor();
    assert.equal(await page.getByText("gone.mp4 didn't come along.").count(), 0);
    const have = kept();
    assert.equal(have.length, had.length + 2);
    assert(had.every((hash) => have.includes(hash)), 'what was here was not sent again');
    await talk('Den: secrets');
    await page.getByText('Line 3949 of the long talk').waitFor();
    assert.equal(await page.locator('.channel.dm', { hasText: 'Den: secrets' }).locator('.avatar').count(), 1, 'the newer file says that it is a DM');
    await shot(page, 'old-again');
    for (let turn = 0; turn < 300 && !(await page.getByText('Line 0 of the long talk').count()); turn += 1) {
      await page.evaluate(() => document.querySelector('.scroller').scrollBy(0, -3000));
      await wait(30);
    }
    assert.deepEqual(await page.locator('.piece .text').allTextContents(), more.map((line) => line.text), 'still every line once, in order');
    // Two copies of one conversation that lie beside each other become one. These two aren't known to be the same, the third is the same as either.
    const moss = (name, people, count) => pack({ id: randomUUID(), at: at + 91 * day, talks: [{ name, dm: true, people, messages: long.slice(0, count) }] }, []);
    for (const [file, names] of [[moss('Moss', ['Old Moss'], 120), ['Moss']], [moss('Mossy', ['Moss'], 150), ['Moss', 'Mossy']], [moss('Moss', ['Moss'], 130), ['Moss']]]) {
      await page.reload();
      await page.locator('.shell').waitFor();
      await settings();
      await give(file);
      await page.getByText('All your old messages are here.', { exact: true }).waitFor();
      await page.keyboard.press('Escape');
      await page.goto(`${origin}/old-messages`);
      await page.locator('.channel.dm button', { hasText: names.at(-1) }).first().waitFor();
      assert.deepEqual((await page.locator('.channels .channel.dm button').allInnerTexts()).map((name) => name.split('\n').at(-1)).filter((name) => name.startsWith('Moss')), names);
    }
    await talk('Moss');
    await page.getByText('Line 149 of the long talk').waitFor();
    await page.evaluate(() => document.querySelector('.scroller').scrollTo(0, 0));
    await page.getByText('Line 0 of the long talk').waitFor();
    assert.deepEqual(await page.locator('.piece .text').allTextContents(), long.slice(0, 150).map((line) => line.text));
    assert.equal(noted(), 45, 'two pieces more');
    await talk('Den: secrets');
    // A link to it, and a phone.
    await page.setViewportSize({ width: 390, height: 780 });
    await page.reload();
    await page.getByText('Line 3949 of the long talk').waitFor();
    await shot(page, 'old-phone');
    await button(page, 'Back to the list').click();
    await button(page, 'Delete them all').click();
    await button(page, 'Delete them').last().click();
    await page.getByText('Nothing was brought from the old Purrlor.').waitFor();
    assert.equal(sql("select count(*) from old_messages o join accounts a on a.id = o.account where a.name = 'bramble'"), '0');
    await button(page, 'Back to your direct messages').click();
    assert.equal(await button(page, 'Old messages').count(), 0);
  },

  /** Someone new, who shares no Space with anybody: what the home page offers them. */
  async home() {
    const mochi = await signUp('quince');
    await makeSpace(mochi, 'Quince Cats');
    await makeSpace(mochi, 'Quince Attic');
    await mochi.goto(`${origin}/`);
    await button(mochi, 'Quince Cats').click();
    await mochi.locator('.channels .title').click();
    await field(mochi, 'Description').fill('Naps, snacks and sun');
    await mochi.getByRole('switch', { name: 'Anyone may join' }).click();
    await button(mochi, 'Save').click();
    await mochi.getByText('Saved.').waitFor();
    await mochi.keyboard.press('Escape');

    const luna = await signUp('sedum');
    assert.equal(new URL(luna.url()).pathname, '/');
    await luna.getByRole('heading', { name: 'Welcome to Purrlor' }).waitFor();
    const explore = luna.getByRole('region', { name: 'Spaces to explore' });
    const cats = explore.locator('li', { hasText: 'Quince Cats' });
    await cats.getByText('Naps, snacks and sun').waitFor();
    await cats.getByText('1 member').waitFor();
    assert.equal(await explore.getByText('Quince Attic').count(), 0, 'one that is closed');
    await shot(luna, 'home-new');

    // By name, without a Space they share.
    await button(luna, 'Write to someone').click();
    await field(luna, 'Find someone').fill('nobody-here');
    await luna.getByText('Nobody by that name').waitFor();
    // Enter asks for the very name all the same.
    await field(luna, 'Find someone').press('Enter');
    await luna.getByText('There is nobody called @nobody-here.').waitFor();
    // They show up while the name is being typed, and one doesn't find oneself.
    await field(luna, 'Find someone').fill('');
    await field(luna, 'Find someone').pressSequentially('@Qui', { delay: 60 });
    const found = luna.locator('.found-person');
    await found.filter({ hasText: '@quince' }).waitFor();
    await shot(luna, 'dm-by-name');
    await field(luna, 'Find someone').fill('sedum');
    await luna.getByText('Nobody by that name').waitFor();
    assert.equal(await found.count(), 0);
    await field(luna, 'Find someone').fill('quin');
    await found.filter({ hasText: '@quince' }).click();
    await luna.getByText('To: quince').waitFor();
    await button(luna, 'Write to them').click();
    await luna.getByPlaceholder('Message quince').waitFor();
    await say(luna, 'We have never met');
    // It waits on the other one's home page.
    await mochi.goto(`${origin}/`);
    const waiting = mochi.getByRole('region', { name: 'Unread messages' }).getByRole('button', { name: /sedum/ });
    await waiting.waitFor();
    await shot(mochi, 'home');
    await waiting.click();
    await seen(mochi, 'We have never met');
    await say(mochi, 'Now we have');
    await seen(luna, 'Now we have');

    await button(luna, 'Home').click();
    await button(luna, 'Join Quince Cats').click();
    await luna.getByPlaceholder('Message #general').waitFor();
    await button(luna, 'Home').click();
    await luna.getByText('All quiet for now.').waitFor();
    assert.equal(await cats.count(), 0, 'no longer one to explore');
    assert.equal(await luna.getByRole('heading', { name: 'Welcome to Purrlor' }).count(), 0);

    // What someone they follow posts.
    await luna.goto(`${origin}/u/quince`);
    await button(luna, 'Follow').click();
    await mochi.goto(`${origin}/everyone`);
    await write(mochi, 'A post for my follower', 'Everyone');
    await mochi.locator('article.unsent').waitFor({ state: 'detached' });
    await luna.goto(`${origin}/`);
    await luna.getByRole('region', { name: 'From people you follow' }).locator('article.post', { hasText: 'A post for my follower' }).waitFor();
    await shot(luna, 'home-posts');

    const phoneAt = await device('sedum, phone', phone);
    await phoneAt.context().addCookies(await luna.context().cookies());
    await phoneAt.goto(origin);
    await phoneAt.getByRole('region', { name: 'Spaces to explore' }).waitFor();
    await shot(phoneAt, 'home-phone');
    assert.equal(await phoneAt.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, 'nothing sticks out');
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
    const sockets = [];
    await luna.context().routeWebSocket(/live/, (socket) => {
      sockets.push(socket);
      socket.connectToServer();
    });
    await luna.reload();
    await button(luna, 'Make a recovery key').click();
    await luna.getByRole('dialog').getByRole('button', { name: 'Make a recovery key' }).click();
    const words = await luna.locator('.words li').allTextContents();
    assert.equal(words.length, 12);
    // Away to another app to write them down: a phone cuts the connection. They are still there afterwards, also
    // if the window was closed.
    const before = sockets.length;
    await sockets.at(-1).close();
    await eventually(() => sockets.length > before, 'connected again');
    await wait(500);
    assert.deepEqual(await luna.locator('.words li').allTextContents(), words, 'the same words after a new connection');
    await luna.keyboard.press('Escape');
    await luna.locator('.words').waitFor({ state: 'detached' });
    await button(luna, 'Make a recovery key').click();
    assert.deepEqual(await luna.locator('.words li').allTextContents(), words, 'and after closing the window');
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
    // Closer with the wheel, where the mouse is, and around with the mouse.
    const near = () => dill.evaluate(() => {
      const [stage, img] = [document.querySelector('.viewer .closer'), document.querySelector('.viewer img')].map((part) => part.getBoundingClientRect());
      return { scale: Number(document.querySelector('.viewer img').dataset.zoom ?? 1), stage: [stage.left, stage.top, stage.width, stage.height], img: [img.left, img.top, img.width, img.height] };
    });
    await wait(500);
    const far = await near();
    const [left, top, width, height] = far.stage;
    const spot = [left + width / 4, top + height / 4];
    await dill.mouse.move(...spot);
    await dill.mouse.wheel(0, -400);
    await eventually(async () => (await near()).scale > 2, 'closer');
    const closer = await near();
    const part = (at) => [(spot[0] - at.img[0]) / at.img[2], (spot[1] - at.img[1]) / at.img[3]];
    const same = (at) => part(at).every((value, way) => Math.abs(value - part(far)[way]) < 0.01);
    assert.ok(same(closer), `what the mouse points at stays there: ${JSON.stringify([far, closer])}`);
    await shot(dill, 'viewer-closer');
    await dill.mouse.down();
    await dill.mouse.move(spot[0] + 60, spot[1] + 30, { steps: 3 });
    await dill.mouse.up();
    const around = await near();
    assert.deepEqual([around.img[0] - closer.img[0], around.img[1] - closer.img[1]].map(Math.round), [60, 30], `moved around: ${JSON.stringify([closer, around])}`);
    await dill.mouse.down();
    await dill.mouse.move(left + width - 2, top + height - 2, { steps: 3 });
    await dill.mouse.up();
    const edge = await near();
    assert.ok(edge.img[0] <= left + 1 && edge.img[1] <= top + 1, 'never past its edge');
    await dill.mouse.wheel(0, 2000);
    await eventually(async () => (await near()).scale === 1, 'and back');
    await dill.mouse.dblclick(...spot);
    await eventually(async () => (await near()).scale === 2.5, 'two clicks');
    await dill.mouse.dblclick(...spot);
    await eventually(async () => (await near()).scale === 1, 'and two more');
    // Two fingers: what was between them stays there.
    await dill.evaluate(([x, y]) => {
      const stage = document.querySelector('.viewer .closer');
      const finger = (type, pointerId, x) => stage.dispatchEvent(new PointerEvent(type, { pointerId, clientX: x, clientY: y, bubbles: true, cancelable: true, pointerType: 'touch' }));
      stage.setPointerCapture = () => {};
      finger('pointerdown', 11, x - 20);
      finger('pointerdown', 12, x + 20);
      for (const apart of [30, 50, 60]) {
        finger('pointermove', 11, x - apart);
        finger('pointermove', 12, x + apart);
      }
      finger('pointerup', 11, x - 60);
      finger('pointerup', 12, x + 60);
    }, spot);
    const pinched = await near();
    assert.equal(pinched.scale, 3);
    assert.ok(same(pinched), 'what is between the fingers stays there');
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

  /** Inviting by name in a Space's settings, a DM that is taken off the list, and keeping a file from one. */
  async asked() {
    const [una, umber] = [await signUp('una'), await signUp('umber')];
    await makeSpace(una, 'Urn');
    const ask = async () => {
      await una.locator('.channels .title').click();
      await una.getByRole('tab', { name: 'Invites' }).click();
      await una.getByPlaceholder("Someone's name").fill('umb');
      await una.locator('.found-person', { hasText: '@umber' }).click();
      await una.getByText('Invite: umber').waitFor();
      await button(una, 'Invite them').click();
      await una.locator('.things li', { hasText: 'For umber' }).waitFor();
      await shot(una, 'inviting');
      await una.keyboard.press('Escape');
    };
    await ask();
    await umber.getByRole('button', { name: /^Notifications, 1 new/ }).click();
    const asked = umber.locator('.activity li', { hasText: 'invites you to Urn' });
    await button(asked, 'Decline').click();
    await asked.waitFor({ state: 'detached' });
    assert.equal(sql("select count(*) from invites i join accounts a on a.id = i.person where a.name = 'umber'"), '0');
    await umber.goto(origin);
    await ask();
    await umber.getByRole('button', { name: /^Notifications, 1 new/ }).click();
    await asked.waitFor();
    await umber.reload();
    await button(asked, 'Accept').click();
    await umber.getByPlaceholder('Message #general').waitFor();

    // A DM with a sound in it, which can be kept though only the two can read it.
    await button(una, 'Direct messages').click();
    await button(una, 'New message').click();
    await una.getByRole('switch', { name: 'umber' }).click();
    await button(una, 'Write to them').click();
    await una.getByPlaceholder('Message umber').waitFor();
    const chooser = una.waitForEvent('filechooser');
    await button(una, 'Attach files').click();
    const sound = wav();
    await (await chooser).setFiles([{ name: 'purr.wav', mimeType: 'audio/wav', buffer: sound }]);
    await una.locator('.chosen li', { hasText: 'purr.wav' }).locator('small').waitFor();
    await say(una, 'Hear this');
    await button(umber, 'Direct messages, 1 unread').click();
    const dm = (page, name) => page.locator('.channel.dm button', { hasText: name });
    await dm(umber, 'una').click();
    await seen(umber, 'Hear this');
    const saved = umber.waitForEvent('download');
    await button(message(umber, 'Hear this'), 'Save purr.wav').click();
    assert.equal(readFileSync(await (await saved).path()).equals(sound), true, 'as it was');
    await shot(umber, 'kept');

    // Off the list, here only, until someone writes.
    await button(umber, 'Who is in this').click();
    await button(umber, 'Take it off the list').click();
    await dm(umber, 'una').waitFor({ state: 'detached' });
    await umber.reload();
    await umber.getByText("You haven't written to anyone yet.").waitFor();
    assert.equal(await dm(una, 'umber').count(), 1);
    await say(una, 'Still there?');
    await dm(umber, 'una').click();
    await seen(umber, 'Hear this');
    await seen(umber, 'Still there?');
  },

  /** Smaller things of a channel and a Space: what it is about, who reacted, pins counted, members folded, more to
   *  explore, and a list that stays where it is scrolled to, however that is done. */
  async trifles() {
    const ursa = await signUp('ursa');
    await button(ursa, 'Make or join a Space').first().click();
    await field(ursa, 'Name of a new Space').fill('Umbra');
    await field(ursa, 'What it is about').fill('Shade for everyone');
    await ursa.getByRole('switch', { name: /^Anyone may join/ }).click();
    await shot(ursa, 'new-space');
    await button(ursa, 'Make it').click();
    await ursa.getByPlaceholder('Message #general').waitFor();
    const about = ursa.locator('.channels .about');
    await about.getByText('Shade for everyone').waitFor();
    await about.getByText('1 member').waitFor();

    // More Spaces than one page, and Umbra is the last of them for having the fewest and being the oldest.
    sql(`insert into spaces (id, name, owner, public) select gen_random_uuid(), 'Glade ' || i, a.id, true from accounts a, generate_series(1, 40) i where a.name = 'ursa'`);
    const umbel = await signUp('umbel');
    const explore = umbel.getByRole('region', { name: 'Spaces to explore' });
    await explore.locator('li').nth(29).waitFor();
    const few = await explore.locator('li').count();
    await button(explore, 'Load more').click();
    await eventually(async () => (await explore.locator('li').count()) > few + 5, 'more of them');
    await shot(umbel, 'explore-more');
    sql("delete from spaces where name like 'Glade %'");
    await field(umbel, 'Find a Space').fill('shade for');
    await button(explore, 'Join Umbra').click();
    await umbel.getByPlaceholder('Message #general').waitFor();
    await about.getByText('2 members').waitFor();

    const people = ursa.getByRole('complementary', { name: 'Members' });
    await people.locator('.member', { hasText: 'umbel' }).waitFor();
    await people.getByRole('button', { name: /^Members/ }).click();
    await people.locator('.member').first().waitFor({ state: 'detached' });
    await people.getByRole('button', { name: /^Members/ }).click();
    await people.locator('.member', { hasText: 'umbel' }).waitFor();

    // Code on one line, the whole date, who reacted and how many are pinned.
    await say(ursa, '```let shade = 1;```');
    await umbel.locator('.line pre', { hasText: 'let shade = 1;' }).waitFor();
    await say(ursa, 'Under the umbrella');
    const theirs = message(umbel, 'Under the umbrella');
    assert.match(await theirs.locator('time').first().getAttribute('title'), /^[A-Z][a-z]+day \d+ [A-Z][a-z]+ \d{4} at \d\d:\d\d$/);
    await theirs.hover();
    await theirs.getByRole('button', { name: 'React with 👍' }).click();
    const pin = ursa.getByRole('button', { name: 'Pinned messages' });
    for (const [text, many] of [['Under the umbrella', '1'], ['let shade', '2']]) {
      await message(ursa, text).hover();
      await message(ursa, text).getByRole('button', { name: 'Pin', exact: true }).click();
      await pin.getByText(many, { exact: true }).waitFor();
      await umbel.getByRole('button', { name: 'Pinned messages' }).getByText(many, { exact: true }).waitFor();
    }
    await shot(ursa, 'trifles');
    await ursa.reload();
    await pin.getByText('2', { exact: true }).waitFor();
    await message(ursa, 'let shade').hover();
    await message(ursa, 'let shade').getByRole('button', { name: 'Delete', exact: true }).click();
    await button(ursa, 'Delete it').click();
    await pin.getByText('1', { exact: true }).waitFor();
    await message(ursa, 'Under the umbrella').getByRole('button', { name: 'See who reacted' }).click();
    const who = ursa.getByRole('dialog', { name: 'Reactions' }).getByRole('link', { name: /umbel/ });
    await shot(ursa, 'who-reacted');
    await who.click();
    await ursa.waitForURL(/\/u\/umbel/);
    await ursa.goBack();

    // Scrolled by anything but the wheel, with the mouse on the last message, it stays there.
    for (let at = 1; at <= 30; at++) await say(ursa, `Leaf ${at}${'\nand shade'.repeat(3)}`);
    // The server takes only so many at once, and the rest a little later.
    await message(umbel, 'Leaf 30').waitFor({ timeout: 40_000 });
    const list = umbel.locator('.scroller');
    const off = () => list.evaluate((list) => Math.round(list.scrollHeight - list.clientHeight - list.scrollTop));
    const finger = await umbel.context().newCDPSession(umbel);
    const ways = {
      'Page Up': async () => { await list.focus(); await umbel.keyboard.press('PageUp'); },
      'the arrow keys': async () => { await list.focus(); for (let times = 0; times < 4; times++) await umbel.keyboard.press('ArrowUp'); },
      'a script': () => list.evaluate((list) => (list.scrollTop -= 300)),
      // Dragging the scrollbar sets it again and again, a little further each time.
      'dragging': () => list.evaluate(async (list) => { for (let step = 0; step < 20; step++) { list.scrollTop -= 15; await new Promise(requestAnimationFrame); } }),
      'a finger': async () => {
        const { x, y, width, height } = await list.boundingBox();
        const at = (dy) => [{ x: x + width / 2, y: y + height / 2 + dy }];
        await finger.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: at(0) });
        for (let step = 1; step <= 10; step++) await finger.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: at(step * 20) });
        await finger.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      },
    };
    for (const [name, scroll] of Object.entries(ways)) {
      await eventually(async () => (await off()) < 2, `at the end before ${name}`);
      await umbel.mouse.move(5, 5);
      await message(umbel, 'Leaf 30').hover();
      await scroll();
      await eventually(async () => (await off()) > 60, `it goes up by ${name}`);
      // Another row under the mouse has its buttons, and some of those above are new.
      await wait(700);
      assert((await off()) > 60, `by ${name} it stays up, and not ${await off()}`);
      await button(umbel, 'To the newest').click();
    }

    // Back in a channel it is where they left it, and at the end if they were there.
    await eventually(async () => (await off()) < 2, 'at the end again');
    await list.evaluate((list) => (list.scrollTop -= 1500));
    await wait(600);
    const reading = () => list.evaluate((list) => {
      const top = list.getBoundingClientRect().top;
      const row = [...list.querySelectorAll('.row')].find((row) => row.getBoundingClientRect().top >= top);
      return [row?.id, row && Math.round(row.getBoundingClientRect().top - top)];
    });
    const was = await reading();
    const posts = umbel.getByRole('button', { name: /^Posts/ });
    await posts.click();
    await list.waitFor({ state: 'detached' });
    await umbel.locator('.channel').getByRole('button', { name: /general/ }).click();
    await eventually(async () => {
      const is = await reading();
      return is[0] === was[0] && Math.abs(is[1] - was[1]) <= 3;
    }, 'where they left it').catch(async (error) => { throw new Error(`${error.message}: ${await reading()} for ${was}`); });
    await say(ursa, 'Another leaf');
    await wait(500);
    assert.equal((await reading())[0], was[0], 'nothing moves for what comes');
    await button(umbel, 'To the newest').click();
    await seen(umbel, 'Another leaf');
    await eventually(async () => (await off()) < 2, 'at the newest');
    await posts.click();
    await list.waitFor({ state: 'detached' });
    await umbel.locator('.channel').getByRole('button', { name: /general/ }).click();
    await seen(umbel, 'Another leaf');
    await eventually(async () => (await off()) < 2, 'still at the newest');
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
    await sage.waitForFunction(() => document.querySelector('dialog input:not([type])')?.value === 'Blob_Cat' || document.querySelector('dialog input[type="text"]')?.value === 'Blob_Cat');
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
    await button(sage, 'Emoji').click();
    await sage.getByRole('tab', { name: 'Emotes' }).click();
    const looking = sage.getByLabel('Search emotes');
    await looking.fill('zzz');
    await sage.getByText('No emotes match that.').waitFor();
    await looking.fill('');
    await shot(sage, 'emote-tab');
    await looking.fill('LO');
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
    await button(sage, 'Change blob').click();
    await field(sage, 'New name').fill('Round+1-x');
    await button(sage, 'Save').click();
    await rue.locator('.line .emote img[alt=":Round+1-x:"]').first().waitFor();
    await button(sage, 'Delete Round+1-x').click();
    await sage.getByText('0 of').waitFor();
    await rue.locator('.line .emote').first().waitFor({ state: 'detached' });
    assert.equal((await texts(rue)).filter((text) => text.includes(':blob:')).length, 2, 'its name between colons');
    await sage.getByRole('tab', { name: 'Audit log' }).click();
    await sage.getByText('deleted the emote Round+1-x').waitFor();
  },

  /** A long message is shown in part, until someone wants all of it. Nothing jumps meanwhile. */
  async folding() {
    const yuzu = await signUp('yuzu');
    await makeSpace(yuzu, 'Library');
    const tale = (name, lines) => `${name} begins\n${Array.from({ length: lines }, (_, n) => `${name}, line ${n + 2}`).join('\n')}`;
    await say(yuzu, tale('Short', 13));
    await say(yuzu, tale('First', 40));
    for (let n = 1; n <= 4; n++) await say(yuzu, `Between ${n}`);
    await say(yuzu, Array.from({ length: 260 }, (_, n) => `word${n}`).join(' '));
    await say(yuzu, tale('Last', 30));
    await wait(1500);
    for (const search of ['', '?ownanchor']) {
      await yuzu.goto(origin + new URL(yuzu.url()).pathname + search);
      await seen(yuzu, 'Last begins');
      // The saved copy may still have one that was being sent.
      await yuzu.locator('.row[data-sending]').first().waitFor({ state: 'detached' });
      await wait(1000);
      assert.equal(await message(yuzu, 'Short begins').locator('.fold').count(), 0);
      assert.equal(await yuzu.locator('.fold[data-folded]').count(), 3);
      assert.match(await message(yuzu, 'word1 ').locator('.unfold').textContent(), /^Show more \(260 words\)$/);
      const end = () => yuzu.evaluate(() => { const list = document.querySelector('.scroller'); return Math.round(list.scrollHeight - list.clientHeight - list.scrollTop); });
      await eventually(async () => (await end()) <= 2, 'at the end');
      const top = (text) => message(yuzu, text).locator('.fold').evaluate((fold) => Math.round(fold.getBoundingClientRect().top));
      // At the very end it opens downwards, from where it is.
      const was = await top('Last begins');
      await message(yuzu, 'Last begins').locator('.unfold').click();
      await message(yuzu, 'Last begins').getByRole('button', { name: 'Show less' }).waitFor();
      await wait(300);
      assert.ok(Math.abs((await top('Last begins')) - was) <= 2, `it stays where it was ${search}: ${was}, now ${await top('Last begins')}`);
      assert.ok((await end()) > 100, 'there is more of it below');
      await yuzu.evaluate(() => { const list = document.querySelector('.scroller'); list.scrollTop = list.scrollHeight; });
      await wait(300);
      // Closed from its end, its beginning comes into view.
      await message(yuzu, 'Last begins').locator('.unfold').click();
      await message(yuzu, 'Last begins').locator('.fold[data-folded]').waitFor();
      await wait(300);
      const edge = await yuzu.evaluate(() => document.querySelector('.scroller').getBoundingClientRect().top);
      assert.ok((await top('Last begins')) >= edge, `its beginning is there ${search}`);
      if (!search) await shot(yuzu, 'folded');
      // Further up, what is around it stays too.
      await yuzu.mouse.move(5, 5);
      await wait(100);
      await message(yuzu, 'First begins').evaluate((row) => row.scrollIntoView({ block: 'center' }));
      await wait(500);
      const before = await top('First begins');
      await message(yuzu, 'First begins').locator('.unfold').click();
      await message(yuzu, 'First begins').getByRole('button', { name: 'Show less' }).waitFor();
      await wait(300);
      assert.ok(Math.abs((await top('First begins')) - before) <= 2, `this one too ${search}: ${before}, now ${await top('First begins')}`);
    }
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

    // Before it is sent one sees what it will show, once one stops typing, and can send it without.
    const box = bay.locator('.composer textarea');
    const ahead = bay.getByRole('list', { name: 'What the links will show' });
    await box.pressSequentially('Look http://cats.test/cat');
    await wait(1200);
    assert.equal(await ahead.count(), 0, 'an address may still be longer');
    await box.pressSequentially(' there');
    await ahead.getByText('A cat on a <b>wall</b>').waitFor();
    await bay.waitForFunction(() => document.querySelector('.ahead .picture img')?.naturalWidth > 0);
    await shot(bay, 'embed-ahead');
    await ahead.getByRole('button', { name: 'Send without the preview of http://cats.test/cat' }).click();
    await ahead.waitFor({ state: 'detached' });
    await box.press('Enter');
    await seen(kelp, 'Look http://cats.test/cat there');
    // The next one has one again. What is pasted is whole.
    await box.fill('See http://cats.test/cat');
    await ahead.getByText('Cats', { exact: true }).waitFor();
    await box.press('Enter');
    await ahead.waitFor({ state: 'detached' });
    const embed = message(kelp, 'See').locator('.embed');
    await embed.locator('.title', { hasText: 'A cat on a <b>wall</b>' }).waitFor();
    await embed.getByText('It sits there & looks.').waitFor();
    await kelp.waitForFunction(() => document.querySelector('.embed .picture img')?.naturalWidth > 0);
    assert.equal(await embed.locator('.title b').count(), 0, 'text, never HTML');
    assert.equal(await button(kelp, 'Remove this preview').count(), 0, "only the writer's to remove");
    assert.deepEqual(asked, []);
    assert.equal(await message(kelp, 'Look').locator('.embed').count(), 0, 'sent without it');
    await shot(kelp, 'embed');
    await say(bay, 'Not this one <http://cats.test/cat>');
    await seen(kelp, 'Not this one');
    await button(bay, 'Remove this preview').click();
    await embed.waitFor({ state: 'detached' });
    assert.equal(await kelp.locator('.embed').count(), 0);

    // How much of them one sees is one's own choice.
    await say(bay, 'Again http://cats.test/cat');
    const again = message(kelp, 'Again').locator('.embed');
    await again.waitFor();
    const choose = async (page, tab, work) => {
      await you(page, 'Settings');
      await page.getByRole('tab', { name: tab }).click();
      await work();
      await page.keyboard.press('Escape');
      await page.locator('.dialog').waitFor({ state: 'detached' });
    };
    await choose(kelp, 'Look', () => button(kelp, 'Only the link').click());
    await again.waitFor({ state: 'detached' });
    await message(bay, 'Again').locator('.embed').waitFor();
    await kelp.reload();
    await seen(kelp, 'Again');
    assert.equal(await kelp.locator('.embed').count(), 0);
    await choose(kelp, 'Look', () => button(kelp, 'Everything').click());
    await again.waitFor();

    // In a DM a link is a link, until whoever writes wants more. Then it goes inside what is encrypted.
    await bay.locator('.member', { hasText: 'kelp' }).click();
    await button(bay, 'Write to kelp').click();
    await bay.getByPlaceholder('Message kelp').waitFor();
    await box.fill('Plain http://cats.test/cat');
    await wait(1200);
    assert.equal(await ahead.count(), 0, 'nobody is asked about a link in a DM');
    await box.press('Enter');
    await kelp.getByRole('button', { name: /^Direct messages, 1 unread/ }).click();
    await kelp.locator('.channel.dm button', { hasText: 'bay' }).click();
    await seen(kelp, 'Plain');
    await choose(bay, 'Messages', () => bay.getByRole('switch', { name: /Previews of links/ }).check());
    await box.fill('Shown http://cats.test/cat');
    await ahead.getByText('A cat on a <b>wall</b>').waitFor();
    await box.press('Enter');
    const inside = message(kelp, 'Shown').locator('.embed');
    await inside.locator('.title', { hasText: 'A cat on a <b>wall</b>' }).waitFor();
    await kelp.waitForFunction(() => [...document.querySelectorAll('.embed .picture img')].some((img) => img.src.startsWith('data:image/jpeg') && img.naturalWidth > 0));
    await message(bay, 'Shown').locator('.embed .title').waitFor();
    assert.equal(await message(kelp, 'Plain').locator('.embed').count(), 0);
    assert.equal(sql("select count(*) from messages where secret is not null and (embeds is not null or position('wall'::bytea in secret) > 0)"), '0', 'the server has nothing of it');
    assert.deepEqual(asked, []);
    await shot(kelp, 'embed-dm');
    await kelp.reload();
    await inside.locator('.title').waitFor();
  },

  /** Somebody signs in where another's session has ended, without that one having signed out: nothing of theirs is there. */
  async whose() {
    const other = await signUp('hellebore');
    await other.context().close();
    const page = await signUp('mudwort');
    await makeSpace(page, 'Attic of secrets');
    await page.goto(`${origin}/following`);
    await write(page, 'For nobody else to read', 'Only me');
    await eventually(() => sql("select count(*) from posts where text = 'For nobody else to read'") === '1', 'posted');
    await post(page, 'For nobody else to read').waitFor();
    await page.goto(`${origin}/everyone`);
    await page.locator('.column > .writer').waitFor();
    // Kept a moment later.
    await wait(2500);

    sql("delete from sessions where account = (select id from accounts where name = 'mudwort')");
    await page.reload();
    await button(page, 'Sign in').click();
    await field(page, 'Password').waitFor();
    await page.evaluate(() => {
      window.leaked = [];
      const look = () => window.leaked.push(...['For nobody else to read', 'Attic of secrets'].filter((text) => document.body.innerHTML.includes(text)));
      new MutationObserver(look).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
    });
    await field(page, 'Name').fill('hellebore');
    await field(page, 'Password').fill(password);
    await button(page, 'Sign in').last().click();
    await page.locator('.shell .column > .writer').waitFor();
    await write(page, 'Campion was here', 'Everyone');
    await post(page, 'Campion was here').waitFor();
    await wait(2500);
    assert.deepEqual(await page.evaluate(() => window.leaked), [], 'not even for a moment');

    // Nor was it kept for her.
    let blocked = true;
    await page.context().routeWebSocket(/live/, (socket) => (blocked ? socket.close() : socket.connectToServer()));
    await page.goto(`${origin}/following`);
    await page.getByText("You're offline, and this feed wasn't opened here lately").waitFor();
    assert.equal(await post(page, 'For nobody else to read').count(), 0);
    await page.goto(`${origin}/everyone`);
    await post(page, 'Campion was here').waitFor();
    blocked = false;
  },

  /** The service worker in browsers that other stories don't have: it has to start in each, and take what is shared. */
  async worker() {
    const source = readFileSync(join(web, 'sw.js'), 'utf8');
    /** What it listens to, in a browser with only this. */
    const begin = (more) => {
      const [heard, kept, shown] = [new Map(), new Map(), []];
      class Answer extends Response {
        static redirect = (to, status) => ({ to, status });
      }
      const cache = { put: async (path, answer) => void kept.set(path, answer) };
      const scope = createContext({
        URL, File, Response: Answer, console, location: { origin: 'https://purr.example' }, skipWaiting() {}, clients: {},
        registration: { showNotification: async (title, options) => void shown.push([title, options.data.url]) },
        caches: { open: async () => cache, delete: async () => kept.clear() },
        addEventListener: (what, then) => heard.set(what, then), ...more,
      });
      scope.self = scope;
      runInContext(source, scope);
      return { heard, kept, shown };
    };
    // Firefox, and Safari before 27. An error at the start would be the end of all notifications.
    const fire = begin({});
    await new Promise((done) => fire.heard.get('push')({ data: { json: () => ({ title: 'mochi', url: '/s/1/2' }) }, waitUntil: (shown) => done(shown) }));
    assert.deepEqual(fire.shown, [['mochi', '/s/1/2']]);
    fire.heard.get('install')({ waitUntil() {} });
    assert.equal(fire.heard.has('fetch'), false, 'no request waits for it');
    // Chromium.
    class InstallEvent {
      addRoutes() {}
    }
    const chrome = begin({ InstallEvent });
    for (const [path, prefix, files] of [['/share', '', 'files'], ['/share-target', 'share_', 'share_media']]) {
      const form = new FormData();
      for (const [name, value] of [['title', 'A pond'], ['text', 'Look'], ['url', 'https://pond.example/']]) form.append(prefix + name, value);
      form.append(files, new File(['x'], 'pond.png', { type: 'image/png' }));
      form.append(files, new File(['x'], 'pond.html', { type: 'text/html' }));
      const answer = await new Promise((done) => chrome.heard.get('fetch')({ request: { method: 'POST', url: `https://purr.example${path}`, formData: async () => form }, respondWith: done }));
      assert.deepEqual(answer, { to: '/', status: 303 });
      const { subject, text, files: pictures } = await chrome.kept.get('/share/words').json();
      assert.deepEqual([subject, text, pictures.map(({ name }) => name)], ['A pond', 'Look\nhttps://pond.example/', ['pond.png']], path);
    }
    chrome.heard.get('fetch')({ request: { method: 'POST', url: 'https://purr.example/api/v1/auth/login' }, respondWith: () => assert.fail('not its business') });
  },

  /** Installed from the browser: the button for it, the number on its icon, and what other apps share into it. */
  async installed() {
    const reed = await signUp('reed');
    await makeSpace(reed, 'Marsh');
    const link = await invite(reed);
    const rush = await signUp('rush');
    await join_(rush, link);

    // A phone's browser offers to install it.
    await rush.setViewportSize({ width: 390, height: 780 });
    await rush.addInitScript(() => {
      navigator.setAppBadge = async (count) => void (window.badge = count);
      navigator.clearAppBadge = async () => void (window.badge = 0);
      if (sessionStorage.standalone) Object.defineProperty(navigator, 'standalone', { value: true });
    });
    await rush.goto(`${origin}/`);
    const offer = () => rush.evaluate(() => {
      const event = new Event('beforeinstallprompt', { cancelable: true });
      event.prompt = async () => void (window.prompted = (window.prompted ?? 0) + 1);
      dispatchEvent(event);
    });
    const hint = rush.locator('.install-hint');
    await offer();
    await hint.getByRole('button', { name: 'Install' }).waitFor();
    await shot(rush, 'install-hint');
    await hint.getByRole('button', { name: 'Install' }).click();
    await hint.waitFor({ state: 'detached' });
    await eventually(() => rush.evaluate(() => window.prompted === 1), 'the browser asks');
    await offer();
    await you(rush, 'Settings');
    await rush.getByRole('tab', { name: 'Install' }).click();
    await button(rush.locator('.dialog'), 'Install').click();
    await eventually(() => rush.evaluate(() => window.prompted === 2), 'and once more from the settings');
    await rush.keyboard.press('Escape');
    assert.equal(await hint.count(), 0);

    // What is for them counts, and no other talk.
    await say(reed, 'Just saying');
    await say(reed, 'Look here @rush');
    await eventually(() => rush.evaluate(() => window.badge === 1), 'one mention');

    // Installed: another app shares a picture and a link into it. The browser posts such a form to the service worker.
    await rush.evaluate(() => (sessionStorage.standalone = 'yes'));
    await rush.reload();
    await rush.evaluate(async () => void (await navigator.serviceWorker.ready));
    // Our own pages may not send forms, so it is done from a page that stands for the other app.
    await rush.route(`${origin}/other-app`, (route) => route.fulfill({ contentType: 'text/html', body: '<p>Another app</p>' }));
    const share = async (...what) => {
      await rush.goto(`${origin}/other-app`);
      await post(...what);
    };
    // To where the Purrlor before this one had it, too, with its names.
    let old = false;
    const post = (title, text, url, picture) => rush.evaluate(({ title, text, url, picture, old }) => {
      const form = Object.assign(document.createElement('form'), { method: 'POST', action: old ? '/share-target' : '/share', enctype: 'multipart/form-data' });
      for (const [name, value] of Object.entries({ title, text, url })) form.append(Object.assign(document.createElement('input'), { name: old ? `share_${name}` : name, value }));
      const files = Object.assign(document.createElement('input'), { type: 'file', name: old ? 'share_media' : 'files' });
      const data = new DataTransfer();
      if (picture) data.items.add(new File([Uint8Array.from(atob(picture), (letter) => letter.charCodeAt(0))], 'pond.png', { type: 'image/png' }));
      files.files = data.files;
      form.append(files);
      document.body.append(form);
      form.submit();
    }, { title, text, url, picture, old });
    await share('A pond', 'Look at this', 'https://pond.example/1', png(60, 40).toString('base64'));
    const to = rush.getByRole('dialog', { name: 'Share to' });
    await to.getByText('https://pond.example/1').waitFor();
    await to.getByText('1 file').waitFor();
    await shot(rush, 'share-to');
    await button(to, '#general · Marsh').click();
    await eventually(async () => (await rush.getByPlaceholder('Message #general').inputValue()) === 'A pond\nLook at this\nhttps://pond.example/1', 'the words are in the box');
    await rush.locator('.composer').getByText('pond.png').waitFor();
    await button(rush, 'Send').click();
    await message(reed, 'Look at this').locator('img').first().waitFor();
    // Once only, and nothing when they think better of it.
    await rush.reload();
    await seen(rush, 'Look at this');
    assert.equal(await to.count(), 0);
    await share('', 'Never mind', '');
    await to.getByText('Never mind').waitFor();
    await rush.keyboard.press('Escape');
    await to.waitFor({ state: 'detached' });
    // Signing out may open the page again, just then.
    const empty = () => eventually(() => rush.evaluate(async () => !(await caches.has('purrlor-shared'))).catch(() => false), 'nothing is left of it');
    await empty();
    old = true;
    await share('', 'From the old one', 'https://pond.example/2', png(60, 40).toString('base64'));
    await to.getByText('https://pond.example/2').waitFor();
    await to.getByText('1 file').waitFor();

    // Files are offered no channel that wouldn't take them from her. Words are.
    await button(to, '#general · Marsh').waitFor();
    await reed.locator('.channels .title').click();
    await reed.getByRole('tab', { name: 'Roles' }).click();
    await reed.getByRole('switch', { name: 'Send files' }).uncheck();
    await button(to, '#general · Marsh').waitFor({ state: 'detached' });
    await button(to, 'A new post').waitFor();
    await share('', 'Only words', '');
    await button(to, '#general · Marsh').waitFor();

    // Nothing of it waits for whoever signs in after her.
    await rush.evaluate(() => caches.open('purrlor-shared').then((cache) => cache.put('/share/0', new Response('a picture'))));
    await rush.keyboard.press('Escape');
    await to.waitFor({ state: 'detached' });
    await empty();
    await rush.evaluate(() => caches.open('purrlor-shared').then((cache) => cache.put('/share/words', Response.json({ at: Date.now(), subject: '', text: 'Hers alone', files: [] }))));
    await you(rush, 'Settings');
    await button(rush, 'Sign out').click();
    await button(rush, 'Sign in').waitFor();
    await empty();
  },

  /** Music from a page: one song after the other, in any order, again, and by the keys of the device. */
  async music() {
    const page = await signUp('lilac');
    await page.goto(`${origin}/u/lilac`);
    await button(page, 'Edit profile').click();
    await page.getByRole('tab', { name: 'Your page' }).click();
    await button(page, 'Add your music').click();
    const chooser = page.waitForEvent('filechooser');
    await button(page, 'Add songs').click();
    // Of different lengths, as the same file is the same song.
    await (await chooser).setFiles([['one', 20], ['two', 21], ['three', 22], ['four', 23]].map(([name, long]) => ({ name: `${name}.wav`, mimeType: 'audio/wav', buffer: wav(long) })));
    await field(page, 'Song 4').waitFor();
    await button(page, 'Save').click();
    await page.locator('.dialog').waitFor({ state: 'detached' });

    // What the device's keys would do.
    await page.evaluate(() => {
      const real = navigator.mediaSession.setActionHandler.bind(navigator.mediaSession);
      window.keys = {};
      navigator.mediaSession.setActionHandler = (what, how) => { window.keys[what] = how; real(what, how); };
    });
    const press = (key) => page.evaluate((key) => window.keys[key]({}), key);
    const sound = () => page.evaluate(() => { const sound = document.getElementById('music'); return { at: sound.currentTime, on: !sound.paused, loud: sound.volume }; });
    const title = () => page.evaluate(() => navigator.mediaSession.metadata?.title);
    const plays = async (song) => {
      await button(page, `What is playing: ${song}`).waitFor();
      await eventually(async () => (await title()) === song && (await sound()).on && (await sound()).at > 0, `${song} plays`);
    };
    await button(page, 'Play two').click();
    await plays('two');
    await press('nexttrack');
    await plays('three');
    await press('previoustrack');
    await plays('two');
    await press('pause');
    await eventually(async () => !(await sound()).on, 'paused');

    await button(page, 'What is playing: two').click();
    const window_ = page.getByRole('dialog', { name: 'Now playing' });
    const coming = () => window_.locator('.queue .song b').allTextContents();
    assert.deepEqual(await coming(), ['three', 'four']);
    await window_.getByRole('button', { name: 'Play', exact: true }).click();
    await window_.getByRole('button', { name: 'Pause', exact: true }).waitFor();
    await window_.getByRole('button', { name: 'Move four up' }).click();
    await eventually(async () => String(await coming()) === 'four,three', 'moved');
    await window_.getByRole('button', { name: 'Take three out' }).click();
    await eventually(async () => String(await coming()) === 'four', 'taken out');
    await window_.getByLabel('Where it is in the song').fill('15');
    await eventually(async () => (await sound()).at >= 15, 'further on');
    await window_.getByLabel('How loud it is for you').fill('40');
    await eventually(async () => (await sound()).loud === 0.4, 'quieter');
    await shot(page, 'music');

    // This song again, once it is over.
    await window_.getByRole('button', { name: 'Repeat: off' }).click();
    await window_.getByRole('button', { name: 'Repeat: all' }).click();
    await window_.getByRole('button', { name: 'Repeat: this song' }).waitFor();
    await page.evaluate(() => (document.getElementById('music').currentTime = 20.8));
    await eventually(async () => (await sound()).at < 5, 'again');
    await plays('two');
    await window_.getByRole('button', { name: 'Repeat: this song' }).click();
    await window_.getByRole('button', { name: 'Shuffle' }).click();
    await eventually(async () => String((await coming()).sort()) === 'four,one', 'all the others, in any order');
    await page.keyboard.press('Escape');
    await button(page, 'Stop the music').click();
    await page.locator('#music').waitFor({ state: 'detached' });
    assert.equal(await title(), undefined);

    // They like it so the next time, too.
    await page.reload();
    await button(page, 'Play one').click();
    await plays('one');
    assert.equal((await sound()).loud, 0.4);
    await button(page, 'What is playing: one').click();
    assert.equal(await window_.getByRole('button', { name: 'Shuffle' }).getAttribute('aria-pressed'), 'true');
    await window_.getByRole('button', { name: 'Shuffle' }).click();

    // As quiet as they want it, by the player's own control too.
    await page.evaluate(() => (document.getElementById('music').volume = 0));
    await eventually(async () => (await window_.getByLabel('How loud it is for you').inputValue()) === '0', 'silent');
    await wait(500);
    assert.equal((await sound()).loud, 0);
    await window_.getByLabel('How loud it is for you').fill('30');
    await eventually(async () => (await sound()).loud === 0.3, 'heard again');

    // A song whose address never comes: the one before doesn't go on under its name, and the next one plays.
    const made = Buffer.from(sql("select encode(page, 'hex') from profiles p join accounts a on a.id = p.account where a.name = 'lilac'"), 'hex').toString('latin1');
    const [, hash] = made.match(/([0-9a-f]{64})[^]{0,12}two\.wav/);
    const address = new RegExp(`${hash}(?=[^]{1,12}a=[^&]+&until=)`, 'g');
    let lost = 0;
    await page.context().routeWebSocket(/live/, (socket) => {
      socket.connectToServer().onMessage((news) => socket.send(typeof news === 'string' ? news : Buffer.from(news.toString('latin1').replace(address, () => (lost++, '0'.repeat(64))), 'latin1')));
    });
    // And on an iPhone, which lets no page say how loud it is.
    await page.addInitScript(() => Object.defineProperty(HTMLMediaElement.prototype, 'volume', { get: () => 1, set() {} }));
    await page.reload();
    await button(page, 'Play one').click();
    await plays('one');
    await button(page, 'The next song').click();
    await button(page, 'What is playing: two').waitFor();
    // Not only once it is over by itself.
    await page.waitForFunction(() => document.getElementById('music').paused, null, { timeout: 5000 });
    assert(lost > 0, 'the address was taken out');
    await page.locator('.tunes').getByText("This song can't be played.").waitFor();
    await button(page, 'The next song').click();
    await plays('three');
    assert.equal(await page.getByText("This song can't be played.").count(), 0);
    await button(page, 'What is playing: three').click();
    await window_.getByLabel('Where it is in the song').waitFor();
    assert.equal(await window_.getByLabel('How loud it is for you').count(), 0, 'nothing that does nothing');
  },

  /** Putting what is in the parts of a page in order, links to whole albums, and what a visitor of a page can do with them. */
  async arranging() {
    const page = await signUp('iris');
    const path = `${origin}/u/iris`;
    await page.goto(path);
    const edit = async (tab = 'Your page') => {
      await button(page, 'Edit profile').click();
      await page.getByRole('tab', { name: tab }).click();
    };
    const save = async () => {
      await button(page, 'Save').click();
      await page.locator('.dialog').waitFor({ state: 'detached' });
    };
    await edit();
    await button(page, 'Add your music').click();
    const pick = async (name, at, files) => {
      const chooser = page.waitForEvent('filechooser');
      await button(page, name).nth(at).click();
      await (await chooser).setFiles(files);
    };
    await pick('Add songs', 0, [['one', 2], ['two', 3], ['three', 4]].map(([name, long]) => ({ name: `${name}.wav`, mimeType: 'audio/wav', buffer: wav(long) })));
    await field(page, 'Song 3').waitFor();
    await field(page, 'Name of the album').fill('Early');
    await button(page, 'Add an album').click();
    await field(page, 'Name of the album').nth(1).fill('Late');
    await pick('Add songs', 1, { name: 'four.wav', mimeType: 'audio/wav', buffer: wav(100) });
    const songs = () => page.locator('.builder-fields .songs').evaluateAll((all) => all.map((list) => [...list.querySelectorAll('input[id*="-song-"]')].map((song) => song.value).join()).join(' | '));
    const are = (wanted, what) => eventually(async () => (await songs()) === wanted, `${what}: ${wanted}`);
    await are('one,two,three | four', 'as they were added');
    // By the buttons, which keep the focus.
    await button(page, 'Move song 1 down').first().click();
    await are('two,one,three | four', 'one down');
    await eventually(() => page.evaluate(() => document.activeElement?.getAttribute('aria-label') === 'Move song 2 down'), 'the focus goes with it');
    await page.keyboard.press('Enter');
    await are('two,three,one | four', 'and again');
    await eventually(() => page.evaluate(() => document.activeElement?.getAttribute('aria-label') === 'Move song 3 down'), 'the focus goes on');
    await page.keyboard.press('Enter');
    await are('two,three | one,four', 'into the next album');
    // By keys, from the field itself.
    await field(page, 'Song 2').first().press('Alt+ArrowUp');
    await are('three,two | one,four', 'Alt with an arrow');
    await page.getByLabel('Album of song 2', { exact: true }).last().selectOption('Early');
    await are('three,two,four | one', 'into an album by choosing it');
    // By dragging.
    const drag = async (from, to, where = 0.2) => {
      // The focus goes to what was moved before, which may scroll there.
      await wait(200);
      await to.evaluate((one) => one.scrollIntoView({ block: 'start' }));
      const [start, end] = [await from.boundingBox(), await to.boundingBox()];
      await page.mouse.move(start.x + start.width / 2, start.y + start.height / 2);
      await page.mouse.down();
      await page.mouse.move(end.x + 30, end.y + end.height * where, { steps: 8 });
      await page.mouse.up();
    };
    const song = (at) => page.locator('.builder-fields .songs > li').nth(at);
    await drag(song(2).locator('.grip'), song(0));
    await are('four,three,two | one', 'dragged');
    // What is typed after that goes to the right song.
    await field(page, 'Song 1').first().fill('first');
    await field(page, 'Name of the album').first().fill('Oldest');
    await button(page, 'Move album 1 down').click();
    await are('one | first,three,two', 'the albums');
    assert.deepEqual(await field(page, 'Name of the album').evaluateAll((all) => all.map((one) => one.value)), ['Late', 'Oldest']);
    await shot(page, 'arranging-music');

    // The same for pictures, links and what is ticked.
    await button(page, 'Add a gallery').click();
    await pick('Add pictures', 0, [300, 310, 320].map((side) => ({ name: `${side}.png`, mimeType: 'image/png', buffer: png(side, 300) })));
    const pictures = page.locator('.builder-fields .picked > li');
    await pictures.nth(2).waitFor();
    for (const [at, tags] of [[0, 'Cat'], [1, 'dog'], [2, 'cat, night']]) {
      await page.getByText(`About picture ${at + 1}`).click();
      await pictures.nth(at).getByLabel('Name', { exact: true }).fill(['Ada', 'Bo', 'Cy'][at]);
      await pictures.nth(at).getByLabel('Tags, with commas between').fill(tags);
    }
    await pictures.nth(1).getByRole('switch', { name: /Mature/ }).click();
    await button(page, 'Move picture 3 up').click();
    await button(page, 'Add links').click();
    for (const [at, name] of ['Den', 'Nest'].entries()) {
      await button(page, 'Add a link').click();
      await field(page, 'Name of the link').nth(at).fill(name);
      await field(page, 'Address').nth(at).fill(`https://${name.toLowerCase()}.example/`);
    }
    await button(page, 'Move link 2 up').click();
    assert.equal(await field(page, 'Name of the link').first().inputValue(), 'Nest');
    await button(page, 'Add a guestbook').click();
    await page.getByLabel('Before signing again, someone waits').selectOption('A minute');
    await shot(page, 'arranging-rest');
    await save();
    assert.equal(await page.locator('.builder').count(), 0);
    const shown = page.locator('.themed');
    assert.deepEqual(await shown.locator('a[href*=".example/"] b').allTextContents(), ['Nest', 'Den']);

    // How long an album is, and a song that stops when it is pressed again.
    const record = (name) => shown.locator('.record', { hasText: name });
    assert.match(await record('Late').textContent(), /1 song · 0:02/);
    assert.match(await record('Oldest').textContent(), /3 songs · 1:47/);
    await record('Oldest').click();
    await button(page, 'Play three').click();
    await eventually(() => page.evaluate(() => !document.getElementById('music').paused), 'it plays');
    await button(page, 'Pause three').click();
    await eventually(() => page.evaluate(() => document.getElementById('music').paused), 'it stops');
    assert.match(await record('Oldest').textContent(), /^Oldest.*Playing/);
    await button(page, 'Play three').click();
    await eventually(() => page.evaluate(() => !document.getElementById('music').paused), 'it goes on');
    await button(page, 'Stop the music').click();

    // Only the pictures with one tag, however it was written.
    const only = shown.getByRole('group', { name: 'Only pictures tagged' });
    const names = () => shown.locator('.pieces b').allTextContents();
    assert.deepEqual(await names(), ['Ada', 'Cy', 'Bo']);
    await only.getByRole('button', { name: '#Cat' }).click();
    await eventually(async () => String(await names()) === 'Ada,Cy', 'the cats');
    await only.getByRole('button', { name: '#Cat' }).click();
    await eventually(async () => String(await names()) === 'Ada,Cy,Bo', 'all again');
    await shot(page, 'arranging-page');

    // A link to a whole album, also for visitors.
    await page.evaluate(() => { navigator.clipboard.writeText = async (text) => void (window.copied = text); });
    await button(page, 'Copy a link to the album Oldest').click();
    await eventually(() => page.evaluate(() => window.copied), 'copied');
    const link = await page.evaluate(() => window.copied);
    assert.match(link, /\/u\/iris\/music-album\/[0-9a-f]{16}$/);
    await button(page, 'Copy a link to the album Pictures').click();
    await eventually(() => page.evaluate(() => window.copied.includes('/art-album/')), 'copied too');
    await page.goto(link);
    await button(page, 'Play first').waitFor();
    assert.equal(await shown.locator('.record[aria-expanded="true"]').count(), 1);
    assert.match(await (await fetch(link)).text(), /Sign in to see this page/);
    sql("update accounts set public_page = true where name = 'iris'");
    assert.match(await (await fetch(link)).text(), /og:title" content="Oldest · /);
    const visitor = await device('a visitor of iris');
    await visitor.goto(link);
    await button(visitor, 'Play first').waitFor();

    // The guestbook counts, and says how long it is until the next.
    const ivo = await signUp('ivo');
    await ivo.goto(path);
    const book = ivo.getByRole('textbox', { name: 'Write in the guestbook' });
    await ivo.getByText('One signature every 1:00 from each person.').waitFor();
    await book.fill('Lovely');
    await ivo.getByText('6 / 500').waitFor();
    await button(ivo, 'Sign').click();
    await ivo.getByText(/You can sign again in 0:5\d\./).waitFor();
    await book.fill('Again');
    assert(await button(ivo, 'Sign').isDisabled());
    await shot(ivo, 'arranging-guestbook');

    // Colours that can't be read are put right with a press.
    await edit('Look');
    await page.getByRole('group', { name: 'Looks to begin with' }).getByRole('button').nth(1).click();
    await page.getByLabel('Parts', { exact: true }).fill('#808080');
    await page.getByLabel('Text', { exact: true }).first().fill('#808080');
    await page.getByText('hard to read').waitFor();
    await button(page, 'Fix it').click();
    await page.getByText('hard to read').waitFor({ state: 'detached' });
    await page.keyboard.press('Escape');

    // A chosen video shows before it is a story, and gives a video on WATCH its title.
    const file = await clip('an_iris__blooms', 2);
    await page.goto(`${origin}/following`);
    await button(page, 'Add to your story').click();
    await choose(page, 'Choose a picture or a video', file);
    await eventually(() => page.locator('.chosen-video').evaluate((video) => video.videoWidth > 0), 'the video shows');
    await shot(page, 'arranging-story');
    await page.goto(`${origin}/watch`);
    await button(page, 'Put a video on WATCH').click();
    await choose(page, 'Choose an MP4 or WebM', file);
    await eventually(async () => (await field(page, 'Title').inputValue()) === 'an iris blooms', 'its title is the name of the file');
  },

  /** Finding an old message and being taken to it, in the middle of a long channel. */
  async search() {
    const page = await signUp('cress');
    await makeSpace(page, 'Library');
    const [, , , , space, channel] = page.url().split('/');
    seed(sql, space, channel, 'cress', 700);
    sql(`update messages set text = 'Message 120. A zebra went by.' where channel = '${channel}' and text like 'Message 120.%'`);
    const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, colorScheme: 'dark', storageState: await page.context().storageState() });
    context.setDefaultTimeout(PATIENCE);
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
    await button(page, 'Notifications here').click();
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
  /** REACTIONS AND PINS: what others do to a message, on a wide screen and a phone. */
  async marks() {
    const mochi = await signUp('marigold');
    await makeSpace(mochi, 'Meadow');
    const link = await invite(mochi);
    const pepper = await signUp('clover', phone);
    await joinOnPhone(pepper, link);
    await button(mochi, 'general').click().catch(() => {});
    await say(mochi, 'Fish on Friday');
    await seen(pepper, 'Fish on Friday');

    const theirs = message(mochi, 'Fish on Friday');
    await theirs.hover();
    await theirs.getByRole('button', { name: 'React with 👍' }).click();
    await message(pepper, 'Fish on Friday').getByRole('button', { name: /marigold reacted with 👍\. React too/ }).click();
    await theirs.getByRole('button', { name: /You and clover reacted with 👍\. Remove your reaction/ }).waitFor();
    assert.equal(await theirs.locator('.reaction[aria-pressed="true"]').count(), 1);
    await theirs.getByRole('button', { name: /reacted with 👍/ }).click();
    await theirs.getByRole('button', { name: /clover reacted with 👍\. React too/ }).waitFor();
    // Another one, chosen from all of them.
    await theirs.getByRole('button', { name: 'Add another reaction' }).click();
    await mochi.getByRole('dialog', { name: 'Add reaction' }).getByRole('button', { name: '🎉' }).click();
    await message(pepper, 'Fish on Friday').getByRole('button', { name: /marigold reacted with 🎉/ }).waitFor();
    await theirs.getByRole('button', { name: 'See who reacted' }).click();
    const who = mochi.getByRole('dialog', { name: 'Reactions' });
    await who.locator('li', { hasText: '🎉' }).getByText('You').waitFor();
    await who.locator('li', { hasText: '👍' }).getByText('clover').waitFor();
    await shot(mochi, 'marks-who');
    await mochi.keyboard.press('Escape');

    // Only who may can pin.
    await moreOf(pepper, 'Fish on Friday');
    const sheet = pepper.getByRole('dialog', { name: 'This message' });
    await sheet.getByRole('button', { name: 'Reply', exact: true }).waitFor();
    assert.equal(await sheet.getByRole('button', { name: /^(Pin|Unpin|Delete|Edit)$/ }).count(), 0, 'no button for what they may not do');
    await shot(pepper, 'marks-phone-sheet');
    await pepper.keyboard.press('Escape');
    await shot(pepper, 'marks-phone');

    // Saved for oneself, and found again from the menu on one's own icon.
    await moreOf(pepper, 'Fish on Friday');
    await sheet.getByRole('button', { name: 'Save', exact: true }).click();
    await moreOf(pepper, 'Fish on Friday');
    await sheet.getByRole('button', { name: 'Take off your saved ones' }).waitFor();
    await pepper.keyboard.press('Escape');
    await theirs.hover();
    await theirs.getByRole('button', { name: 'Save', exact: true }).click();
    await shot(mochi, 'marks-tools');
    await button(mochi, 'You and your settings').click();
    await mochi.locator('#self-menu').getByRole('button', { name: 'Saved messages' }).click();
    const saved = mochi.getByRole('dialog', { name: 'Saved messages' });
    await saved.getByText('#general in Meadow').waitFor();
    await saved.getByText('Fish on Friday').waitFor();
    await shot(mochi, 'marks-saved');
    await saved.getByRole('button', { name: /^Remove the one from/ }).click();
    await saved.getByText('Nothing saved yet.').waitFor();
    await mochi.keyboard.press('Escape');

    await theirs.hover();
    await theirs.getByRole('button', { name: 'Pin', exact: true }).click();
    await message(pepper, 'Fish on Friday').locator('.pinned').waitFor();
    // Far enough down that the pinned one is off the screen.
    for (let at = 1; at <= 6; at++) await say(mochi, `Filler ${at}${'\nand more'.repeat(9)}`);
    await seen(pepper, 'Filler 6');
    await button(pepper, 'Pinned messages').click();
    const pins = pepper.getByRole('dialog', { name: 'Pinned messages' });
    await pins.getByText('Fish on Friday').waitFor();
    assert.equal(await pins.getByRole('button', { name: /^Unpin/ }).count(), 0);
    await shot(pepper, 'marks-phone-pins');
    await pins.locator('li > button').first().click();
    await pins.waitFor({ state: 'detached' });
    await eventually(async () => message(pepper, 'Fish on Friday').evaluate((row) => row.getBoundingClientRect().top > 0 && row.getBoundingClientRect().bottom < innerHeight).catch(() => false), 'taken to it');

    await button(mochi, 'Pinned messages').click();
    const mine = mochi.getByRole('dialog', { name: 'Pinned messages' });
    await mine.getByRole('button', { name: 'Unpin the message of marigold' }).click();
    await mine.getByText('No pinned messages yet.').waitFor();
    await mochi.keyboard.press('Escape');
    await eventually(async () => (await pepper.locator('.pinned').count()) === 0, 'the tag goes');
    await eventually(() => sql("select count(*) from messages where pinned and text = 'Fish on Friday'") === '0', 'and on the server');
  },

  /** THREADS: starting one, answering on both sides, the list of them, and a phone where it covers the screen. */
  async threads() {
    const mochi = await signUp('bistort');
    await makeSpace(mochi, 'Orchard');
    const link = await invite(mochi);
    const pepper = await signUp('orpine', phone);
    await joinOnPhone(pepper, link);
    await say(mochi, 'Where does the box go?');
    await seen(pepper, 'Where does the box go?');

    const root = message(mochi, 'Where does the box go?');
    await root.hover();
    await root.getByRole('button', { name: 'Reply in thread' }).click();
    const panel = mochi.getByRole('complementary', { name: 'Thread' });
    await panel.locator('.text', { hasText: 'Where does the box go?' }).waitFor();
    assert.equal(await mochi.getByRole('complementary', { name: 'Members' }).count(), 0, 'the thread takes its place');
    await panel.getByRole('textbox', { name: 'Reply in the thread' }).fill('By the window');
    await panel.getByRole('textbox', { name: 'Reply in the thread' }).press('Enter');
    await panel.locator('.text', { hasText: 'By the window' }).waitFor();
    await root.first().getByRole('button', { name: /1 reply/ }).waitFor();
    assert.equal(await mochi.locator('.chat .text', { hasText: 'By the window' }).count(), 0, 'not among the others');

    await message(pepper, 'Where does the box go?').getByRole('button', { name: /1 reply/ }).click();
    const beside = pepper.getByRole('complementary', { name: 'Thread' });
    await beside.locator('.text', { hasText: 'By the window' }).waitFor();
    const width = await beside.evaluate((aside) => aside.getBoundingClientRect().width);
    assert.equal(width, 390, 'the whole screen');
    await shot(pepper, 'threads-phone');
    await beside.getByRole('textbox', { name: 'Reply in the thread' }).fill('No, the sofa');
    await beside.getByRole('button', { name: 'Send' }).click();
    await panel.locator('.text', { hasText: 'No, the sofa' }).waitFor();
    await panel.getByText('2 replies').waitFor();
    await shot(mochi, 'threads-wide');
    // The back button closes it.
    await pepper.goBack();
    await beside.waitFor({ state: 'detached' });
    await message(pepper, 'Where does the box go?').getByRole('button', { name: /2 replies/ }).waitFor();

    // What was answered while they were away is new, and reading the channel reads it.
    await button(mochi, 'Close the thread').click();
    await pepper.getByRole('button', { name: 'Back to the channels' }).click();
    await root.first().getByRole('button', { name: /2 replies/ }).click();
    await panel.getByRole('textbox', { name: 'Reply in the thread' }).fill('Then both');
    await panel.getByRole('textbox', { name: 'Reply in the thread' }).press('Enter');
    await pepper.getByRole('button', { name: /^general/ }).getByText('1').waitFor();
    await pepper.getByRole('button', { name: /^general/ }).click();
    await message(pepper, 'Where does the box go?').locator('.replies', { hasText: 'New' }).waitFor();
    await eventually(() => sql("select count(*) from read_markers r join accounts a on a.id = r.account where a.name = 'orpine' and r.n = (select max(n) from messages m where m.channel = r.channel)") === '1', 'read up to the answer');

    await button(pepper, 'Threads').click();
    const list = pepper.getByRole('dialog', { name: 'Threads' });
    await list.getByText('3 replies').waitFor();
    await shot(pepper, 'threads-list');
    await list.locator('li button').first().click();
    await pepper.getByRole('complementary', { name: 'Thread' }).locator('.text', { hasText: 'Then both' }).waitFor();
    // A search finds an answer, and opens it in its thread.
    await button(mochi, 'Close the thread').click();
    await button(mochi, 'Search this channel').click();
    const search = mochi.getByRole('dialog', { name: 'Search' });
    await search.getByLabel('Words').fill('sofa');
    await search.getByRole('button', { name: 'Search', exact: true }).click();
    await search.getByRole('button', { name: /No, the sofa/ }).click();
    await mochi.getByRole('complementary', { name: 'Thread' }).locator('.row.found .text', { hasText: 'No, the sofa' }).waitFor();
  },

  /** The server's Terms of Service: the sample, then its own, from everywhere they are linked, with nothing in them that runs. */
  async terms() {
    const page = await device('visitor');
    const window = page.getByRole('dialog', { name: 'Terms of Service' });
    const text = window.locator('.terms');
    const closed = async () => {
      await page.keyboard.press('Escape');
      await window.waitFor({ state: 'detached' });
    };
    await page.goto(origin);
    await page.getByText("By signing in you agree to this server's Terms of Service.").waitFor();
    await shot(page, 'terms-sign-in');
    await button(page, 'Terms of Service').click();
    await text.getByText('This server is still using the sample terms').waitFor();
    await text.getByRole('heading', { name: '2. Your data' }).waitFor();
    await shot(page, 'terms-sample');
    await closed();

    // Someone writes the server's own, or takes over a server.
    writeFileSync(join(own, 'terms.html'), `<!doctype html><html><head><title>Not this</title><style>body { display: none }</style><script>window.ran = 'head'</script></head>
      <body onload="window.ran = 'body'"><nav>Nor this</nav><main onclick="window.ran = 'main'">
      <h1 style="position: fixed" class="shell" id="notes" onmouseover="window.ran = 'over'">Rules of the burrow</h1>
      <p>Be <strong>kind</strong> to <blink>cats</blink>.</p><script>window.ran = 'script'</script><style>* { color: red }</style>
      <img src="/x" onerror="window.ran = 'img'"><svg onload="window.ran = 'svg'"><script>window.ran = 'svg script'</script><a href="javascript:window.ran = 'svg link'">drawn</a></svg>
      <iframe srcdoc="<script>parent.ran = 'frame'</script>"></iframe><form action="https://evil.example"><input name="password"><button>Sign in again</button></form>
      <ol start="3"><li>Third</li></ol><table><tr><td colspan="2" background="/y">Cell</td></tr></table>
      <p><a href="https://cats.example/rules" onclick="window.ran = 'link'" target="_self">A site</a> <a href="mailto:luna@cats.example">Luna</a> <a href="/everyone">Here</a>
      <a href=" java\nscript:window.ran = 'js'">One</a> <a href="JaVaScRiPt:window.ran = 'js'">Two</a> <a href="data:text/html,x">Three</a> <a href="#part">Four</a></p>
      <math><mtext><table><mglyph><style><img src=x onerror="window.ran = 'math'"></style></mglyph></table></mtext></math><noscript><p title="</noscript><img src=x onerror=window.ran='noscript'>"></noscript></main></body></html>`);
    await button(page, 'Make an account').click();
    await page.getByText("By making an account you agree to this server's Terms of Service.").waitFor();
    await button(page, 'Terms of Service').click();
    await text.getByRole('heading', { name: 'Rules of the burrow' }).waitFor();
    await text.getByText('Be kind to cats.').waitFor();
    await shot(page, 'terms-own');
    const held = await text.evaluate((all) => [...all.querySelectorAll('*')].map((one) => [one.localName, ...[...one.attributes].map(({ name, value }) => `${name}=${value}`)].join(' ')));
    const leads = (to) => `a href=${to} target=_blank rel=noopener noreferrer nofollow`;
    assert.deepEqual(held, ['h1', 'p', 'strong', 'ol start=3', 'li', 'table', 'tbody', 'tr', 'td colspan=2', 'p', leads('https://cats.example/rules'), leads('mailto:luna@cats.example'), leads(`${origin}/everyone`), 'a', 'a', 'a', 'a'], 'its words in our own elements, and nothing else');
    const words = await text.innerText();
    assert(!/Not this|Nor this|ran|drawn|Sign in again|color/.test(words), words);
    await text.getByRole('heading').hover();
    await text.getByText('Two').click();
    await text.getByText('One').click();
    assert.equal(await page.evaluate(() => window.ran), undefined, 'nothing in it ran');
    assert.equal(page.url(), `${origin}/`);

    // The page itself, which may look as it likes and still runs nothing.
    const [tab] = await Promise.all([page.waitForEvent('popup'), window.getByRole('link', { name: 'Open them as a page' }).click()]);
    await tab.waitForLoadState();
    assert.equal(new URL(tab.url()).pathname, '/terms.html');
    assert.equal(await tab.evaluate(() => window.ran), undefined, 'nor there');
    await tab.close();
    await closed();

    // Reading without an account, on a phone.
    const reader = await device('reader', phone);
    await reader.goto(`${origin}/everyone`);
    await button(reader, 'Terms').click();
    await reader.getByRole('dialog', { name: 'Terms of Service' }).getByText('Be kind to cats.').waitFor();
    await shot(reader, 'terms-phone');
    await button(reader, 'Close').click();
    await button(reader, 'Join Purrlor').waitFor();
    await shot(reader, 'terms-reader');

    // Someone with one, and the server's admin.
    const luna = await signUp('lungwort');
    await you(luna, 'Terms of Service');
    const hers = luna.getByRole('dialog', { name: 'Terms of Service' });
    await hers.getByText('Be kind to cats.').waitFor();
    await luna.keyboard.press('Escape');
    await hers.waitFor({ state: 'detached' });
    sql("update accounts set admin = true where name = 'lungwort'");
    await luna.goto(`${origin}/admin`);
    await luna.getByRole('listitem').filter({ hasText: 'Terms of Service' }).getByText('In custom/terms.html on the server', { exact: true }).waitFor();
    await shot(luna, 'terms-admin');
  },

  /** POLLS: making one, voting, results that show only once it ended. */
  async polls() {
    const mochi = await signUp('speedwell');
    await makeSpace(mochi, 'Pantry');
    const link = await invite(mochi);
    const pepper = await signUp('fleabane', phone);
    await joinOnPhone(pepper, link);

    await button(mochi, 'Create a poll').click();
    const window = mochi.getByRole('dialog', { name: 'Create poll' });
    await window.getByRole('button', { name: 'Create poll' }).click();
    await window.getByText('Add a question').waitFor();
    await window.getByLabel('Question').fill('Which snack?');
    await window.getByLabel('Answer 1', { exact: true }).fill('Tuna');
    await window.getByRole('button', { name: 'Create poll' }).click();
    await window.getByText('Add at least 2 answers').waitFor();
    await window.getByLabel('Answer 2', { exact: true }).fill('Chicken');
    await window.getByRole('button', { name: 'Add answer' }).click();
    await window.getByLabel('Answer 3', { exact: true }).fill('Cheese');
    await window.getByRole('button', { name: 'Remove answer 3' }).click();
    await window.getByRole('button', { name: 'Create poll' }).click();
    await window.waitFor({ state: 'detached' });

    const card = pepper.getByRole('group', { name: 'Poll: Which snack?' });
    await card.getByRole('button', { name: /Tuna/ }).click();
    await card.getByText('1 person voted').waitFor();
    await mochi.getByRole('group', { name: 'Poll: Which snack?' }).getByRole('button', { name: /Tuna.*1 · 100%/ }).waitFor();
    await card.getByRole('button', { name: /Chicken/ }).click();
    await card.getByRole('button', { name: /Chicken.*1 · 100%/ }).waitFor();
    assert.equal(await card.getByRole('button', { name: /Chicken/ }).getAttribute('aria-pressed'), 'true');
    assert.equal(await card.getByRole('button', { name: 'End poll' }).count(), 0, "not theirs to end");
    await card.getByRole('button', { name: 'Who voted' }).click();
    await pepper.getByRole('dialog', { name: 'Who voted' }).getByText('fleabane').waitFor();
    await pepper.keyboard.press('Escape');
    await shot(pepper, 'polls-phone');

    // Several answers, and nobody sees the count until it is over.
    await button(mochi, 'Create a poll').click();
    await window.getByLabel('Question').fill('Which beds?');
    await window.getByLabel('Answer 1', { exact: true }).fill('Box');
    await window.getByLabel('Answer 2', { exact: true }).fill('Basket');
    await window.getByRole('switch', { name: 'Hide votes until the poll ends' }).click();
    await window.getByRole('switch', { name: 'Allow multiple answers' }).click();
    await window.getByRole('button', { name: 'Create poll' }).click();
    const secret = pepper.getByRole('group', { name: 'Poll: Which beds?' });
    await secret.getByRole('button', { name: /Box/ }).click();
    await secret.getByRole('button', { name: /Basket/ }).click();
    await secret.getByRole('button', { name: 'Vote', exact: true }).click();
    await secret.getByText('1 person voted').waitFor();
    await secret.getByText('Votes hidden until the poll ends').waitFor();
    const mine = mochi.getByRole('group', { name: 'Poll: Which beds?' });
    await mine.getByText('1 person voted').waitFor();
    assert.equal(await mine.locator('.tally, .share').count(), 0, 'nothing of the result is in the page');
    assert.equal(await mine.getByRole('button', { name: 'Who voted' }).count(), 0);
    await shot(mochi, 'polls-hidden');
    await mine.getByRole('button', { name: 'End poll' }).click();
    await mochi.getByRole('dialog', { name: 'End this poll?' }).getByRole('button', { name: 'End poll' }).click();
    await secret.getByText('Ended').waitFor();
    await secret.getByRole('button', { name: /Box.*1 · 100%/ }).waitFor();
    assert.equal(await secret.getByRole('button', { name: /Box/ }).isDisabled(), true);
    await shot(mochi, 'polls-ended');
  },

  /** MODERATION: reports, words that can't be said, and names in a Space. */
  async moderation() {
    const mochi = await signUp('toadflax');
    await makeSpace(mochi, 'Barn');
    const link = await invite(mochi);
    const pepper = await signUp('betony', phone);
    await joinOnPhone(pepper, link);

    // A nickname of one's own, and someone's that the owner gives.
    await mochi.getByRole('complementary', { name: 'Members' }).getByRole('button', { name: /betony/ }).click();
    const card = mochi.getByRole('dialog', { name: 'betony' });
    await card.getByLabel('Nickname in this Space').fill('Whiskers');
    await card.getByRole('button', { name: 'Save the nickname' }).click();
    await mochi.getByRole('dialog', { name: 'Whiskers' }).waitFor();
    await mochi.keyboard.press('Escape');
    await sayOnPhone(pepper, 'The hay is fine');
    await message(mochi, 'The hay is fine').getByRole('button', { name: 'Whiskers' }).waitFor();
    await mochi.getByRole('complementary', { name: 'Members' }).getByText('Whiskers').waitFor();
    await mochi.locator('.composer textarea').fill('@Whisk');
    await mochi.getByRole('option', { name: /@betony/ }).waitFor();
    await mochi.locator('.composer textarea').fill('');
    // A member can change their own, and not another's.
    await message(pepper, 'The hay is fine').getByRole('button', { name: 'Whiskers' }).click();
    await pepper.getByRole('dialog', { name: 'Whiskers' }).getByLabel('Your nickname in this Space').waitFor();
    await pepper.keyboard.press('Escape');

    // Words that can't be said.
    await mochi.locator('.channels .title').click();
    await mochi.getByRole('tab', { name: 'Blocked words' }).click();
    await mochi.getByLabel('Blocked words', { exact: true }).fill('fleas\nwet dog');
    await mochi.getByRole('button', { name: 'Save', exact: true }).click();
    await mochi.getByText('Saved.').waitFor();
    await mochi.keyboard.press('Escape');
    await sayOnPhone(pepper, 'I have Fleas today');
    await pepper.getByText("“fleas” isn't allowed here.").waitFor();
    await shot(pepper, 'moderation-phone-word');
    await button(pepper, 'Change it').click();
    await eventually(async () => (await pepper.locator('.composer textarea').inputValue()) === 'I have Fleas today', 'it is back in the box');
    await sayOnPhone(pepper, 'I have none today');
    await seen(mochi, 'I have none today');
    // An edit too.
    await moreOf(pepper, 'I have none today');
    await pepper.getByRole('dialog', { name: 'This message' }).getByRole('button', { name: 'Edit' }).click();
    await pepper.getByRole('textbox', { name: 'Edit the message' }).fill('I smell like a wet dog');
    await button(pepper, 'Save').click();
    await button(pepper, 'Change it').click();
    await eventually(async () => (await pepper.getByRole('textbox', { name: 'Edit the message' }).inputValue()) === 'I smell like a wet dog', 'open again with what was refused');
    await button(pepper, 'Cancel').click();
    assert.equal(sql("select count(*) from messages where text ilike '%wet dog%'"), '0');
    // A poll with it keeps its window.
    await button(pepper, 'Create a poll').click();
    const poll = pepper.getByRole('dialog', { name: 'Create poll' });
    await poll.getByLabel('Question').fill('Which pest?');
    await poll.getByLabel('Answer 1', { exact: true }).fill('fleas');
    await poll.getByLabel('Answer 2', { exact: true }).fill('mice');
    await poll.getByRole('button', { name: 'Create poll' }).click();
    await poll.getByText("“fleas” isn't allowed here.").waitFor();
    assert.equal(await poll.getByLabel('Answer 2', { exact: true }).inputValue(), 'mice');
    await pepper.keyboard.press('Escape');

    // Reports: a member tells, and only who reviews sees them.
    await say(mochi, 'Buy my magic beans');
    await seen(pepper, 'Buy my magic beans');
    assert.equal(await button(pepper, 'Reports').count(), 0);
    await moreOf(pepper, 'Buy my magic beans');
    await pepper.getByRole('dialog', { name: 'This message' }).getByRole('button', { name: 'Report' }).click();
    const report = pepper.getByRole('dialog', { name: 'Report' });
    await report.getByLabel(/Why/).fill('It is an advert');
    await shot(pepper, 'moderation-phone-report');
    await report.getByRole('button', { name: 'Send report' }).click();
    await pepper.getByText('Reported. Thank you.').waitFor();
    const space = mochi.url().split('/')[4];
    await pepper.goto(`${origin}/s/${space}/reports`);
    await pepper.getByText("You aren't allowed to do that.").waitFor();
    assert.equal(await pepper.getByText('It is an advert').count(), 0);

    await button(mochi, 'Reports').click();
    const reports = mochi.getByRole('list', { name: 'Reports' });
    await reports.getByText('It is an advert').waitFor();
    await reports.getByText('#general · Barn').waitFor();
    await shot(mochi, 'moderation-reports');
    await button(mochi, 'Go to message').click();
    await mochi.locator('.row.found .text', { hasText: 'Buy my magic beans' }).waitFor();
    await button(mochi, 'Reports').click();
    await button(mochi, 'Delete message').click();
    await mochi.getByRole('dialog', { name: 'Delete this message?' }).getByRole('button', { name: 'Delete it' }).click();
    await mochi.getByText('Nothing to review.').waitFor();
    await button(mochi, 'Resolved').click();
    await reports.getByText(/The message was deleted by toadflax/).waitFor();
    await eventually(() => sql(`select outcome from reports where space = '${space}'`) === 'deleted', 'noted');

    // The server's admin sees what is about no Space, at /reports, on a phone too.
    sql("update accounts set admin = true where name = 'toadflax'");
    await pepper.goto(`${origin}/s/${space}`);
    await pepper.getByRole('button', { name: /^general/ }).click();
    await button(pepper, 'Members').click();
    await pepper.getByRole('complementary', { name: 'Members' }).getByRole('button', { name: /toadflax/ }).click();
    await pepper.getByRole('dialog', { name: 'toadflax' }).getByRole('button', { name: 'Report toadflax' }).click();
    await report.getByRole('button', { name: 'Send report' }).click();
    await pepper.getByText('Reported. Thank you.').waitFor();
    await mochi.goto(`${origin}/s/${space}`);
    await you(mochi, 'Settings');
    await mochi.getByRole('link', { name: 'Server admin' }).click();
    await mochi.waitForURL(`${origin}/admin`);
    await button(mochi, 'Reports').click();
    await mochi.waitForURL(`${origin}/reports`);
    // Other stories' reports may be there too.
    const about = reports.getByRole('listitem').filter({ hasText: 'a profile' });
    await about.getByRole('button', { name: 'Dismiss', exact: true }).click();
    await about.waitFor({ state: 'detached' });
  },

  /** Emotes for everyone, badges and bug reports: what people do with them, and what admins do. */
  async everyone() {
    const larch = await signUp('larch');
    sql("update accounts set admin = true where name = 'larch'");
    await makeSpace(larch, 'Ridge');
    const link = await invite(larch);
    const aspen = await signUp('aspen', phone);
    await joinOnPhone(aspen, link);

    // Someone shares an emote, and it can be used at once.
    const channel = aspen.url();
    await aspen.goto(origin);
    await you(aspen, 'Settings');
    await aspen.getByRole('tab', { name: 'Emotes' }).click();
    const chooser = aspen.waitForEvent('filechooser');
    await button(aspen, 'Choose a picture').click();
    await (await chooser).setFiles({ name: 'rustle.png', mimeType: 'image/png', buffer: png(64, 64) });
    await button(aspen, 'Add the emote').click();
    await aspen.getByRole('list', { name: 'Emotes you share' }).getByText(':rustle:').waitFor();
    await shot(aspen, 'everyone-share');
    // What is known is put away a moment later.
    await wait(1500);
    await aspen.goto(channel);
    await sayOnPhone(aspen, 'Hear me :rustle:');
    await message(larch, 'Hear me').locator('.emote img').waitFor();
    await message(aspen, 'Hear me').locator('.emote img').waitFor();

    // An admin makes a badge and gives it.
    await larch.goto(`${origin}/admin/badges`);
    await field(larch, 'New badge').fill('TREE');
    await button(larch, 'Make the badge').click();
    const badge = larch.getByRole('listitem', { name: 'TREE' });
    await badge.getByLabel('Give it to').fill('aspen');
    await badge.getByLabel('Give it to').press('Enter');
    await button(badge, 'Take TREE back from aspen').waitFor();
    await shot(larch, 'everyone-badges');
    await larch.goto(channel);
    await larch.locator('.line .badge', { hasText: 'TREE' }).first().waitFor();
    await larch.getByRole('complementary', { name: 'Members' }).locator('.badge', { hasText: 'TREE' }).waitFor();
    await shot(larch, 'everyone-chat');

    // Who has it chooses whether to wear it.
    await aspen.goto(`${origin}/u/aspen`);
    await button(aspen, 'Edit profile').click();
    await button(aspen, "Don't wear TREE").click();
    await button(aspen, 'Wear TREE').waitFor();
    await aspen.locator('.own-badges').scrollIntoViewIfNeeded();
    await shot(aspen, 'everyone-own-badges');
    await button(aspen, 'Wear TREE').click();
    await button(aspen, "Don't wear TREE").waitFor();

    // A bug report goes to the admins, and never into the channel.
    await say(larch, '!bug');
    await larch.getByText('Write it as !bug project what is wrong.').waitFor();
    await larch.locator('.composer textarea').fill('');
    await say(larch, '!bug purrlor The leaves fall off');
    await larch.getByText('Bug report sent to the admins, filed under purrlor.').waitFor();
    assert.equal(await larch.locator('.line', { hasText: 'The leaves' }).count(), 0);
    await larch.goto(`${origin}/admin/bugs`);
    const bug = larch.locator('.bugs li', { hasText: 'The leaves fall off' });
    await bug.getByText('Ridge, browser').waitFor();
    await shot(larch, 'everyone-bugs');
    await button(bug, 'Resolve').click();
    await larch.getByRole('dialog').getByLabel(/^Why/).fill('It is autumn');
    await button(larch.getByRole('dialog'), 'Resolved').click();
    await bug.waitFor({ state: 'detached' });
    await larch.getByLabel('Only open ones').click();
    await bug.getByText('It is autumn').waitFor();

    // And an admin hides an emote, for everyone.
    await larch.goto(`${origin}/admin/emotes`);
    await button(larch, 'Hide rustle').click();
    await button(larch, 'Show rustle').waitFor();
    await shot(larch, 'everyone-emotes');
    await aspen.goto(origin);
    await you(aspen, 'Settings');
    await aspen.getByRole('tab', { name: 'Emotes' }).click();
    await aspen.getByText('You share 0 of 50.').waitFor();
  },

  /** Who sees a post: people who are signed in and nobody else, and what a Space shows to people who aren't in it. A warning
   *  in one's own words, threads that tell whoever wrote in them, and someone who looks after the shared emotes. */
  async remarks() {
    const mochi = await signUp('orchid');
    const pepper = await signUp('oregano');
    await mochi.goto(`${origin}/everyone`);
    await write(mochi, 'Which hat is best?');
    await post(mochi, 'Which hat is best?').waitFor();
    await eventually(() => sql("select count(*) from posts where text = 'Which hat is best?'") === '1', 'posted');
    const path = `/p/${sql("select id from posts where text = 'Which hat is best?'")}`;
    await pepper.goto(`${origin}${path}`);
    await pepper.getByPlaceholder('Write a comment').fill('The **green** one');
    await pepper.getByPlaceholder('Write a comment').press('Enter');
    const comment = (page) => page.locator('.comment', { hasText: 'The green one' });
    await eventually(() => sql("select count(*) from comments where text = 'The **green** one'") === '1', 'commented');

    // A comment is reposted like a post is.
    await mochi.goto(`${origin}${path}`);
    await comment(mochi).getByRole('button', { name: 'Repost the comment' }).click();
    await button(mochi, 'Repost now').click();
    await comment(mochi).getByRole('button', { name: 'Repost the comment, 1' }).waitFor();
    await eventually(() => sql("select reposts from comments where text = 'The **green** one'") === '1', 'counted');
    await mochi.goto(`${origin}/u/orchid`);
    const shared = mochi.getByRole('article', { name: 'Repost by orchid' });
    await shared.getByText('The green one').waitFor();
    await shared.getByRole('link', { name: 'Comment on a post by orchid' }).waitFor();
    await shot(mochi, 'remark-bare');
    await shared.getByRole('button', { name: 'Like', exact: true }).click();
    await eventually(() => sql("select likes from comments where text = 'The **green** one'") === '1', 'liked from there');
    await shared.getByRole('button', { name: 'Like, 1' }).waitFor();

    // With words of one's own, and from where it is shared.
    await shared.getByRole('button', { name: 'Repost the comment, 1' }).click();
    await button(mochi, 'Repost with your words').click();
    await mochi.getByRole('dialog').locator('.quoted-post', { hasText: 'The green one' }).waitFor();
    await mochi.getByRole('textbox', { name: 'Add your words' }).fill('Green it is');
    await mochi.getByRole('dialog').getByRole('button', { name: 'Post', exact: true }).click();
    await post(mochi, 'Green it is').locator('.quoted-post', { hasText: 'The green one' }).waitFor();
    await shot(mochi, 'remark-quote');

    // Taken back, with what it counted, without loading anything again.
    await shared.getByRole('button', { name: 'Repost the comment, 2' }).click();
    await button(mochi, 'Take back your repost').click();
    await shared.waitFor({ state: 'detached' });
    await eventually(() => sql("select reposts from comments where text = 'The **green** one'") === '1', 'taken back');
    await post(mochi, 'Green it is').getByRole('link', { name: 'Comment on a post by orchid' }).click();
    await mochi.waitForURL(`${origin}${path}`);
    await comment(mochi).getByRole('button', { name: 'Repost the comment, 1' }).waitFor();

    // The comment goes, and what was said about it stays.
    await comment(pepper).getByRole('button', { name: 'Comment', exact: true }).click();
    await button(pepper, 'Delete').click();
    await button(pepper, 'Delete it').click();
    await eventually(() => sql("select count(*) from comments where text = 'The **green** one'") === '0', 'deleted');
    await mochi.goto(`${origin}/u/orchid`);
    await mochi.reload();
    await post(mochi, 'Green it is').getByText("What it shared isn't there any more").waitFor();
  },
  /** What is beside the feed, looking for posts while typing, one's own in a Space, and the pictures of a profile. */
  async beside() {
    const osier = await signUp('osier');
    await makeSpace(osier, 'Osier bed');
    const link = await invite(osier);
    const orache = await signUp('osage');
    await join_(orache, link);
    await orache.goto(`${origin}/following`);
    const spaces = orache.getByRole('navigation', { name: 'Posts in your Spaces' });
    await spaces.getByRole('button', { name: 'Osier bed', exact: true }).waitFor();
    await osier.goto(`${origin}/following`);
    await osier.getByRole('navigation', { name: 'Posts in your Spaces' }).getByRole('button', { name: /^Osier bed/ }).click();
    await write(osier, 'Cut the osiers today');
    await post(osier, 'Cut the osiers').waitFor();
    // Whoever reads their own feed sees that there is something new over there.
    await spaces.getByRole('button', { name: 'Osier bed, new posts' }).waitFor();
    await shot(orache, 'beside-new');
    await spaces.getByRole('button', { name: 'Osier bed, new posts' }).click();
    await post(orache, 'Cut the osiers').waitFor();
    await write(orache, 'I made a basket of them');
    await post(orache, 'I made a basket').waitFor();
    await button(orache, 'Yours').click();
    await post(orache, 'Cut the osiers').waitFor({ state: 'detached' });
    await post(orache, 'I made a basket').waitFor();
    await shot(orache, 'beside-yours');
    await button(orache, 'Everyone').click();
    await post(orache, 'Cut the osiers').waitFor();
    await orache.goto(`${origin}/following`);
    await spaces.getByRole('button', { name: 'Osier bed', exact: true }).waitFor();

    // Found while it is typed, in one's own feed or everywhere, and one step back is where they were.
    await osier.goto(`${origin}/everyone`);
    await write(osier, 'Willow weaving for all', 'Everyone');
    await post(osier, 'Willow weaving').waitFor();
    const box = orache.getByRole('searchbox', { name: 'Search posts' });
    await box.pressSequentially('willow weav', { delay: 40 });
    await orache.getByText('Nobody you follow has posted that.').waitFor();
    await button(orache, 'Everyone').click();
    await post(orache, 'Willow weaving').waitFor();
    await orache.getByText('Posts with “willow weav” · 1 found').waitFor();
    await shot(orache, 'beside-found');
    await box.press('End');
    await box.pressSequentially('ing');
    await orache.waitForURL(`${origin}/search/willow%20weaving`);
    assert.equal(await box.inputValue(), 'willow weaving');
    await orache.goBack();
    await orache.waitForURL(`${origin}/following`);
    await eventually(async () => (await box.inputValue()) === '', 'and the box is empty');
    await box.fill('willow');
    await orache.waitForURL(`${origin}/search/willow`);
    await box.press('Escape');
    await orache.waitForURL(/(following|everyone)$/);

    // One's own profile has the box to write in, and its pictures are tiles that open the post.
    await osier.goto(`${origin}/u/osier`);
    await write(osier, 'From my own page', 'Everyone');
    await post(osier, 'From my own page').waitFor();
    for (const [name, text] of [['one.png', 'A basket'], ['two.png', 'Another basket']]) {
      await choose(osier, 'Add pictures or videos', { name, mimeType: 'image/png', buffer: png(600, 315) });
      await osier.locator('.chosen li small').waitFor();
      await write(osier, text, 'Everyone');
      await post(osier, text).waitFor();
    }
    // A video in a post goes on from the beginning, stops when it is scrolled away, and can be saved.
    await choose(osier, 'Add pictures or videos', await clip('weaving', 3));
    await osier.locator('.chosen li small').waitFor();
    await write(osier, 'How it is done', 'Everyone');
    const video = post(osier, 'How it is done').locator('.files video');
    await video.waitFor();
    assert.match(await post(osier, 'How it is done').getByRole('link', { name: /^Save weaving/ }).getAttribute('href'), /name=weaving/);
    await osier.setViewportSize({ width: 1000, height: 420 });
    await video.scrollIntoViewIfNeeded();
    await video.evaluate((video) => ((video.muted = true), video.play()));
    await eventually(() => video.evaluate((video) => video.loop && !video.paused), 'it plays');
    await shot(osier, 'beside-video');
    await osier.locator('.feed').evaluate((feed) => (feed.scrollTop = 0));
    await eventually(() => video.evaluate((video) => video.paused), 'and stops out of sight');
    await osier.setViewportSize({ width: 1280, height: 800 });
    await osier.getByRole('button', { name: 'Pictures' }).or(osier.getByRole('tab', { name: 'Pictures' })).or(osier.getByRole('link', { name: 'Pictures' })).first().click();
    await eventually(async () => await osier.locator('.pictured img').count() === 2 && await osier.locator('.pictured video').count() === 1, 'two pictures and a video');
    const [wide, high] = await osier.locator('.pictured').first().evaluate((tile) => [tile.offsetWidth, tile.offsetHeight]);
    assert(Math.abs(wide - high) < 2 && wide > 100, `a square: ${wide} by ${high}`);
    await shot(osier, 'beside-pictures');
    await osier.getByRole('link', { name: 'Another basket' }).click();
    await osier.waitForURL(/\/p\//);

    // Pressing the words of a post opens it, and selecting them doesn't.
    await orache.goto(`${origin}/u/osier`);
    const words = post(orache, 'From my own page').getByText('From my own page');
    const at = await words.boundingBox();
    await orache.mouse.move(at.x + 4, at.y + 8);
    await orache.mouse.down();
    await orache.mouse.move(at.x + 90, at.y + 8, { steps: 5 });
    await orache.mouse.up();
    await wait(200);
    assert.equal(new URL(orache.url()).pathname, '/u/osier');
    await words.click();
    await orache.waitForURL(/\/p\//);
  },
  async audiences() {
    const quill = await signUp('quillwort');
    await makeSpace(quill, 'Quay');
    const link = await invite(quill);
    const member = await signUp('quamash');
    await join_(member, link);
    const outside = await signUp('quassia');
    const visitor = await device('a visitor');
    const more = async (page, text, what) => {
      await post(page, text).getByRole('button', { name: 'More', exact: true }).click();
      await page.getByRole('group', { name: 'More' }).getByRole('button', { name: what, exact: true }).click();
    };
    const id = (text) => sql(`select id from posts where text = '${text}'`);

    // For people who are signed in: the others are told nothing of it, not even by its address.
    await quill.goto(`${origin}/everyone`);
    await quill.locator('.column > .writer').getByLabel('Who sees it').selectOption({ label: 'People who are signed in' });
    await quill.getByText('Not for the rest of the web.').waitFor();
    await shot(quill, 'audience-signed-in');
    await write(quill, 'Quay news for those with an account');
    await write(quill, 'Quay news for the whole web', 'Everyone');
    await eventually(() => id('Quay news for the whole web'), 'posted');
    await outside.goto(`${origin}/everyone`);
    await reach(outside, 'Quay news for those with an account');
    await visitor.goto(`${origin}/feed`);
    await reach(visitor, 'Quay news for the whole web');
    assert.equal(await visitor.getByText('Quay news for those with an account').count(), 0);
    await visitor.goto(`${origin}/p/${id('Quay news for those with an account')}`);
    await visitor.getByRole('heading', { name: 'Sign in to see this page' }).waitFor();

    // A warning takes the place of everything behind it, also in notifications. Begun without words it isn't sent.
    const writer = quill.locator('.column > .writer');
    await button(writer, 'Content warning').click();
    await writer.locator('textarea').fill('The ferry sinks @quassia');
    await button(writer, 'Post').click();
    await wait(300);
    assert.equal(id('The ferry sinks @quassia'), '');
    await field(writer, 'What you warn of').fill('how the film ends');
    await shot(quill, 'warning-written');
    await button(writer, 'Post').click();
    await eventually(() => id('The ferry sinks @quassia'), 'posted with its warning');
    await outside.goto(`${origin}/p/${id('The ferry sinks @quassia')}`);
    const plate = outside.getByRole('button', { name: /Content warning: how the film ends/ });
    await plate.waitFor();
    assert(!(await outside.locator('body').innerText()).includes('ferry'), 'nothing of it is in the page');
    await shot(outside, 'warning-covered');
    await plate.click();
    await post(outside, 'The ferry sinks').waitFor();
    await button(outside, 'CW. Cover it again').click();
    await plate.waitFor();
    await outside.goto(`${origin}/activity`);
    await outside.getByText('mentioned you').first().waitFor();
    assert(!(await outside.locator('main').innerText()).includes('ferry'), 'nor among what others did');

    // A Space keeps its posts to itself until its managers say otherwise, and what was there then stays inside.
    const space = sql("select id from spaces where name = 'Quay'");
    await quill.goto(`${origin}/everyone`);
    await write(quill, 'Only the Quay hears this', 'Quay');
    await quill.goto(`${origin}/s/${space}/${sql(`select id from channels where space = '${space}' and name = 'general'`)}`);
    await quill.locator('.channels .title').click();
    const settings = quill.getByRole('dialog');
    const shows = settings.getByRole('switch', { name: /^Show its posts to people who aren't in it/ });
    assert.equal(await shows.count(), 0, 'nobody may join it yet');
    await settings.getByLabel(/^Anyone may join/).click();
    await button(settings, 'Save').click();
    await shows.click();
    await eventually(() => sql(`select open_posts from spaces where id = '${space}'`) === 't', 'open');
    await shot(quill, 'space-open');
    await quill.goto(`${origin}/everyone`);
    await write(quill, 'The Quay is open', 'Quay');
    await eventually(() => id('The Quay is open'), 'posted there');

    // Someone who isn't in it finds the Space, follows it, and reads what it shows.
    await outside.goto(origin);
    await button(outside, 'Home').click();
    const tile = outside.locator('.to-join', { hasText: 'Quay' });
    await button(tile, 'Add to your feed').click();
    await button(tile, 'In your feed').waitFor();
    await shot(outside, 'space-followed');
    await outside.goto(`${origin}/following`);
    await reach(outside, 'The Quay is open');
    await post(outside, 'The Quay is open').getByText('Quay, and people who are signed in').waitFor();
    assert.equal(await outside.getByText('Only the Quay hears this').count(), 0);
    assert(await post(outside, 'The Quay is open').getByRole('button', { name: /^Like/ }).isDisabled(), 'only members like it');
    await shot(outside, 'space-post-outside');
    await outside.goto(`${origin}/p/${id('The Quay is open')}`);
    await outside.getByText('Only people who are in the Space can comment.').waitFor();
    await visitor.goto(`${origin}/p/${id('The Quay is open')}`);
    await visitor.getByRole('heading', { name: 'Sign in to see this page' }).waitFor();
    await outside.goto(`${origin}/following`);
    await more(outside, 'The Quay is open', 'Stop following Quay');
    await eventually(() => sql(`select count(*) from space_follows f join accounts a on a.id = f.account where a.name = 'quassia'`) === '0', 'followed no more');

    // Whoever wrote in a thread hears of the next answer in it.
    const open = id('The Quay is open');
    const first = sql(`insert into comments (id, post, n, account, at, text) select gen_random_uuid(), '${open}', 1, id, 1, 'Ahoy' from accounts where name = 'quamash' returning id`).split('\n')[0];
    sql(`insert into comments (id, post, n, account, at, text, reply) select gen_random_uuid(), '${open}', 2, id, 2, 'Ahoy to you', '${first}' from accounts where name = 'quillwort'`);
    const third = await signUp('oxalis');
    await join_(third, link);
    await third.goto(`${origin}/p/${open}`);
    await button(third.locator('.comment', { hasText: 'Ahoy to you' }), 'Answer quillwort').click();
    const box = third.locator('.writer', { hasText: 'Answering quillwort' });
    await box.locator('textarea').fill('Three cheers');
    await button(box, 'Send').click();
    await member.goto(`${origin}/activity`);
    await member.getByText('answered in a thread you’re in').waitFor();

    // Someone an admin lets look after the emotes does it in their settings.
    sql("update accounts set admin = true where name = 'quillwort'");
    sql(`insert into server_emotes (id, account, by, name, media, used, at) select gen_random_uuid(), a.id, '@quassia:' || '${new URL(origin).hostname}', 'quack', repeat('a', 64), 'both', 1 from accounts a where a.name = 'quassia'`);
    await quill.goto(`${origin}/admin/emotes`);
    await field(quill, 'Their name').fill('quamash');
    await button(quill, 'Let them look after the emotes').click();
    await button(quill, 'quamash no longer looks after them').waitFor();
    await shot(quill, 'emotes-keepers');
    await member.goto(origin);
    await you(member, 'Settings');
    await member.getByRole('tab', { name: 'Emotes' }).click();
    await button(member, 'Remove all emotes of quassia').click();
    await shot(member, 'emotes-kept');
    await button(member.getByRole('dialog', { name: /Remove all emotes of/ }), 'Remove all').click();
    await eventually(() => sql("select count(*) from server_emotes where name = 'quack'") === '0', 'all of them are gone');
  },

  /** What is NOT SAFE FOR WORK: marked by whoever wrote it, by a moderator, or by someone for themselves, and posts that are hidden. */
  /** What goes wrong in a browser reaches the admin, who also takes a file down, gives it back, and deletes it. */
  async health() {
    const boss = await signUp('sainfoin');
    sql("update accounts set admin = true where name = 'sainfoin'");
    const page = await signUp('dropwort');
    await page.goto(`${origin}/everyone`);
    await choose(page, 'Add pictures or videos', { name: 'b.png', mimeType: 'image/png', buffer: png(333, 111) });
    await page.locator('.chosen li small').waitFor();
    await write(page, 'A stolen picture', 'Everyone');
    await post(page, 'A stolen picture').locator('.files img').waitFor();
    const address = await post(page, 'A stolen picture').locator('.files img').evaluate((image) => image.src);

    // The same one twice is told once, and noise and what isn't this site's not at all.
    const trip = (message) => page.evaluate((message) => new Promise((done) => setTimeout(() => {
      setTimeout(done, 50);
      throw new Error(message);
    })), message);
    await page.goto(`${origin}/u/dropwort`);
    await post(page, 'A stolen picture').waitFor();
    meant.add('dropwort');
    await trip('dropwort tripped over 12 cats');
    await trip('dropwort tripped over 12 cats');
    await trip('Failed to fetch');
    await page.evaluate(() => void Promise.reject(new TypeError('dropwort promised')));
    await page.evaluate(() => console.error("panicked at app/src/dropwort.rs:1:2:\ndropwort panics\n\nStack:\n\nError\n at x"));
    await trip('unreachable');
    const told = () => sql("select message || '|' || place || '|' || count from errors where message like '%dropwort%' or message like '%unreachable%' or message like '%fetch%' order by 1");
    await eventually(() => told().split('\n').length === 3, 'three are told');
    assert.deepEqual(told().split('\n'), ['Error: dropwort tripped over 12 cats|/u/:id|1', 'Panic: panicked at app/src/dropwort.rs:1:2: dropwort panics|/u/:id|1', 'TypeError: dropwort promised|/u/:id|1']);
    assert.notEqual(sql("select version from errors where message like '%promised%'"), '');

    // Whoever doesn't want that turns it off, also for the next time.
    await you(page, 'Settings');
    await page.getByRole('tab', { name: 'Your data' }).click();
    const wanted = page.getByRole('switch', { name: 'Tell this server about errors' });
    await wanted.click();
    await wait(1500);
    await page.goto(`${origin}/u/dropwort`);
    await post(page, 'A stolen picture').waitFor();
    await trip('dropwort says nothing');
    await wait(300);
    assert.equal(sql("select count(*) from errors where message like '%says nothing%'"), '0');

    await boss.goto(`${origin}/admin/health`);
    const errors = boss.getByRole('region', { name: 'Errors' });
    await errors.getByRole('listitem').filter({ hasText: 'dropwort promised' }).waitFor();
    await boss.getByText(/requests: \d+/).waitFor();
    await shot(boss, 'health');
    await button(boss, 'Forget them').click();
    await boss.getByRole('dialog', { name: 'Forget these errors?' }).getByRole('button', { name: 'Forget them' }).click();
    await errors.getByRole('listitem').filter({ hasText: 'dropwort promised' }).waitFor({ state: 'detached' });

    // Taken down by its address, and everyone sees it gone.
    await button(boss, 'Files').click();
    await boss.waitForURL(`${origin}/admin/files`);
    const gone = async () => (await fetch(address)).status;
    assert.equal(await gone(), 200);
    await field(boss, 'Address of the file').fill(address);
    await button(boss, 'Take down').click();
    const sure = boss.getByRole('dialog', { name: 'Take this file down?' });
    await sure.getByRole('textbox').fill('not theirs');
    await sure.getByRole('button', { name: 'Take down' }).click();
    const down = boss.getByRole('region', { name: 'Taken down' }).getByRole('listitem').filter({ hasText: 'not theirs' });
    await down.waitFor();
    assert.equal(await gone(), 404);
    await shot(boss, 'taken-down');
    await boss.setViewportSize({ width: 390, height: 800 });
    await shot(boss, 'taken-down-phone');
    assert(await boss.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'nothing sticks out');
    await down.getByRole('button', { name: 'Give it back' }).click();
    await down.waitFor({ state: 'detached' });
    assert.equal(await gone(), 200);
    await field(boss, 'Or whose files').fill('dropwort');
    await button(boss, 'Take down').click();
    await boss.getByRole('dialog', { name: 'Take down everything dropwort shows to everyone?' }).getByRole('button', { name: 'Take down' }).click();
    await button(boss, 'Delete these for good').click();
    await boss.getByRole('dialog', { name: 'Delete what is taken down?' }).getByRole('button', { name: 'Delete for good' }).click();
    await boss.getByText('deleted for good').waitFor();
    assert.equal(await gone(), 404);
  },

  // Who comes to the sign-in page sees what people post, and who used the old app in this browser finds what they chose there.
  async newcomers() {
    const junebug = await signUp('junebug');
    await makeSpace(junebug, 'Jungle');
    const space = new URL(junebug.url()).pathname.split('/')[2];
    sql(`insert into channels (id, space, name, position, kind) values (gen_random_uuid(), '${space}', 'Old things', 8, 'category');
      insert into channels (id, space, name, position, kind, parent) select gen_random_uuid(), space, 'attic', 9, 'text', id from channels where space = '${space}' and kind = 'category';
      update channels set nsfw = true where space = '${space}' and name = 'attic'`);
    const [category, attic] = ['Old things', 'attic'].map((name) => sql(`select id from channels where space = '${space}' and name = '${name}'`));
    await junebug.goto(`${origin}/everyone`);
    await write(junebug, 'Junebug berries are ripe', 'Everyone');
    await eventually(() => sql("select count(*) from posts where text = 'Junebug berries are ripe'") === '1', 'posted');

    const page = await device('junebug-again');
    // What the old app kept in this browser. Its rooms have other names here, which the server works out from theirs.
    await page.context().addInitScript(([space]) => {
      if (localStorage.getItem('nekous_density')) return;
      const had = {
        nekous_density: 'comfortable', nekous_ticker: 'off', nekous_mute_key: 'Ctrl+KeyM', nekous_ptt_enabled: 'true', nekous_ptt_key: 'Mouse4', nekous_member_list_hidden: 'true', nekous_listen_together_volume: '0.25',
        nekous_audio_settings: JSON.stringify({ messageSoundStyle: 'glass', messageSoundVolume: 0.2, messageSentSound: false, outputVolume: 0.5, noiseSuppression: false }),
        'nu.nsfwAccepted': '["!attic:old.example"]', 'nekous_collapsed_categories:!jungle:old.example': '["things"]',
      };
      for (const [name, text] of Object.entries(had)) localStorage.setItem(name, text);
    }, [space]);
    const asked = [];
    await page.route('**/api/v1/auth/brought', async (route) => {
      asked.push(...route.request().postDataJSON().things);
      const answer = await route.fetch();
      assert.equal((await answer.json()).length, 3);
      await route.fulfill({ json: [attic, space, category] });
    });
    // The form is there before the posts are, and stays where it is when they come.
    let go;
    const held = new Promise((done) => (go = done));
    await page.route('**/api/v1/public/feed', async (route) => {
      await held;
      await route.continue();
    });
    await page.goto(origin);
    await field(page, 'Name').fill('junebug');
    // Its card glides in first.
    await page.locator('.gate .card').evaluate((card) => Promise.all(card.getAnimations().map((one) => one.finished)).then(() => {}));
    const before = await field(page, 'Name').boundingBox();
    assert.equal(await page.locator('.newest').count(), 0);
    go();
    const newest = page.getByRole('region', { name: 'What people are posting' });
    await newest.locator('article.post', { hasText: 'Junebug berries are ripe' }).waitFor();
    assert.deepEqual(await field(page, 'Name').boundingBox(), before, 'the form stays');
    assert(await newest.locator('article.post').count() <= 8);
    await shot(page, 'newest-posts');
    await page.setViewportSize({ width: 360, height: 740 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
    await newest.getByRole('link', { name: 'See them all' }).scrollIntoViewIfNeeded();
    await shot(page, 'newest-posts-phone');
    await page.setViewportSize({ width: 1280, height: 800 });
    await newest.getByRole('link', { name: 'See them all' }).click();
    await page.getByRole('heading', { name: 'Public posts' }).waitFor();
    assert.equal(new URL(page.url()).pathname, '/everyone');
    await button(page, 'Sign in').first().click();
    assert.equal(await page.locator('.newest').count(), 0, 'not for whoever comes from there');

    await field(page, 'Name').fill('junebug');
    await field(page, 'Password').fill(password);
    await page.locator('button.main', { hasText: 'Sign in' }).click();
    await page.locator('.shell').waitFor();
    assert.deepEqual(asked, ['!attic:old.example', '!jungle:old.example', '!jungle:old.example category things']);
    await page.goto(`${origin}/s/${space}/${attic}`);
    await page.getByPlaceholder('Message #attic').waitFor();
    assert.equal(await page.locator('.nsfw-door').count(), 0, 'they had been asked there');
    await page.locator('.channels', { hasText: 'Old things' }).waitFor();
    await page.goto(`${origin}/s/${space}`);
    await page.getByPlaceholder('Message #general').waitFor();
    assert.equal(await page.locator('.channels').getByText('attic').count(), 0, 'folded');
    assert.equal(await button(page, 'Members').getAttribute('aria-pressed'), 'false');
    await you(page, 'Settings');
    await page.getByRole('tab', { name: 'Notifications' }).click();
    assert.equal(await page.getByRole('switch', { name: /Show what's new along the bottom/ }).isChecked(), false);
    await page.locator('.dialog select', { hasText: 'Marimba' }).waitFor();
    assert.equal(await page.locator('.dialog select', { hasText: 'Marimba' }).inputValue(), 'glass');
    await page.locator('.dialog select', { hasText: 'Marimba' }).selectOption('pop');
    await page.keyboard.press('Escape');
    // Once: what is chosen here from now on counts.
    await button(page, 'Members').click();
    await wait(1500);
    await page.reload();
    await page.getByPlaceholder('Message #general').waitFor();
    assert.equal(await button(page, 'Members').getAttribute('aria-pressed'), 'true');
    await you(page, 'Settings');
    await page.getByRole('tab', { name: 'Notifications' }).click();
    await page.locator('.dialog select', { hasText: 'Marimba' }).waitFor();
    assert.equal(await page.locator('.dialog select', { hasText: 'Marimba' }).inputValue(), 'pop');
    await page.keyboard.press('Escape');

    // Notifications go on in a browser that had them from the old app: its permission is there, and so is what it had asked its
    // push service for, which is of no use here.
    const told = await device('junebug-told', { on: await wholeBrowser(), permissions: ['notifications'] });
    await told.context().addInitScript(() => {
      localStorage.setItem('nekous_user_id', '@junebug:old.example');
      const made = (endpoint, options) => ({ endpoint, options, toJSON: () => ({ endpoint, keys: { p256dh: 'BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4', auth: 'BTBZMqHH6r4Tts7J_aSIgg' } }), unsubscribe: async () => !(window.now = null) });
      window.now = made('http://cats.test/old', { applicationServerKey: new Uint8Array([4, 2]).buffer });
      PushManager.prototype.getSubscription = async () => window.now;
      PushManager.prototype.subscribe = async (options) => (window.now = made('http://cats.test/newcomer', options));
    });
    await told.goto(origin);
    await told.evaluate(() => navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready).then(() => {}));
    await field(told, 'Name').fill('junebug');
    await field(told, 'Password').fill(password);
    await told.locator('button.main', { hasText: 'Sign in' }).click();
    await told.locator('.shell').waitFor();
    await eventually(() => sql("select count(*) from push_subscriptions where endpoint = 'http://cats.test/newcomer'") === '1', 'told by the new one');
    await you(told, 'Settings');
    await told.getByRole('tab', { name: 'Notifications' }).click();
    assert.equal(await told.getByRole('switch', { name: 'Notify me on this device' }).isChecked(), true);
    await told.context().close();

    // Who signs up can look at the password they typed: nobody can mail them another.
    const jasmine = await device('jasmine');
    await jasmine.goto(origin);
    await button(jasmine, 'Make an account').click();
    await field(jasmine, 'Password').fill('sweet tea leaves');
    await jasmine.getByLabel('Show what I typed').check();
    assert.equal(await field(jasmine, 'Password').getAttribute('type'), 'text');
    assert.equal(await field(jasmine, 'Password').inputValue(), 'sweet tea leaves');
  },

  async nsfw() {
    const mochi = await signUp('figwort');
    await makeSpace(mochi, 'Shed');
    const link = await invite(mochi);
    const pepper = await signUp('gromwell');
    const luna = await signUp('melilot');
    await join_(pepper, link);
    await join_(luna, link);
    const more = async (page, what) => {
      await page.locator('article.post').first().getByRole('button', { name: 'More', exact: true }).click();
      await page.getByRole('group', { name: 'More' }).getByRole('button', { name: what, exact: true }).click();
    };
    const plate = (page) => page.locator('.nsfw-plate');
    const words = 'Hunting pictures';

    // Marked by the author, who sees it as it is. Others press to see it.
    await pepper.goto(`${origin}/following`);
    await pepper.locator('.column > .writer').getByRole('button', { name: 'NSFW' }).click();
    await write(pepper, words, 'Everyone');
    await eventually(() => sql(`select nsfw from posts where text = '${words}'`) === 't', 'posted as marked');
    assert.equal(await pepper.locator('.column > .writer').getByRole('button', { name: 'NSFW' }).getAttribute('aria-pressed'), 'false', 'the next one starts unmarked');
    const id = sql(`select id from posts where text = '${words}'`);
    await post(pepper, words).locator('span.nsfw').waitFor();
    for (const page of [pepper, luna]) await page.goto(`${origin}/p/${id}`);
    await plate(luna).waitFor();
    assert.equal(await luna.getByText(words).count(), 0, 'nothing of it is in the page');
    await shot(luna, 'nsfw-covered');
    await plate(luna).click();
    await post(luna, words).waitFor();
    await luna.getByRole('button', { name: 'NSFW. Cover it again' }).click();
    await plate(luna).waitFor();

    // The author unmarks it while changing it.
    await more(pepper, 'Edit');
    await pepper.locator('.editor').getByRole('button', { name: 'NSFW' }).click();
    await shot(pepper, 'nsfw-edit');
    await button(pepper, 'Save').click();
    await eventually(() => sql(`select nsfw from posts where id = '${id}'`) === 'f', 'unmarked');
    await luna.reload();
    await post(luna, words).waitFor();

    // For herself only, which stays.
    await more(luna, 'Mark as NSFW for me');
    await plate(luna).waitFor();
    await eventually(() => sql(`select count(*) from nsfw_mine where id = '${id}'`) === '1', 'kept');
    await luna.reload();
    await plate(luna).waitFor();
    assert.equal(sql(`select nsfw from posts where id = '${id}'`), 'f');
    await more(luna, 'Not NSFW for me');
    await post(luna, words).waitFor();

    // The server's admin marks it for everyone, and the author can't take that back. Then it is hidden.
    sql("update accounts set admin = true where name = 'figwort'");
    await mochi.goto(`${origin}/p/${id}`);
    await more(mochi, 'Mark as NSFW');
    await eventually(() => sql(`select nsfw_forced from posts where id = '${id}'`) === 't', 'marked by the admin');
    await pepper.reload();
    await pepper.locator('article.post span.nsfw').waitFor();
    await pepper.locator('article.post').getByRole('button', { name: 'More', exact: true }).click();
    assert.equal(await button(pepper, 'Not NSFW').count(), 0);
    await pepper.keyboard.press('Escape');
    await more(mochi, 'Hide from everyone');
    await eventually(() => sql(`select hidden from posts where id = '${id}'`) === 't', 'hidden');
    await mochi.getByText('Only whoever wrote it and the moderators can see it.').waitFor();
    await shot(mochi, 'nsfw-hidden');
    await pepper.reload();
    await pepper.getByText('Hidden by a moderator.').waitFor();
    await luna.reload();
    await luna.locator('main.social').waitFor();
    await wait(500);
    assert.equal(await luna.locator('article.post').count(), 0);
    await mochi.goto(`${origin}/reports`);
    await mochi.getByRole('link', { name: 'Hidden posts' }).click();
    await mochi.waitForURL(`${origin}/hidden`);
    await mochi.locator('article.post').filter({ hasText: 'gromwell' }).waitFor();
    await more(mochi, 'Show it to everyone again');
    await eventually(() => sql(`select hidden from posts where id = '${id}'`) === 'f', 'shown again');

    // In a channel it shows at once. What one marks for oneself stays with one.
    const room = link && sql("select '/s/' || space || '/' || id from channels where name = 'general' and space = (select id from spaces where name = 'Shed')");
    for (const page of [mochi, pepper, luna]) await page.goto(origin + room);
    await say(pepper, 'A mouse, sort of');
    await seen(luna, 'A mouse, sort of');
    await message(luna, 'A mouse, sort of').hover();
    assert.equal(await button(luna, 'Mark as NSFW').count(), 0);
    await button(luna, 'Mark as NSFW for me').click();
    await plate(luna).waitFor();
    assert.equal(await plate(mochi).count(), 0);
    await luna.locator('.row', { has: plate(luna) }).hover();
    await button(luna, 'Not NSFW for me').click();
    await seen(luna, 'A mouse, sort of');
    await message(mochi, 'A mouse, sort of').hover();
    await button(mochi, 'Mark as NSFW').click();
    await plate(luna).waitFor();
    await message(pepper, 'A mouse, sort of').locator('span.nsfw').waitFor();
    await shot(luna, 'nsfw-message');
    await plate(luna).click();
    await seen(luna, 'A mouse, sort of');

    // What its author has marked already a moderator can insist on, and let go of again. The author's own mark stays.
    const marks = (query, is) => eventually(() => sql(query) === is, `it is marked ${is}`);
    const press = async (page, text, name) => {
      await message(page, text).hover();
      await message(page, text).getByRole('button', { name, exact: true }).click();
    };
    const may = async (page, text, name) => {
      await message(page, text).hover();
      return message(page, text).getByRole('button', { name, exact: true }).count();
    };
    await say(pepper, 'A rat, perhaps');
    await seen(mochi, 'A rat, perhaps');
    await press(pepper, 'A rat, perhaps', 'Mark as NSFW');
    await eventually(async () => await plate(mochi).count() === 2, 'this one is covered too');
    await plate(mochi).last().click();
    assert.equal(await may(mochi, 'A rat, perhaps', 'Not NSFW'), 1);
    assert.equal(await may(pepper, 'A rat, perhaps', 'Keep it NSFW'), 0, 'that is not for its author');
    await press(mochi, 'A rat, perhaps', 'Keep it NSFW');
    await eventually(async () => !(await may(pepper, 'A rat, perhaps', 'Not NSFW')), 'its author can no longer unmark it');
    assert.equal(await may(mochi, 'A rat, perhaps', 'Not NSFW') + await may(mochi, 'A rat, perhaps', 'Keep it NSFW'), 0);
    await shot(mochi, 'nsfw-insisted');
    await press(mochi, 'A rat, perhaps', 'Let the author unmark it');
    await eventually(() => may(pepper, 'A rat, perhaps', 'Not NSFW'), 'it is theirs again, and still marked');
    await press(pepper, 'A rat, perhaps', 'Not NSFW');
    await message(pepper, 'A rat, perhaps').locator('.nsfw').waitFor({ state: 'detached' });

    // A post, by the server's admin.
    for (const page of [mochi, pepper]) await page.goto(`${origin}/p/${id}`);
    await more(mochi, 'Not NSFW');
    await marks(`select nsfw::text || nsfw_forced from posts where id = '${id}'`, 'falsefalse');
    await pepper.reload();
    await more(pepper, 'Mark as NSFW');
    await marks(`select nsfw::text || nsfw_forced from posts where id = '${id}'`, 'truefalse');
    await mochi.reload();
    await more(mochi, 'Keep it NSFW');
    await marks(`select nsfw::text || nsfw_forced from posts where id = '${id}'`, 'truetrue');
    await more(mochi, 'Let the author unmark it');
    await marks(`select nsfw::text || nsfw_forced from posts where id = '${id}'`, 'truefalse');
    await pepper.reload();
    await more(pepper, 'Not NSFW');
    await marks(`select nsfw::text || nsfw_forced from posts where id = '${id}'`, 'falsefalse');
  },

  /** BLOCKING a person: what they write is shown closed, their DM goes, and they can be unblocked. */
  async blocking() {
    const mochi = await signUp('agrimony');
    await makeSpace(mochi, 'Attic');
    const link = await invite(mochi);
    const pepper = await signUp('samphire', phone);
    await joinOnPhone(pepper, link);
    await sayOnPhone(pepper, 'Pssst, over here');
    await seen(mochi, 'Pssst, over here');
    await say(mochi, 'Yes?');
    await seen(pepper, 'Yes?');

    // A DM between them first.
    await mochi.getByRole('complementary', { name: 'Members' }).getByRole('button', { name: /samphire/ }).click();
    await mochi.getByRole('dialog', { name: 'samphire' }).getByRole('button', { name: 'Write to samphire' }).click();
    await mochi.getByPlaceholder('Message samphire').waitFor();
    await say(mochi, 'A quiet word');
    const word = message(mochi, 'A quiet word');
    await word.hover();
    await word.getByRole('button', { name: 'React with ❤️' }).click();
    await word.locator('.reaction[aria-pressed="true"]').waitFor();
    await word.hover();
    await word.getByRole('button', { name: 'Pin', exact: true }).click();
    await word.locator('.pinned').waitFor();
    await button(mochi, 'Pinned messages').click();
    await mochi.getByRole('dialog', { name: 'Pinned messages' }).getByText('A quiet word').waitFor();
    await mochi.keyboard.press('Escape');
    await eventually(() => sql("select count(*) from messages m join channels c on c.id = m.channel join spaces s on s.id = c.space where m.pinned and m.marks is not null and s.dm is not null") === '1', 'kept by the server');
    await mochi.getByRole('button', { name: /^Attic/ }).click();
    await button(mochi, 'general').click().catch(() => {});

    await mochi.getByRole('complementary', { name: 'Members' }).getByRole('button', { name: /samphire/ }).click();
    await mochi.getByRole('dialog', { name: 'samphire' }).getByRole('button', { name: 'Block samphire' }).click();
    await mochi.getByRole('dialog', { name: 'Block samphire?' }).getByRole('button', { name: 'Block', exact: true }).click();
    await mochi.getByText('Message from someone you blocked').waitFor();
    assert.equal(await mochi.getByText('Pssst, over here').count(), 0, 'not in the page');
    await seen(mochi, 'Yes?');
    await shot(mochi, 'blocking-wide');
    await button(mochi, 'Show').click();
    await seen(mochi, 'Pssst, over here');

    // What they react with isn't counted.
    await message(pepper, 'Yes?').locator('.text').click();
    await message(pepper, 'Yes?').getByRole('button', { name: 'React with 👍' }).click();
    await message(pepper, 'Yes?').locator('.reaction[aria-pressed="true"]').waitFor();
    await wait(500);
    assert.equal(await message(mochi, 'Yes?').locator('.reaction').count(), 0);

    // The DM isn't listed, and nothing can be written in it.
    await button(mochi, 'Direct messages').click();
    await mochi.getByRole('navigation', { name: 'Direct messages' }).waitFor();
    assert.equal(await mochi.locator('.channel.dm').count(), 0);

    await you(mochi, 'Settings');
    await mochi.getByRole('tab', { name: 'Blocked' }).click();
    await shot(mochi, 'blocking-list');
    await button(mochi, 'Unblock samphire').click();
    await mochi.getByText("You haven't blocked anyone.").waitFor();
    await mochi.keyboard.press('Escape');
    await mochi.locator('.channel.dm').waitFor();
    await mochi.getByRole('button', { name: /^Attic/ }).click();
    await seen(mochi, 'Pssst, over here');

    // From a profile too, on a phone.
    await message(pepper, 'Yes?').getByRole('button', { name: 'agrimony' }).click();
    await pepper.getByRole('dialog', { name: 'agrimony' }).getByRole('link', { name: 'See their profile' }).click();
    await button(pepper, 'Block agrimony').click();
    await pepper.getByRole('dialog', { name: 'Block agrimony?' }).getByRole('button', { name: 'Block', exact: true }).click();
    await button(pepper, 'Unblock agrimony').waitFor();
    await shot(pepper, 'blocking-profile');
    assert.equal(sql("select count(*) from blocks"), '1');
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
      // A busy browser may drop a step that a script takes, and nothing moves. That is no jump.
      if (was !== undefined && at > 0 && at < innerHeight && Math.abs(at - was - moved) > 1 && Math.abs(at - was) > 1 && jumps.length < 5) jumps.push([number, Math.round(at - was - moved)]);
    }
  }
  return { numbers: [...numbers].sort((a, b) => a - b), jumps, most };
}

/** Reading older messages while things change above them, and the newest while more come: what one reads stays. `author`
 *  has the channel open, and it has seeded messages of theirs. */
async function standStill(author) {
  for (const search of ['', '?ownanchor']) {
    const context = await browser.newContext({ viewport: { width: 1000, height: 700 }, storageState: await author.context().storageState() });
    context.setDefaultTimeout(PATIENCE);
    const reader = await context.newPage();
    listen('reading on', reader);
    await reader.goto(author.url() + search);
    await reader.locator('.line').first().waitFor();
    await wait(1000);
    const off = {};
    const during = async (what, work, end = false) => {
      await reader.evaluate(watchList, end);
      await work();
      await wait(300);
      off[what] = await reader.evaluate(() => window.looked());
    };
    await during('at the end, more come', async () => {
      for (const n of [1, 2, 3]) await say(author, `More ${n}${search}\nin two lines`);
      await seen(reader, `More 3${search}`);
    }, true);
    await during('at the end, one with a preview', async () => {
      await say(author, `Look${search} http://cats.test/cat`);
      await message(reader, `Look${search}`).locator('.embed img').waitFor();
    }, true);

    // Up, in the middle of what is drawn.
    await reader.mouse.move(600, 300);
    for (let n = 0; n < 6; n++) {
      await reader.mouse.wheel(0, -400);
      await wait(150);
    }
    await button(reader, 'To the newest').waitFor();
    await wait(300);
    await during('further up, one comes', async () => {
      await say(author, `Below${search}`);
      await message(reader, `Below${search}`).waitFor({ state: 'attached' });
    });
    // The message that changes: the last of theirs that is above the screen.
    const above = await reader.evaluate(() => {
      const list = document.querySelector('.scroller');
      const gone = [...list.querySelectorAll('.line')].filter((line) => line.getBoundingClientRect().bottom < list.getBoundingClientRect().top && !line.querySelector('.embed'));
      return gone.map((line) => Number(line.textContent.match(/Message (\d+)\./)?.[1])).filter((number) => number % 5 < 3).at(-1);
    });
    await during('a preview comes above', async () => {
      await author.mouse.move(5, 5);
      await author.evaluate(async (text) => {
        const list = document.querySelector('.scroller');
        for (let tries = 0; tries < 200; tries++) {
          const line = [...list.querySelectorAll('.line')].find((line) => line.textContent.includes(text));
          if (line) return line.scrollIntoView({ block: 'center' });
          list.scrollTop -= 500;
          await new Promise((done) => setTimeout(done, 50));
        }
      }, `Message ${above}.`);
      await message(author, `Message ${above}.`).hover();
      await button(author, 'Edit').click();
      await field(author, 'Edit the message').fill(`Message ${above}. And http://cats.test/cat`);
      await field(author, 'Edit the message').press('Enter');
      await message(reader, `Message ${above}.`).locator('.embed img').waitFor({ state: 'attached' });
    });
    // And to the very moment: something above only changes its size, as when a longer text takes the place of one, while
    // they scroll. The mouse is elsewhere, since what it points at is drawn anew and everything is put right with that.
    await reader.mouse.move(5, 5);
    await wait(300);
    for (const way of [0, 5, -5, -200]) {
      off[`one above grows as they scroll by ${way}`] = await reader.evaluate(async (way) => {
        const list = document.querySelector('.scroller');
        const edge = list.getBoundingClientRect().top;
        const lines = [...list.querySelectorAll('.line')];
        const first = lines.findIndex((line) => line.getBoundingClientRect().top > edge);
        const at = () => lines[first].getBoundingClientRect().top;
        const frames = async () => {
          for (let n = 0; n < 4; n++) await new Promise((done) => requestAnimationFrame(() => setTimeout(done)));
        };
        const was = at();
        list.scrollTop += way;
        const wanted = at();
        lines[first - 3].style.paddingBottom = '90px';
        await frames();
        const now = at();
        lines[first - 3].style.paddingBottom = '';
        await frames();
        return Math.abs(was - wanted - way) > 2 ? 'nothing was scrolled' : Math.round(now - wanted);
      }, way);
    }
    assert.deepEqual(Object.entries(off).filter(([, by]) => !(Math.abs(by) <= 2)), [], `what one reads stays ${search}`);
    await context.close();
  }
}

/** Looks at every frame as it is painted, until `window.looked()`, which says by how much the first message that begins on
 *  the screen was ever off its place, or with `end` how far the end of the list ever was. Run in the page. */
function watchList(end) {
  const list = document.querySelector('.scroller');
  const edge = () => list.getBoundingClientRect().top;
  const row = [...list.querySelectorAll('.line')].find((line) => line.getBoundingClientRect().top > edge());
  const at = () => (end ? list.scrollHeight - list.clientHeight - list.scrollTop : row.getBoundingClientRect().top - edge());
  const was = end ? 0 : at();
  let [off, over] = [0, false];
  const look = () => requestAnimationFrame(() => {
    const painting = new ResizeObserver(() => {
      painting.disconnect();
      const now = at() - was;
      if (Math.abs(now) > Math.abs(off)) off = now;
      if (!over) look();
    });
    painting.observe(list);
  });
  look();
  window.looked = () => {
    over = true;
    return Math.round(off);
  };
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
function wav(seconds = 1) {
  const head = Buffer.alloc(44);
  head.write('RIFF');
  head.writeUInt32LE(36 + 8000 * seconds, 4);
  head.write('WAVEfmt ', 8);
  [16, 0x10001].forEach((value, at) => head.writeUInt32LE(value, 16 + at * 4));
  head.writeUInt32LE(8000, 24);
  head.writeUInt32LE(8000, 28);
  head.writeUInt32LE(0x80001, 32);
  head.write('data', 36);
  head.writeUInt32LE(8000 * seconds, 40);
  return Buffer.concat([head, Buffer.alloc(8000 * seconds, 128)]);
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
  const run = Object.entries(parts).filter(([name]) => !only.length || only.includes(name));
  assert(run.length >= only.length && run.length, `there is no part called one of ${only}`);
  // Several at a time, but not more than the machine can draw: a story gives up on what takes too long.
  const results = [];
  const waiting = run.map(([, part], at) => async () => ([results[at]] = await Promise.allSettled([part()])));
  await Promise.all(Array.from({ length: Math.max(2, Math.floor(availableParallelism() * 0.75)) }, async () => {
    for (let next = waiting.shift(); next; next = waiting.shift()) await next();
  }));
  results.forEach((result, at) => console.log(result.status === 'fulfilled' ? 'ok  ' : 'FAIL', run[at][0], result.reason ? `\n${result.reason.stack}` : ''));
  if (process.env.SHOTS && results.some((result) => result.reason)) await Promise.all(browser.contexts().flatMap((context, at) => context.pages().map((page) => page.screenshot({ path: join(process.env.SHOTS, `end-${at}.png`) }).catch(() => {}))));
  for (const line of new Set(wrong)) console.log('the page said:', line);
  process.exitCode = results.every((result) => result.status === 'fulfilled') && !wrong.length ? 0 : 1;
} finally {
  await browser.close();
  await (await whole)?.close();
  await server.drop();
  site.close();
  rmSync(clips, { recursive: true });
  rmSync(own, { recursive: true });
}
