// The screens of live streams, in real browsers against the real server, with a real MediaMTX. ffmpeg sends what
// OBS sends, with the time drawn into the picture; a browser streams with Chromium's made-up camera and microphone.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server                         (in crates/)
//   node dev/web.mjs                                       (in crates/)
//   node crates/dev/live.mjs [part…]                       (needs Docker, ffmpeg and apps/web's npm ci)
//
// Each part has a server and a MediaMTX of its own, and they run side by side. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { media, obs, readClock } from './mediamtx.mjs';
import { chromium, LIVEKIT, start } from './server.mjs';

const only = process.argv.slice(2);
const site = join(import.meta.dirname, '../target/web');
const password = 'correct horse battery';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const eventually = async (look, what, seconds = 15) => {
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(100)) {
    const found = await look();
    if (found) return found;
  }
  assert.fail(what);
};
const browser = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--auto-select-tab-capture-source-by-title=Purrlor', '--autoplay-policy=no-user-gesture-required', '--mute-audio'] });
const wrong = [];
let devices = 0;

/** Keeps note of what the page holds on to, so that a test can see it let go. */
function notes() {
  window.held = { timers: new Set(), keys: 0, tracks: [], peers: [], asked: 0 };
  // How often the list of streams is asked for.
  const send = WebSocket.prototype.send;
  WebSocket.prototype.send = function (data) {
    // The app sends blobs.
    if (data instanceof Blob) void data.text().then((text) => text.includes('gstreams') && held.asked++);
    return send.call(this, data);
  };
  const [set, clear, add, remove] = [window.setInterval, window.clearInterval, window.addEventListener, window.removeEventListener];
  window.setInterval = (work, every, ...rest) => {
    const id = set(work, every, ...rest);
    held.timers.add(id);
    return id;
  };
  window.clearInterval = (id) => (held.timers.delete(id), clear(id));
  window.addEventListener = (kind, ...rest) => ((held.keys += kind === 'keydown' && rest[1] === true ? 1 : 0), add.call(window, kind, ...rest));
  window.removeEventListener = (kind, ...rest) => ((held.keys -= kind === 'keydown' && rest[1] === true ? 1 : 0), remove.call(window, kind, ...rest));
  const devices = navigator.mediaDevices;
  if (!devices) return;
  for (const name of ['getUserMedia', 'getDisplayMedia']) {
    const real = devices[name].bind(devices);
    devices[name] = async (wanted) => {
      const stream = await real(wanted);
      held.tracks.push(...stream.getTracks());
      return stream;
    };
  }
  const Peer = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends Peer {
    constructor(...about) {
      super(...about);
      held.peers.push(this);
    }
  };
}

/** Chooses something in the menu that opens from one's own picture. */
const you = async (page, what) => {
  await page.getByRole('button', { name: 'You and your settings' }).click();
  await page.locator('#self-menu').getByRole('button', { name: what }).click();
};
const button = (page, name, options = {}) => page.getByRole('button', { name, exact: true, ...options });
const field = (page, name) => page.getByLabel(name, { exact: true });
const dialog = (page, name) => page.getByRole('dialog', { name, exact: true });
const card = (page, title) => page.locator('.stream-card').filter({ has: page.locator('h3', { hasText: title }) });
const chat = (page) => page.getByRole('region', { name: 'Chat', exact: true });
const said = (page, text) => page.locator('.said').filter({ hasText: text });
/** As if another window were in front, or this one again. */
const look = (page, back) => page.evaluate((back) => {
  document.hasFocus = () => back;
  dispatchEvent(new Event(back ? 'focus' : 'blur'));
}, back);
const shot = async (page, name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `${name}.png`) });
/** The same in the light theme too. */
const both = async (page, name) => {
  if (!process.env.SHOTS) return;
  await shot(page, name);
  const theme = (now) => page.evaluate((now) => (document.documentElement.dataset.theme = now), now);
  await theme('light');
  await wait(200);
  await shot(page, `${name}-light`);
  await theme('dark');
};
const say = async (page, text) => {
  await field(page, 'Say something').fill(text);
  await field(page, 'Say something').press('Enter');
};
const tracks = (page) => page.evaluate(() => ({ all: held.tracks.length, on: held.tracks.filter((track) => track.readyState === 'live').length, open: held.peers.filter((peer) => peer.connectionState !== 'closed').length }));
const playing = (page) => page.locator('.watch-player video').evaluate((video) => ({ at: video.currentTime, paused: video.paused, muted: video.muted, wide: video.videoWidth, length: video.duration, src: video.src }));
/** The player shows a picture and goes on. */
const moves = (page, what, seconds = 30) => eventually(async () => {
  const before = await playing(page).catch(() => null);
  await wait(400);
  const after = await playing(page).catch(() => null);
  return before && after && after.wide > 0 && after.at > before.at;
}, what, seconds);
/** How long after it was drawn a viewer sees a picture, in seconds: the middle and the longest. */
async function delay(page, seconds) {
  await page.evaluate(readClock);
  const all = [];
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(100)) all.push(await page.locator('.watch-player video').evaluate((video) => (Date.now() % 2 ** 32 - readClock(video)) / 1000));
  all.sort((a, b) => a - b);
  return [all[Math.floor(all.length / 2)], all.at(-1)];
}

/** A server, and people on it. `plain` is one without streams. */
async function stage(name, { more = {}, plain = false } = {}) {
  const env = { PURRLOR_WEB: site, PURRLOR_BEHIND_PROXY: 'on', ...more };
  const made = plain ? { server: await start(name, env) } : await media(name, env);
  const server = made.server;
  const contexts = [];
  let last = Date.now();
  const all = {
    ...made, origin: server.origin, sql: server.sql,
    step(text) {
      console.log(`ok   ${name}: ${text} (${((Date.now() - last) / 1000).toFixed(1)} s)`);
      last = Date.now();
    },
    async device(who, options = {}) {
      const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', extraHTTPHeaders: { 'x-forwarded-for': `10.1.0.${++devices}` }, permissions: ['camera', 'microphone', 'clipboard-read', 'clipboard-write'], ...options });
      contexts.push(context);
      context.setDefaultTimeout(10_000);
      await context.addInitScript(notes);
      const page = await context.newPage();
      page.on('pageerror', (error) => wrong.push(`${name}, ${who}: ${error.message}`));
      page.on('console', (line) => {
        if (['error', 'warning'].includes(line.type()) && !/Failed to load resource|WebSocket connection|WebSocket is already|roomID: RM_|preload/.test(line.text())) wrong.push(`${name}, ${who}: ${line.text()}`);
      });
      return page;
    },
    async signUp(who, options) {
      const page = await all.device(who, options);
      await page.goto(server.origin);
      await button(page, 'Make an account').click();
      await field(page, 'Name').fill(who);
      await field(page, 'Password').fill(password);
      await button(page, 'Make account').click();
      await page.locator('.shell').waitFor();
      return page;
    },
    go: (page, path) => page.goto(`${server.origin}${path}`),
    /** What the Go live window says to put into OBS, once their title is in. */
    async goLive(page, title) {
      await all.go(page, '/watch');
      await button(page, 'Go live').first().click();
      const window = dialog(page, 'Go live');
      if (title) {
        await window.getByLabel('Title', { exact: true }).fill(title);
        await button(window, 'Save').click();
        await eventually(() => button(window, 'Save').isDisabled(), 'the title is saved');
      }
      await button(window, 'With OBS').click();
      return { window, address: await field(window, 'Server').inputValue(), key: await field(window, 'Stream key').inputValue() };
    },
    /** The stream that is live, or the newest one, of someone. */
    id: (who) => server.sql(`select s.id from streams s join accounts a on a.id = s.account where a.name = '${who}' order by s.n desc limit 1`),
    async end() {
      for (const context of contexts) await context.close();
      if (made.stop) await made.stop();
      else await server.drop();
    },
  };
  return all;
}

const parts = {
  /** Going live with OBS, finding it, watching it, chatting, and leaving. */
  async watch(on) {
    const ada = await on.signUp('ada');
    const bo = await on.signUp('bo');
    // Nobody yet.
    await on.go(bo, '/watch/live');
    await bo.getByText('Nobody is live.').waitFor();
    await bo.getByText('No replays yet.').waitFor();
    await shot(bo, 'live-empty');

    await on.go(ada, '/watch');
    await button(ada, 'Go live').first().click();
    const window = dialog(ada, 'Go live');
    await window.getByLabel('Title', { exact: true }).fill('Naps in the sun');
    const chooser = ada.waitForEvent('filechooser');
    await button(window, 'Choose a picture').click();
    const cover = join(on.folder, 'cover.png');
    execFileSync('ffmpeg', ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360', '-frames:v', '1', cover]);
    await (await chooser).setFiles(cover);
    await window.locator('.thumb-choice img').waitFor();
    await eventually(() => button(window, 'Save').isEnabled(), 'the picture is in');
    await button(window, 'Save').click();
    await eventually(() => button(window, 'Save').isDisabled(), 'saved');
    await window.locator('#live-thumb img').waitFor();
    await button(window, 'With OBS').click();
    const [server, key] = [await field(window, 'Server').inputValue(), field(window, 'Stream key')];
    assert.match(server, /^rtmp:/);
    assert.equal(await key.getAttribute('type'), 'password', 'the key is hidden');
    await button(window, 'Show the key').click();
    assert.equal(await key.getAttribute('type'), 'text');
    await both(ada, 'golive-obs');
    await button(window, 'Copy the key').click();
    const copied = await ada.evaluate(() => navigator.clipboard.readText());
    assert.equal(copied, await key.inputValue());
    await button(window, 'Hide the key').click();
    // A new key is asked about first.
    await button(window, 'New key').click();
    await window.getByText('OBS stops working until it has the new key').waitFor();
    assert.equal(await key.inputValue(), copied);
    await button(window, 'Make a new key').click();
    await eventually(async () => (await key.inputValue()) !== copied, 'a new key');
    // Nothing keeps the key on the device.
    const kept = await ada.evaluate(async () => {
      const all = [JSON.stringify(localStorage)];
      for (const { name } of await indexedDB.databases()) {
        const db = await new Promise((done) => (indexedDB.open(name).onsuccess = (event) => done(event.target.result)));
        for (const store of db.objectStoreNames) all.push(JSON.stringify(await new Promise((done) => (db.transaction(store).objectStore(store).getAll().onsuccess = (event) => done(event.target.result))), (_, value) => (value instanceof Uint8Array || value instanceof ArrayBuffer ? new TextDecoder().decode(value) : value)));
        db.close();
      }
      return all.join();
    });
    const secret = (await key.inputValue()).split('=')[1];
    assert(secret.length > 20 && !kept.includes(secret), 'the key is kept nowhere');
    on.step('the Go live window has the title, the picture, the server and a hidden key');

    const sending = obs({ address: server, key: await key.inputValue() });
    // Bo stands on the Live tab: it says so within the minute, without anything moving.
    await window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await shot(ada, 'golive-obs-live');
    on.step('OBS starts, and the window notices');

    // They look at something else and come back: what is new waits behind a button, and nothing moves.
    await wait(10_000);
    await look(bo, false);
    await look(bo, true);
    await button(bo, '1 new stream').waitFor();
    assert(await bo.getByText('Nobody is live.').isVisible(), 'nothing moved');
    await shot(bo, 'live-new');
    await button(bo, '1 new stream').click();
    await card(bo, 'Naps in the sun').waitFor();
    on.step('a new stream waits behind a button');

    await on.go(bo, '/watch');
    const tab = bo.getByRole('link', { name: /^Live/ });
    await eventually(async () => (await tab.textContent()) === 'Live 1', 'the tab says that one is live');
    await tab.click();
    await card(bo, 'Naps in the sun').waitFor();
    await eventually(() => card(bo, 'Naps in the sun').locator('img').evaluate((image) => image.complete && image.naturalWidth > 0), 'its picture');
    await both(bo, 'live-tab');
    // Going back and forth doesn't ask each time.
    for (let turn = 0; turn < 3; turn++) {
      await bo.getByRole('link', { name: 'Latest', exact: true }).click();
      await tab.click();
    }
    await wait(1000);
    const asked = await bo.evaluate(() => held.asked);
    assert.equal(asked, 1, `asked ${asked} times`);
    await card(bo, 'Naps in the sun').getByRole('link', { name: 'Naps in the sun' }).click();
    await bo.waitForURL(`${on.origin}/live/*`);
    await moves(bo, 'the stream plays');
    // The delay, once it has settled.
    await wait(5000);
    const [middle, longest] = await delay(bo, 8);
    assert(middle > 0 && middle < 6, `a delay of ${middle} s`);
    await shot(bo, 'live-watching');
    on.step(`found on WATCH, moving pictures, a delay of ${middle.toFixed(1)} s, at most ${longest.toFixed(1)} s`);

    // Only the sound: the picture isn't fetched any more, and comes back when they want it.
    const pieces = [];
    const note = (request) => /\.mp4/.test(request.url()) && pieces.push(request.url().split('/').at(-1));
    await button(bo, 'Only the sound').click();
    await bo.getByText('Listening only. The picture is off to save data.').waitFor();
    await eventually(async () => {
      const before = await playing(bo);
      await wait(400);
      const after = await playing(bo);
      return after.wide === 0 && after.at > before.at;
    }, 'the sound goes on without a picture', 30);
    bo.on('request', note);
    await wait(4000);
    bo.off('request', note);
    assert(pieces.length > 0 && pieces.every((piece) => /audio/.test(piece)), `only sound is fetched: ${[...new Set(pieces)].slice(0, 5)}`);
    await shot(bo, 'live-listening');
    await button(bo, 'Show the picture').click();
    await moves(bo, 'the picture is back');
    on.step('only the sound, and the picture again');

    // Anyone can hand the link on. On the profile the stream is on top, whichever tab is open.
    await button(bo, 'Share').click();
    await bo.locator('.note', { hasText: 'Copied.' }).waitFor();
    assert.equal(await bo.evaluate(() => navigator.clipboard.readText()), `${on.origin}/live/${on.id('ada')}`);
    await on.go(bo, '/u/ada');
    await bo.getByRole('region', { name: 'Live now' }).locator('.stream-card').waitFor();
    await bo.locator('.profile h3 .on-air').waitFor();
    await both(bo, 'profile-on-air');
    await on.go(bo, `/live/${on.id('ada')}`);
    await moves(bo, 'the stream plays');

    await say(bo, 'hello from the sofa');
    await said(bo, 'hello from the sofa').waitFor();
    assert.equal(await field(bo, 'Say something').inputValue(), '', 'the box is empty again');
    await on.go(ada, `/live/${on.id('ada')}`);
    await said(ada, 'hello from the sofa').waitFor();
    await say(ada, 'hello yourself');
    await said(bo, 'hello yourself').waitFor();
    await bo.getByText('1 watching').first().waitFor({ timeout: 20_000 });
    // Their own starts without sound.
    await button(ada, 'Turn the sound on').waitFor();
    assert((await playing(ada)).muted, 'the button is there, and the sound is really off');
    assert(!(await playing(bo)).muted, 'someone else hears it at once');
    await both(ada, 'live-own');
    // Telling people of it.
    await button(ada, 'Share').click();
    const telling = dialog(ada, 'Share your stream');
    assert.equal(await field(telling, 'The link to your stream').inputValue(), `${on.origin}/live/${on.id('ada')}`);
    assert.match(await telling.getByRole('link', { name: 'Bluesky' }).getAttribute('href'), /^https:\/\/bsky\.app\/intent\/compose\?text=Live%20now/);
    await button(telling, 'Post to your feed').click();
    await button(telling, 'Posted').waitFor();
    assert.equal(on.sql("select p.text from posts p join accounts a on a.id = p.account where a.name = 'ada'"), `Live now: Naps in the sun\n${on.origin}/live/${on.id('ada')}`);
    await both(ada, 'live-share');
    await ada.keyboard.press('Escape');
    await telling.waitFor({ state: 'detached' });
    await button(ada, 'Change the title').click();
    await field(ada, 'Title').fill('Naps, continued');
    await field(ada, 'Title').press('Enter');
    await bo.getByRole('heading', { name: 'Naps, continued' }).waitFor();
    await ada.locator('.live-about .rename').waitFor({ state: 'detached' });
    // No room for it to fail quietly: offline, the words stay.
    await on.server.down();
    await bo.getByText(/offline|Connecting|Reconnecting/i).first().waitFor({ timeout: 20_000 }).catch(() => {});
    await say(bo, 'into the void');
    await chat(bo).getByRole('alert').getByText("Not sent. The server can't be reached. Try again.").waitFor({ timeout: 20_000 });
    assert.equal(await field(bo, 'Say something').inputValue(), 'into the void');
    await on.server.up();
    await eventually(async () => {
      await field(bo, 'Say something').press('Enter');
      await wait(700);
      return (await said(ada, 'into the void').count()) > 0;
    }, 'sent once it is back', 30);
    assert.equal(await said(ada, 'into the void').count(), 1, 'once');
    on.step('they chat both ways, and what could not be sent stays in the box');

    await sending.kill();
  },

  /** Someone who isn't signed in: who is live, the stream, its chat to read, and the replay. */
  async visitor(on) {
    const ivy = await on.signUp('ivy');
    const setup = await on.goLive(ivy, 'Open window');
    const sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await on.go(ivy, '/everyone');
    await ivy.getByText('1 online').waitFor();
    await shot(ivy, 'online-now');
    await on.go(ivy, `/live/${on.id('ivy')}`);
    const guest = await on.device('guest');
    await on.go(guest, '/everyone');
    await guest.getByText('1 online').waitFor();
    await card(guest, 'Open window').waitFor();
    await both(guest, 'visitor-live-now');
    await card(guest, 'Open window').getByRole('link', { name: 'Open window' }).click();
    await guest.waitForURL(`${on.origin}/live/*`);
    await moves(guest, 'the stream plays');
    await ivy.getByText('1 watching').first().waitFor({ timeout: 20_000 });
    await say(ivy, 'welcome, whoever you are');
    await said(guest, 'welcome, whoever you are').waitFor({ timeout: 15_000 });
    await moves(guest, 'news of the chat leaves the player alone');
    assert.equal(await field(guest, 'Say something').count(), 0);
    assert.equal(await guest.getByRole('button', { name: /Report|End the stream|Delete|Options/ }).count(), 0, 'nothing to do but watch');
    await both(guest, 'visitor-stream');
    const phone = await on.device('guest on a phone', { viewport: { width: 390, height: 780 } });
    await on.go(phone, `/live/${on.id('ivy')}`);
    await moves(phone, 'it plays on a phone');
    await shot(phone, 'visitor-stream-phone');
    assert.equal(await phone.evaluate(() => document.documentElement.scrollWidth > innerWidth), false, 'nothing sticks out');
    const preview = await (await fetch(`${on.origin}/live/${on.id('ivy')}`)).text();
    assert.match(preview, /<meta property="og:title" content="Open window">/);
    on.step('who is live, the stream and its chat, without an account');

    await button(ivy, 'End the stream').click();
    await button(dialog(ivy, 'End the stream?'), 'End it').click();
    await sending.kill();
    await guest.getByText('The stream is over.', { exact: true }).waitFor({ timeout: 30_000 });
    await button(guest, 'Watch the replay').click({ timeout: 60_000 });
    await moves(guest, 'the replay plays');
    await shot(guest, 'visitor-replay');
    // The chat goes with the replay, so the streamer can keep it. Nobody else is offered that.
    assert.equal(await button(guest, 'Save the chat').count(), 0);
    const saved = ivy.waitForEvent('download');
    await button(ivy, 'Save the chat').click();
    assert.equal((await saved).suggestedFilename(), 'Open window - chat.txt');
    assert.match(readFileSync(await (await saved).path(), 'utf8'), /^\d{4}\.\d\d\.\d\d \d\d:\d\d:\d\d  ivy \(@ivy:[^)]+\): welcome, whoever you are\n$/);
    on.sql("update accounts set public_hidden = true where name = 'ivy'");
    await guest.reload();
    await guest.getByRole('heading', { name: 'Sign in to see this page' }).waitFor();
    await button(guest, 'Sign in').last().click();
    await field(guest, 'Password').waitFor();
    on.step('the replay, until an admin hides them');
  },

  /** The player: paused, left, an address that stopped working and a format it can't play. */
  async player(on) {
    const pia = await on.signUp('pia');
    const bo = await on.signUp('quin');
    const setup = await on.goLive(pia, 'Short one');
    const sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await on.go(bo, '/watch/live');
    await card(bo, 'Short one').waitFor();
    const before = await bo.evaluate(() => [held.timers.size, held.keys]);
    await card(bo, 'Short one').getByRole('link', { name: 'Short one' }).click();
    await bo.waitForURL(`${on.origin}/live/*`);
    await moves(bo, 'the stream plays');

    // Paused, it stays paused when the picture has to be got anew.
    await moves(bo, 'it goes on');
    await bo.locator('.watch-player video').evaluate((video) => video.pause());
    let refused = 0;
    await bo.route('**/streams/watch/**', (route) => {
      refused++;
      return route.fulfill({ status: 404 });
    });
    await bo.getByText("The stream can't be reached. Trying again…").waitFor({ timeout: 30_000 });
    await bo.unroute('**/streams/watch/**');
    const again = bo.waitForResponse((answer) => /\.mp4/.test(answer.url()) && answer.ok(), { timeout: 40_000 });
    await again;
    await wait(2000);
    assert(refused > 0 && (await playing(bo)).paused, 'it stays paused');
    await bo.locator('.watch-player video').evaluate((video) => video.play());
    await moves(bo, 'and plays when they want');
    await bo.getByText("The stream can't be reached").waitFor({ state: 'detached' });

    // Someone who paused is offered the newest.
    await bo.locator('.watch-player video').evaluate((video) => video.pause());
    await button(bo, 'Go to live').click({ timeout: 8000 });
    await moves(bo, 'from the newest');
    assert((await delay(bo, 1))[0] < 6, 'at the newest');
    // Leaving lets go of everything.
    const held = await bo.evaluate(() => [window.held.timers.size, window.held.keys]);
    assert(held[0] > before[0] && held[1] === before[1] + 1, `playing: held ${held}, before ${before}`);
    const requests = [];
    await bo.getByRole('link', { name: 'Back', exact: true }).or(button(bo, 'Back')).first().click();
    await bo.locator('.live-page').waitFor({ state: 'detached' });
    await wait(500);
    bo.on('request', (request) => /\/streams\/|\.m3u8|\.mp4/.test(request.url()) && requests.push(request.url()));
    await wait(5000);
    assert.deepEqual(requests, [], 'nothing is asked for any more');
    const after = await bo.evaluate(() => [held.timers.size, held.keys, document.querySelectorAll('video').length]);
    assert.deepEqual(after, [...before, 0], `left: ${after}`);
    on.step('pausing offers the newest, and leaving leaves nothing running');

    // An address that stopped working, as after a day: a new one is got.
    const tried = new Set();
    await bo.route('**/streams/watch/**/index.m3u8*', (route) => {
      tried.add(route.request().url());
      return route.request().url() === [...tried][0] ? route.fulfill({ status: 404 }) : route.continue();
    });
    await on.go(bo, `/live/${on.id('pia')}`);
    await moves(bo, 'it plays from a new address', 40);
    assert(tried.size > 1, 'another address');
    await bo.unroute('**/streams/watch/**/index.m3u8*');
    // A format the browser can't play.
    await on.go(bo, '/watch');
    await bo.route('**/streams/watch/**/index.m3u8*', async (route) => {
      const real = await route.fetch();
      await route.fulfill({ response: real, body: (await real.text()).replaceAll(/CODECS="[^"]*"/g, 'CODECS="zzzz.000000"') });
    });
    await on.go(bo, `/live/${on.id('pia')}`);
    await bo.getByText("This stream can't be played here: the browser doesn't play its format.").waitFor();
    await bo.unroute('**/streams/watch/**/index.m3u8*');
    on.step('a dead address is replaced, and a format that can not be played is said to be so');
    await sending.kill();
  },

  /** A long chat: nothing moves for someone reading, older lines, deleting and muting. Also on a phone. */
  async chat(on) {
    const cleo = await on.signUp('cleo');
    const dot = await on.signUp('dot');
    const setup = await on.goLive(cleo, 'A long talk');
    const sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await setup.window.getByRole('link', { name: 'Open your stream' }).click();
    const id = on.id('cleo');
    // A thousand lines, as if they had been said.
    on.sql(`with up as (update streams set last = last + 1000 where id = '${id}' returning last - 1000 as before)
      insert into stream_lines (id, stream, n, changed, at, account, text)
      select gen_random_uuid(), '${id}', before + i, before + i, (extract(epoch from now()) * 1000)::bigint - (1000 - i) * 1000, a.id, 'Line ' || i || '. ' || repeat('words ', i * 7 % 13)
      from up, accounts a, generate_series(1, 1000) i where a.name = 'dot'`);
    await on.go(dot, `/live/${id}`);
    await said(dot, 'Line 1000.').waitFor();
    const drawn = () => dot.locator('.said').count();
    const gap = () => dot.locator('.stream-chat .scroller').evaluate((box) => box.scrollHeight - box.scrollTop - box.clientHeight);
    assert(await drawn() <= 60, `${await drawn()} drawn`);
    await eventually(async () => (await gap()) < 2, 'at the newest line');
    await say(cleo, 'and one more');
    await said(dot, 'and one more').waitFor();
    await eventually(async () => (await gap()) < 2, 'still at the newest line');

    // Scrolled up, nothing moves.
    const scroller = dot.locator('.stream-chat .scroller');
    await scroller.hover();
    await dot.mouse.wheel(0, -500);
    await wait(500);
    const first = () => scroller.evaluate((box) => {
      const top = box.getBoundingClientRect().top;
      const line = [...box.querySelectorAll('.said')].find((line) => line.getBoundingClientRect().bottom > top + 5);
      return [line.dataset.n, Math.round(line.getBoundingClientRect().top - top)];
    });
    const before = await first();
    // What is drawn starts where it did: nothing is taken from above what they read.
    const top = () => scroller.locator('.said').first().getAttribute('data-n');
    const above = await top();
    // The server takes a line a second from someone, and a few at once.
    const slowly = async (text) => {
      await wait(1100);
      await say(cleo, text);
    };
    for (let count = 0; count < 5; count++) await slowly(`meanwhile ${count}`);
    await button(dot, 'New messages').waitFor();
    await wait(600);
    assert.deepEqual(await first(), before, 'nothing moved');
    assert.equal(await top(), above, 'the same lines are above');
    await shot(dot, 'chat-scrolled');
    on.step('the newest line is followed, and nothing moves once scrolled up');

    // Up to the very first, a stretch at a time: never too many in the page.
    let most = 0;
    const steps = await eventually(async () => {
      await scroller.evaluate((box) => (box.scrollTop = 0));
      await button(dot, 'Show earlier messages').click({ timeout: 100 }).catch(() => {});
      await wait(50);
      most = Math.max(most, await drawn());
      return (await said(dot, 'Line 1. ').count()) > 0 && 'there';
    }, 'the first line', 40);
    assert(steps && most <= 240, `at most ${most} drawn`);
    // How long a new line takes to be drawn, with a thousand held.
    await button(dot, 'New messages').click();
    await eventually(async () => (await gap()) < 2 && (await drawn()) <= 60, 'back at the newest');
    const times = [];
    for (let count = 0; count < 5; count++) {
      await wait(1100);
      const started = Date.now();
      await say(cleo, `quick ${count}`);
      await said(dot, `quick ${count}`).waitFor();
      times.push(Date.now() - started);
    }
    times.sort((a, b) => a - b);
    const long = await dot.evaluate(() => new Promise((done) => {
      let longest = 0;
      new PerformanceObserver((list) => (longest = Math.max(longest, ...list.getEntries().map((entry) => entry.duration)))).observe({ type: 'longtask', buffered: true });
      setTimeout(() => done(longest), 100);
    }));
    on.step(`a thousand lines: at most ${most} drawn, a new one there in ${times[2]} ms, longest task ${Math.round(long)} ms`);

    // With far more held than are drawn, what is above someone who scrolled up stays too.
    await scroller.hover();
    await dot.mouse.wheel(0, -500);
    await wait(800);
    const [where, lines] = [await first(), await top()];
    for (let count = 0; count < 4; count++) await slowly(`later ${count}`);
    await button(dot, 'New messages').waitFor();
    await said(dot, 'later 3').waitFor({ state: 'attached' });
    await wait(400);
    assert.deepEqual([await first(), await top()], [where, lines], 'nothing moved, and nothing above was taken');
    await button(dot, 'New messages').click();
    await eventually(async () => (await gap()) < 2, 'at the newest again');

    // One's own goes, and a moderator removes and mutes.
    await say(dot, 'I take this back');
    await said(dot, 'I take this back').getByRole('button', { name: 'Options for this message' }).click();
    assert.equal(await button(dot, 'Mute for a day').count(), 0);
    await button(dot, 'Delete').click();
    await eventually(async () => (await said(cleo, 'I take this back').count()) === 0, 'gone for the streamer');
    await say(dot, 'something rude');
    const rude = said(cleo, 'something rude');
    await rude.getByRole('button', { name: 'Options for this message' }).click();
    await both(cleo, 'chat-menu');
    await button(cleo, 'Mute for 10 minutes').click();
    // Nothing tells them: they learn it when they next try.
    await wait(1000);
    await say(dot, 'and you too');
    await chat(dot).getByText("You can't write here for 10 minutes.").waitFor();
    assert.equal(await field(dot, 'Say something').count(), 0);
    // Muting takes what they wrote with it.
    await eventually(async () => (await said(cleo, 'something rude').count()) === 0 && (await said(dot, 'something rude').count()) === 0, 'what they wrote is gone');
    await dot.locator('.said', { hasText: 'Deleted' }).first().waitFor();
    await both(dot, 'chat-muted');
    // Undone in the streamer's window.
    await on.go(cleo, '/watch');
    await button(cleo, 'Go live').first().click();
    const muted = dialog(cleo, 'Go live').getByRole('region', { name: 'Muted in your chats' });
    await muted.getByText(/For (10|9) minutes more/).waitFor();
    await shot(cleo, 'golive-muted');
    await button(muted, 'Unmute dot').click();
    await muted.waitFor({ state: 'detached' });
    await dot.reload();
    await say(dot, 'sorry');
    await said(dot, 'sorry').waitFor();
    on.step('lines are deleted, and someone is muted and unmuted');

    // A phone, with and without its keyboard.
    const phone = await on.signUp('eve', { viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });
    await on.go(phone, '/watch/live');
    await card(phone, 'A long talk').waitFor();
    await shot(phone, 'phone-live-tab');
    await card(phone, 'A long talk').getByRole('link', { name: 'A long talk' }).click();
    await moves(phone, 'it plays on a phone');
    const fits = () => phone.evaluate(() => {
      const [box, list] = [document.querySelector('#say, .stream-chat input').getBoundingClientRect(), document.querySelector('.stream-chat .scroller').getBoundingClientRect()];
      return { wide: document.documentElement.scrollWidth <= innerWidth && [...document.querySelectorAll('.live-page *')].every((one) => one.closest('.menu') || one.getBoundingClientRect().right <= innerWidth + 1), box: box.bottom <= innerHeight && box.width > 150, chat: list.height };
    });
    let now = await fits();
    assert(now.wide && now.box && now.chat > 200, JSON.stringify(now));
    await both(phone, 'phone-live');
    // With the keyboard open, little is left.
    await phone.setViewportSize({ width: 360, height: 400 });
    await field(phone, 'Say something').focus();
    await wait(500);
    now = await fits();
    assert(now.wide && now.box && now.chat > 90, JSON.stringify(now));
    await shot(phone, 'phone-live-keyboard');
    await say(phone, 'from my phone');
    await said(phone, 'from my phone').waitFor();
    on.step('on a phone everything fits, with the keyboard open too');
    await sending.kill();
  },

  /** Away and back, the end, and the replay with its two parts. */
  async over(on) {
    const fern = await on.signUp('fern');
    const gil = await on.signUp('gil');
    const setup = await on.goLive(fern);
    let sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    const id = on.id('fern');
    await on.go(gil, `/live/${id}`);
    await gil.getByRole('heading', { name: 'fern is live' }).waitFor();
    await moves(gil, 'the stream');
    await wait(5000);
    await sending.kill();
    await gil.getByText('fern lost the connection. The stream goes on if they come back.').waitFor({ timeout: 20_000 });
    await eventually(() => gil.locator('.watch-player video').evaluate((video) => video.poster.startsWith('data:') || video.videoWidth > 0), 'the last picture stays');
    await shot(gil, 'live-away');
    sending = obs(setup);
    await gil.getByText('lost the connection').waitFor({ state: 'detached', timeout: 30_000 });
    await eventually(async () => (await moves(gil, 'again')) && (await delay(gil, 0.5))[0] < 8, 'it plays again by itself', 40);
    on.step('the streamer is away and back, and it plays again by itself');

    await wait(3000);
    await on.go(fern, `/live/${id}`);
    await button(fern, 'End the stream').click();
    await dialog(fern, 'End the stream?').getByText('OBS is cut off, and the stream key rests for an hour.').waitFor();
    await shot(fern, 'end-ask');
    await button(fern, 'End it').click();
    await sending.ended;
    await gil.getByText('The stream is over.', { exact: true }).waitFor();
    await chat(gil).getByText('The stream is over. Nobody can write any more.').waitFor();
    await shot(gil, 'live-over');
    await button(gil, 'Watch the replay').click({ timeout: 40_000 });
    // The key rests, and the window says so.
    await on.go(fern, '/watch');
    await button(fern, 'Go live').first().click();
    const window = dialog(fern, 'Go live');
    await window.getByText(/Your stream key rests for (1 hour|59 minutes|60 minutes)/).waitFor();
    await shot(fern, 'golive-resting');
    await wait(10_500);
    await button(window, 'Make the key work again').click();
    await window.getByText('rests for').waitFor({ state: 'detached' });
    on.step('it ends, the replay comes, and the key can be made to work again');

    await eventually(async () => (await playing(gil)).wide > 0, 'the replay loads');
    await button(gil, /^Part 2/).waitFor();
    await button(gil, /^Part 1/).click();
    await eventually(async () => (await playing(gil)).length > 3, 'the first part');
    await moves(gil, 'the replay plays');
    const one = (await playing(gil)).src;
    // To its end, and on to the second by itself.
    await gil.locator('.watch-player video').evaluate((video) => (video.currentTime = video.duration - 0.5));
    await eventually(async () => (await button(gil, /^Part 2/).getAttribute('aria-pressed')) === 'true', 'the second part');
    await moves(gil, 'the second part plays by itself');
    assert.notEqual((await playing(gil)).src, one);
    // Seeking.
    await gil.locator('.watch-player video').evaluate((video) => (video.currentTime = 3));
    await moves(gil, 'from there');
    assert((await playing(gil)).at >= 3);
    await both(gil, 'replay');
    // Addresses that are about to run out, as hours later: new ones, and on at the same second.
    const video = gil.locator('.watch-player video');
    const old = (await playing(gil)).src;
    await video.evaluate((video) => {
      const real = Date.now;
      Date.now = Object.assign(() => real() + 2 * 86_400_000, { real });
      video.currentTime = 2;
    });
    await eventually(async () => (await playing(gil)).src !== old, 'a new address');
    await moves(gil, 'the new one plays');
    const at = (await playing(gil)).at;
    assert(at >= 2, `at the same second: ${at}`);
    await video.evaluate(() => (Date.now = Date.now.real));
    assert.equal(await button(gil, /^Part 2/).getAttribute('aria-pressed'), 'true');
    const save = gil.getByRole('link', { name: 'Save part 2' });
    assert.match(await save.getAttribute('href'), /\?name=Stream%20of%20.+%202\.mp4$/);
    const download = gil.waitForEvent('download');
    await save.click();
    assert.match((await download).suggestedFilename(), /^Stream of .+ 2\.mp4$/);
    await gil.getByText('The replay stays for 3 days').or(gil.getByText(/The replay stays for (2 days|72 hours)/)).first().waitFor();
    on.step('the replay goes from part to part, seeks, gets new addresses and saves');

    await on.go(gil, '/watch/live');
    await card(gil, 'Stream of today').waitFor();
    await shot(gil, 'live-past');
    await card(gil, 'Stream of today').locator('.who-wrote').click();
    await gil.getByRole('tab', { name: 'Videos' }).or(button(gil, 'Videos')).or(gil.getByRole('link', { name: 'Videos', exact: true })).first().click();
    await gil.getByRole('region', { name: 'Past streams' }).locator('.stream-card').waitFor();
    await shot(gil, 'profile-past');
    // While live, at the top of their videos.
    const next = obs(setup);
    await window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await gil.reload();
    await gil.getByRole('tab', { name: 'Videos' }).or(button(gil, 'Videos')).or(gil.getByRole('link', { name: 'Videos', exact: true })).first().click();
    await gil.getByRole('region', { name: 'Live now' }).locator('.stream-card').waitFor();
    await shot(gil, 'profile-live');
    await next.kill();
    on.step('their profile has the live one at the top and the past ones below');

    // Deleting: asked first, and refused while the replay is being made.
    await on.go(fern, `/live/${id}`);
    await button(fern, 'Delete').click();
    await shot(fern, 'delete-ask');
    await button(fern, 'Delete it').click();
    await fern.waitForURL(`${on.origin}/watch/live`);
    await on.go(gil, `/live/${id}`);
    await gil.getByText('This stream is gone. Replays are kept for a few days.').waitFor();
    await shot(gil, 'live-gone');
    on.step('it is deleted, and its page says that it is gone');
  },

  /** A server with room for one viewer only. */
  async full(on) {
    const hal = await on.signUp('hal');
    const ivy = await on.signUp('ivy');
    const jon = await on.signUp('jon');
    const setup = await on.goLive(hal, 'Full house');
    const sending = obs(setup, { noisy: true });
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    const id = on.id('hal');
    await on.go(ivy, `/live/${id}`);
    await moves(ivy, 'the first one gets in');
    // The server goes by what has come in, once there is enough of it.
    await wait(3000);
    const requests = [];
    jon.on('request', (request) => request.url().includes('.m3u8') && requests.push(Date.now()));
    await on.go(jon, `/live/${id}`);
    await jon.getByText('The server has no room for more viewers.').waitFor();
    await say(jon, 'can anyone hear me');
    await said(ivy, 'can anyone hear me').waitFor();
    await said(jon, 'can anyone hear me').waitFor();
    await shot(jon, 'live-full');
    requests.length = 0;
    await wait(20_000);
    // Pauses of 2, 4, 8 and 16 seconds, and the player itself asks twice each time.
    assert(requests.length >= 2 && requests.length <= 10, `${requests.length} requests in 20 seconds`);
    on.step(`no room: the chat works, and ${requests.length} requests for the picture in 20 s`);
    await on.go(ivy, '/watch');
    await moves(jon, 'the second one gets in once there is room', 75);
    await jon.getByText('no room for more viewers').waitFor({ state: 'detached' });
    on.step('there is room again, and it plays by itself');
    await sending.kill();
  },

  /** Streaming from the browser: camera, microphone, screen, moving around, a broken connection and every way of
   *  stopping. */
  async browser(on) {
    const kim = await on.signUp('kim');
    const lou = await on.signUp('lou');
    await on.go(kim, '/watch');
    await button(kim, 'Go live').first().click();
    const window = dialog(kim, 'Go live');
    await window.getByLabel('Title', { exact: true }).fill('Straight from a browser');
    await button(window, 'From this browser').click();
    // Nothing is asked for until something is chosen.
    assert.deepEqual(await tracks(kim), { all: 0, on: 0, open: 0 });
    await shot(kim, 'golive-browser');
    await button(window, 'Camera').click();
    await window.locator('video.preview').waitFor();
    await eventually(() => window.locator('video.preview').evaluate((video) => video.videoWidth > 0), 'a preview');
    assert.deepEqual(await tracks(kim), { all: 1, on: 1, open: 0 }, 'without the microphone');
    await both(kim, 'golive-preview');
    // Closing the window lets go of the camera.
    await kim.keyboard.press('Escape');
    await eventually(async () => (await tracks(kim)).on === 0, 'closing the window stops the preview');
    await button(kim, 'Go live').first().click();
    await button(window, 'From this browser').click();
    await button(window, 'Camera').click();
    await window.locator('video.preview').waitFor();
    await button(window, 'Cancel').click();
    await eventually(async () => (await tracks(kim)).on === 0, 'so does Cancel');
    await button(window, 'Camera').click();
    await window.getByLabel('Title', { exact: true }).fill('Straight from a browser');
    await button(window, 'Go live').click();
    const bar = kim.getByRole('region', { name: 'Your stream' });
    await bar.getByText("You're live").waitFor({ timeout: 30_000 });
    await window.getByRole('link', { name: 'Open your stream' }).waitFor({ timeout: 20_000 });
    await shot(kim, 'golive-sending');
    const id = on.id('kim');
    assert.equal(on.sql(`select title from streams where id = '${id}'`), 'Straight from a browser');
    await on.go(lou, `/live/${id}`);
    await moves(lou, 'a viewer sees it', 40);
    // How it goes, in numbers.
    const numbers = window.locator('.on-air-numbers');
    await numbers.getByText(/^\d+×\d+ · \d+ fps · [\d.]+ [kM]bps$/).waitFor({ timeout: 20_000 });
    await numbers.getByText(/^0:[0-5]\d$|^[12]:\d\d$/).waitFor();
    assert.notEqual(await numbers.locator('dd').nth(1).textContent(), '0:00');
    await button(window, 'Post to your feed').waitFor();
    await both(kim, 'golive-numbers');
    assert.equal(await button(window, 'Share another screen').count(), 0, 'it is a camera');
    // Nobody chose a picture, so cards have one of the stream, which isn't kept for the next one.
    const cover = () => on.sql(`select coalesce(cover_hash, '') from streams where id = '${id}'`);
    await eventually(cover, 'a picture of the stream', 20);
    const first = cover();
    assert.equal(on.sql(`select count(*) from stream_setups where cover is null`), on.sql('select count(*) from stream_setups'));
    on.step('a preview, then live from the browser, with a picture of the stream');

    // Around the app meanwhile, without reloading.
    await kim.keyboard.press('Escape');
    await kim.locator('.rail').getByRole('button', { name: /^Feed/ }).click();
    await kim.waitForURL(/\/(following|everyone)$/);
    await button(kim, 'WATCH').click();
    await bar.getByText("You're live").waitFor();
    await eventually(async () => (await bar.textContent()).includes('1 watching'), 'the bar says who watches', 20);
    assert.equal((await tracks(kim)).on, 1);
    assert.equal(await kim.evaluate(() => !window.dispatchEvent(new Event('beforeunload', { cancelable: true }))), true, 'closing the tab warns');
    await both(kim, 'airbar');
    // The microphone is asked for now.
    await button(bar, 'Unmute the stream').click();
    await eventually(async () => (await tracks(kim)).on === 2, 'the microphone is on');
    await button(bar, 'Mute the stream').click();
    assert.equal(await kim.evaluate(() => held.tracks.findLast((track) => track.kind === 'audio' && track.readyState === 'live').enabled), false);
    await button(bar, 'Unmute the stream').click();
    const taken = await tracks(kim);
    await button(kim, 'Go live').first().click();
    await window.locator('video.preview').waitFor();
    assert.deepEqual(await tracks(kim), { all: taken.all, on: 2, open: 1 }, 'the same stream in the window');
    await kim.keyboard.press('Escape');
    assert.equal((await tracks(kim)).on, 2, 'closing the window leaves it be');
    on.step('it goes on while they look around, and the bar mutes');

    // The connection breaks.
    execFileSync('docker', ['restart', '-t', '0', on.container]);
    await bar.getByText('Connecting again…').waitFor({ timeout: 40_000 });
    await bar.getByText("You're live").waitFor({ timeout: 60_000 });
    await eventually(() => on.sql(`select count(*) from streams where id = '${id}' and away is null and ended is null`) === '1', 'the same stream again', 30);
    on.step('the connection breaks and is made again');

    await eventually(() => cover() && cover() !== first, 'another picture after a minute', 75);
    // One they choose stays.
    await button(kim, 'Go live').first().click();
    const pictured = join(on.folder, 'pictured.png');
    execFileSync('ffmpeg', ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=640x360', '-frames:v', '1', pictured]);
    const chooser = kim.waitForEvent('filechooser');
    await button(window, 'Choose a picture').click();
    await (await chooser).setFiles(pictured);
    await button(window, 'Save').click();
    await kim.getByText('Saved.').first().waitFor();
    const own = cover();
    assert.equal(own, on.sql("select cover_hash from stream_setups where cover is not null"));
    await wait(63_000);
    assert.equal(cover(), own, 'the one they chose stays');
    await button(window, 'Remove it').click();
    await eventually(() => on.sql('select count(*) from stream_setups where cover is not null') === '0', 'removed');
    await kim.keyboard.press('Escape');
    on.step('a new picture every minute, until they choose one');

    // End, from the bar: asked first.
    await button(bar, 'End').click();
    await button(dialog(kim, 'End the stream?'), 'Cancel').click();
    assert.equal((await tracks(kim)).on, 2);
    await button(bar, 'End').click();
    await button(kim, 'End it').click();
    await bar.waitFor({ state: 'detached' });
    await eventually(async () => { const now = await tracks(kim); return now.on === 0 && now.open === 0; }, 'every track is stopped');
    assert.equal(await kim.evaluate(() => !window.dispatchEvent(new Event('beforeunload', { cancelable: true }))), false);
    await eventually(() => on.sql(`select count(*) from streams where id = '${id}' and ended is not null`) === '1', 'ended at the server');
    on.step('End stops the camera, the microphone and the stream');

    // The screen, without the microphone, and "stop sharing".
    await button(kim, 'Go live').first().click();
    await window.getByText(/Your stream key rests/).waitFor();
    await button(window, 'From this browser').click();
    await wait(10_500);
    await button(window, 'Make the key work again').click();
    await window.getByText('rests for').waitFor({ state: 'detached' });
    // With the microphone, the two sounds go as one, and Cancel stops them all.
    await window.getByRole('switch', { name: 'With the microphone' }).or(window.getByLabel('With the microphone')).first().click();
    await button(window, 'Screen').click();
    await window.locator('video.preview').waitFor();
    assert((await tracks(kim)).on >= 2);
    await button(window, 'Cancel').click();
    await eventually(async () => (await tracks(kim)).on === 0, 'screen and microphone both stop');
    // A screen with a sound of its own, which the browser of a test doesn't have.
    await kim.evaluate(() => {
      const media = navigator.mediaDevices;
      const real = media.getDisplayMedia.bind(media);
      window.shared = [];
      media.getDisplayMedia = async (about) => {
        const stream = await real(about);
        for (const track of stream.getAudioTracks()) stream.removeTrack(track), track.stop();
        const context = new AudioContext();
        const [tone, into] = [context.createOscillator(), context.createMediaStreamDestination()];
        tone.connect(into);
        tone.start();
        stream.addTrack(into.stream.getAudioTracks()[0]);
        window.shared.push(stream);
        return stream;
      };
    });
    await window.getByRole('switch', { name: 'With the microphone' }).or(window.getByLabel('With the microphone')).first().click();
    await button(window, 'Screen').click();
    await window.locator('video.preview').waitFor();
    assert((await tracks(kim)).on >= 1);
    await button(window, 'Go live').click();
    await bar.getByText("You're live").waitFor({ timeout: 30_000 });
    assert.equal(await button(bar, 'Unmute the stream').count(), 1, 'the microphone is off');
    // The screen's sound off and on, and another screen while live: the same stream goes on.
    const shared = () => kim.evaluate(() => window.shared.map((stream) => stream.getTracks().map((track) => `${track.kind} ${track.readyState} ${track.enabled}`).sort().join()));
    assert.deepEqual(await shared(), ['audio live true,video live true']);
    const loud = window.getByRole('switch', { name: 'Sound of the screen' }).or(window.getByLabel('Sound of the screen')).first();
    await loud.click();
    await eventually(async () => (await shared())[0] === 'audio live false,video live true', 'its sound is off');
    // The bar knows it a moment before the server does.
    await eventually(() => on.sql(`select count(*) from streams where id = '${on.id('kim')}' and ended is null`) === '1', 'the new stream is there');
    const current = on.id('kim');
    await button(window, 'Share another screen').click();
    await eventually(async () => (await shared()).length === 2 && (await shared())[0].includes('video ended'), 'the one before is let go');
    assert.deepEqual(await shared(), ['audio ended false,video ended true', 'audio live false,video live true'], 'and the new one is as quiet');
    await loud.click();
    await eventually(async () => (await shared())[1] === 'audio live true,video live true', 'and loud again');
    await on.go(lou, `/live/${current}`);
    await moves(lou, 'viewers see the other screen', 40);
    assert.equal(on.id('kim'), current, 'the same stream');
    assert(await bar.getByText("You're live").isVisible());
    await shot(kim, 'golive-screen');
    await kim.evaluate(() => held.tracks.find((track) => track.readyState === 'live' && track.kind === 'video').dispatchEvent(new Event('ended')));
    await bar.waitFor({ state: 'detached' });
    await eventually(async () => { const now = await tracks(kim); return now.on === 0 && now.open === 0; }, 'stop sharing stops everything');
    on.step('a shared screen, and stopping the share stops everything');

    // Signing out stops it too.
    await kim.keyboard.press('Escape');
    await button(kim, 'Go live').first().click();
    await button(window, 'From this browser').click();
    await button(window, 'Camera').click();
    await window.locator('video.preview').waitFor();
    await button(window, 'Go live').click();
    await bar.getByText("You're live").waitFor({ timeout: 30_000 });
    await kim.keyboard.press('Escape');
    await kim.locator('.rail').getByRole('button', { name: /^Feed/ }).click();
    await you(kim, 'Settings');
    await button(kim, 'Sign out').click();
    await button(kim, 'Sign out').click({ timeout: 1000 }).catch(() => {});
    await eventually(async () => { const now = await tracks(kim); return now.on === 0 && now.open === 0; }, 'signing out stops everything');
    on.step('signing out stops everything');
  },

  /** An admin ends what others stream, and a call and a stream don't go together. */
  async admin(on) {
    const max = await on.signUp('max');
    const ned = await on.signUp('ned');
    const boss = await on.signUp('boss');
    on.server.run('admin', 'boss');
    await boss.reload();

    await button(max, 'Make or join a Space').first().click();
    await field(max, 'Name of a new Space').fill('Den');
    await button(max, 'Make it').click();
    await button(max, 'New channel').click();
    await field(max, 'Name').fill('Lounge');
    await field(max, 'Kind').selectOption('voice');
    await button(max, 'Make it').click();
    const lounge = max.locator('.channel', { hasText: 'Lounge' }).locator('> button').first();
    await lounge.waitFor();

    // In a call there is no going live from the browser.
    await lounge.click();
    await button(max, 'Join the call').click();
    await max.getByRole('region', { name: 'The call' }).getByRole('button', { name: 'Leave' }).waitFor({ timeout: 30_000 });
    await button(max, 'WATCH').click();
    await max.getByRole('region', { name: 'Your call' }).waitFor();
    await button(max, 'Go live').first().click();
    const window = dialog(max, 'Go live');
    await button(window, 'From this browser').click();
    await window.getByText("You're in a call. Leave it first").waitFor();
    await max.keyboard.press('Escape');
    await button(max, 'Leave the call').click();
    await button(max, 'Go live').first().click();
    await button(window, 'From this browser').click();
    await button(window, 'Camera').click();
    await window.locator('video.preview').waitFor();
    await button(window, 'Go live').click();
    const bar = max.getByRole('region', { name: 'Your stream' });
    await bar.getByText("You're live").waitFor({ timeout: 30_000 });
    await window.getByRole('link', { name: 'Open your stream' }).waitFor({ timeout: 20_000 });
    await max.keyboard.press('Escape');
    // Nor a call while live.
    await max.locator('.rail').getByRole('button', { name: /^Feed/ }).click();
    await max.locator('.rail').getByRole('button', { name: 'Den' }).click();
    await lounge.click();
    await button(max, 'Join the call').click();
    await max.getByText("You're live from this browser. End the stream before joining a call.").waitFor();
    assert.equal(await max.getByRole('region', { name: 'Your call' }).count(), 0);
    on.step("a call and a stream from the browser don't go together");

    await on.go(boss, `/live/${on.id('max')}`);
    await button(boss, 'End the stream').click();
    await dialog(boss, 'End the stream?').getByText('Their OBS is cut off').waitFor();
    await button(boss, 'End it').click();
    await bar.waitFor({ state: 'detached', timeout: 20_000 });
    await max.getByText('An admin ended your stream.').waitFor();
    await eventually(async () => { const now = await tracks(max); return now.on === 0 && now.open === 0; }, 'their camera stops');
    await button(max, 'WATCH').click();
    await button(max, 'Go live').first().click();
    await window.getByText('An admin ended your stream. Your stream key rests for').waitFor();
    assert.equal(await button(window, 'Make the key work again').count(), 0);
    await shot(max, 'golive-by-admin');
    on.step("an admin ends a browser's stream, and its camera stops");

    const setup = await on.goLive(ned, 'Ned plays');
    const sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    await on.go(boss, `/live/${on.id('ned')}`);
    await button(boss, 'End the stream').click();
    await button(boss, 'End it').click();
    await sending.ended;
    await button(boss, 'Delete').waitFor();
    await button(boss, 'Delete').click();
    await eventually(async () => {
      await button(boss, 'Delete it').click({ timeout: 2000 }).catch(() => {});
      await wait(1500);
      return boss.url().endsWith('/watch/live');
    }, 'deleted once the replay is made', 40);
    on.step("an admin ends OBS's stream and deletes it");
  },

  /** An ADMIN's own pages: streams are switched on and off for everyone while the server runs, people get accounts,
   *  new passwords and the door, and all of it is in the log. */
  async manage(on) {
    const boss = await on.signUp('boss');
    const oz = await on.signUp('oz');
    // Not for others, whatever address they type.
    await on.go(oz, '/admin/people');
    await oz.locator('.shell').waitFor();
    await oz.getByText('only for the server').or(oz.locator('.manage .wrong')).first().waitFor();
    on.server.run('admin', 'boss');
    await boss.reload();
    await on.go(oz, '/watch');
    await oz.getByRole('button', { name: 'Put a video on WATCH' }).first().waitFor();
    assert.equal(await button(oz, 'Go live').count(), 0);

    await you(boss, 'Settings');
    await boss.getByRole('link', { name: 'Server admin' }).click();
    await boss.waitForURL(`${on.origin}/admin`);
    const things = boss.locator('.things li');
    await things.filter({ hasText: 'Live streams' }).filter({ hasText: 'Off' }).waitFor();
    await things.filter({ hasText: 'Calls' }).filter({ hasText: 'Not installed' }).waitFor();
    await both(boss, 'admin-overview');
    await things.filter({ hasText: 'Live streams' }).getByRole('button', { name: 'Change' }).click();
    await boss.waitForURL(`${on.origin}/admin/features`);
    assert(await boss.getByRole('switch', { name: 'Voice, cameras and screens' }).isDisabled(), 'what is not there cannot be on');
    const live = boss.getByRole('switch', { name: 'People can go live' });
    await live.click();
    await boss.getByText('Saved.').waitFor();
    await eventually(async () => live.isChecked(), 'it is on');
    await field(boss, 'Keep replays for this many hours').fill('none');
    await boss.getByRole('region', { name: 'Live streams' }).getByRole('button', { name: 'Save' }).click();
    await boss.getByText("isn't a whole number").waitFor();
    await field(boss, 'Keep replays for this many hours').fill('48');
    await boss.getByRole('region', { name: 'Live streams' }).getByRole('button', { name: 'Save' }).click();
    await eventually(() => on.sql('select replay_hours from settings') === '48', 'numbers are kept');
    assert.equal(await boss.getByText("MediaMTX doesn't answer").count(), 0);
    await both(boss, 'admin-features');
    on.step('an admin switches streams on');

    // Nobody had to reload, and it really streams.
    await button(oz, 'Go live').first().waitFor();
    const setup = await on.goLive(oz, 'First one');
    const sending = obs(setup);
    await setup.window.getByText("You're live.", { exact: true }).waitFor({ timeout: 30_000 });
    on.step('and someone goes live with OBS');
    await live.click();
    await sending.ended;
    await button(oz, 'Go live').first().waitFor({ state: 'detached' });
    on.step('switching them off ends what is live');

    await boss.getByRole('switch', { name: 'Anyone can make an account' }).click();
    await eventually(() => on.sql('select sign_up from settings') === 'f', 'closed');
    await button(boss, 'People').click();
    await field(boss, 'Username').fill('newt');
    await button(boss, 'Make the account').click();
    const handed = boss.locator('.codes code');
    await handed.waitFor();
    const first = await handed.innerText();
    const newt = await on.device('newt');
    const signIn = async (with_) => {
      await newt.goto(on.origin);
      await field(newt, 'Name').fill('newt');
      await field(newt, 'Password').fill(with_);
      await button(newt, 'Sign in').click();
    };
    await signIn(first);
    await newt.locator('.shell').waitFor();
    await button(boss, 'Done').click();
    await field(boss, 'Find someone').fill('new');
    const people = boss.getByRole('list', { name: 'People' }).getByRole('listitem');
    await eventually(async () => (await people.count()) === 1, 'found as it is typed');
    await button(boss, 'What you can do with newt').click();
    await both(boss, 'admin-people');
    await button(boss, 'New password').click();
    const sure = dialog(boss, 'A new password for newt?');
    await sure.getByRole('textbox').fill('forgot it');
    await button(sure, 'New password').click();
    await handed.waitFor();
    const second = await handed.innerText();
    assert.notEqual(second, first);
    await newt.locator('.shell').waitFor({ state: 'detached' });
    await signIn(second);
    await newt.locator('.shell').waitFor();
    await button(boss, 'Deactivate').click();
    await button(dialog(boss, 'Deactivate newt for good?'), 'Deactivate').click();
    await people.filter({ hasText: 'deactivated' }).waitFor();
    await newt.locator('.shell').waitFor({ state: 'detached' });
    on.step('an account is made, gets a new password and is closed');

    await button(boss, 'Servers').click();
    await boss.getByText('None yet.').waitFor();
    await field(boss, "Another server's address").fill('nowhere.invalid');
    await button(boss, 'Look it up').click();
    await boss.locator('#notes .note.bad').first().waitFor();
    await both(boss, 'admin-servers');
    await button(boss, 'Log').click();
    const log = boss.getByRole('list', { name: 'Log' }).getByRole('listitem');
    await log.filter({ hasText: 'newt' }).filter({ hasText: 'forgot it' }).waitFor();
    await eventually(async () => (await log.filter({ hasText: 'newt' }).count()) === 3, 'made, a new password, closed');
    await both(boss, 'admin-log');
    await boss.setViewportSize({ width: 390, height: 800 });
    await shot(boss, 'admin-phone-log');
    await on.go(boss, '/admin/features');
    await live.waitFor();
    await shot(boss, 'admin-phone');
    assert.equal(await boss.evaluate(() => document.documentElement.scrollWidth > innerWidth), false, 'nothing sticks out on a phone');
    on.step('other servers, and the log');
  },

  /** A server without live streams shows nothing of them. */
  async none(on) {
    const oz = await on.signUp('oz');
    await on.go(oz, '/watch');
    await oz.getByRole('button', { name: 'Put a video on WATCH' }).first().waitFor();
    await wait(1000);
    assert.equal(await oz.getByRole('link', { name: /^Live/ }).count(), 0);
    assert.equal(await button(oz, 'Go live').count(), 0);
    for (const path of ['/watch/live', `/live/${crypto.randomUUID()}`]) {
      await on.go(oz, path);
      await oz.getByText('There is nothing here.').waitFor();
    }
    await shot(oz, 'no-streams');
    on.step('nothing of streams shows');
  },
};

const settings = {
  // Room for one viewer of a stream of some 2.7 Mbit/s, not two.
  full: { more: { PURRLOR_UPLINK_MBPS: '6' } },
  admin: { more: LIVEKIT },
  manage: { more: { PURRLOR_STREAMS_START: 'off' } },
  none: { plain: true },
};
const chosen = only.length ? only : Object.keys(parts);
const failed = [];
// Three at a time: an encoder and a few players each.
const queue = [...chosen];
const worker = async () => {
  for (let name; (name = queue.shift());) {
    let on;
    const started = Date.now();
    try {
      on = await stage(`live${name}`, settings[name]);
      await parts[name](on);
      console.log(`done ${name} in ${((Date.now() - started) / 1000).toFixed(0)} s`);
    } catch (error) {
      failed.push(name);
      console.error(`FAIL ${name}: ${error.stack}`);
      if (process.env.SHOTS) for (const context of browser.contexts()) for (const [at, page] of context.pages().entries()) await page.screenshot({ path: join(process.env.SHOTS, `fail-${name}-${at}-${Math.random().toString(36).slice(2, 6)}.png`) }).catch(() => {});
    } finally {
      await on?.end();
    }
  }
};
try {
  await Promise.all(Array.from({ length: 3 }, worker));
  assert.deepEqual(wrong, [], wrong.join('\n'));
} finally {
  await browser.close();
}
if (failed.length) {
  console.error(`failed: ${failed.join(', ')}`);
  process.exit(1);
}
