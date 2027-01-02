// Real calls: browsers with a made-up camera and microphone, through a real LiveKit.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs     (in crates/)
//   node crates/dev/calls.mjs                             (needs apps/web's npm ci, for Playwright)
//
// One story at a time, since LiveKit tells one server. SHOTS=folder keeps pictures. LONG=12 adds a call of 12 minutes.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { everything, LIVEKIT, chromium, start } from './server.mjs';

const server = await start('calls', { PURRLOR_WEB: join(import.meta.dirname, '../target/web'), PURRLOR_BEHIND_PROXY: 'on', ...LIVEKIT });
const { origin, sql } = server;
/** Something that talks: a voice's tones, in syllables, so that it isn't taken for noise and filtered out. */
function voice() {
  const [rate, seconds] = [48000, 6];
  const data = Buffer.alloc(rate * seconds * 2);
  for (let i = 0; i < rate * seconds; i++) {
    const at = i / rate;
    const pitch = 130 + 30 * Math.sin(at * 5);
    const tone = [1, 2, 3, 5, 8, 13].reduce((sum, part) => sum + Math.sin(2 * Math.PI * pitch * part * at) / Math.sqrt(part), 0);
    data.writeInt16LE(Math.round(tone * 6000 * Math.max(0.05, Math.sin(at * 14)) * (0.7 + 0.3 * Math.sin(at * 3.1))), i * 2);
  }
  const head = Buffer.alloc(44);
  head.write('RIFF');
  head.writeUInt32LE(36 + data.length, 4);
  head.write('WAVEfmt ', 8);
  [16, 0x10001].forEach((value, at) => head.writeUInt32LE(value, 16 + at * 4));
  head.writeUInt32LE(rate, 24);
  head.writeUInt32LE(rate * 2, 28);
  head.writeUInt32LE(0x100002, 32);
  head.write('data', 36);
  head.writeUInt32LE(data.length, 40);
  return Buffer.concat([head, data]);
}
const folder = mkdtempSync(join(tmpdir(), 'purrlor-voice-'));
writeFileSync(join(folder, 'voice.wav'), voice());

// The camera is a moving test picture. The tab itself is what gets shared.
const browser = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', `--use-file-for-fake-audio-capture=${join(folder, 'voice.wav')}`, '--auto-select-tab-capture-source-by-title=Purrlor'] });
// Another site with something to play: a song, and YouTube's player, by the messages its own script goes by.
const song = (() => {
  const [rate, seconds] = [8000, 120];
  const data = Buffer.alloc(44 + rate * seconds, 128);
  data.write('RIFF');
  data.writeUInt32LE(36 + rate * seconds, 4);
  data.write('WAVEfmt ', 8);
  [[16, 16], [24, rate], [28, rate], [40, rate * seconds]].forEach(([at, value]) => data.writeUInt32LE(value, at));
  [[20, 1], [22, 1], [32, 1], [34, 8]].forEach(([at, value]) => data.writeUInt16LE(value, at));
  data.write('data', 36);
  return data;
})();
const TUBE = `<!doctype html><title>a player</title><script>
  let [at, since, state, volume] = [+new URLSearchParams(location.search).get('start'), Date.now(), 1, 100];
  const now = () => at + (state === 1 ? (Date.now() - since) / 1000 : 0);
  const say = (event, info) => parent.postMessage(JSON.stringify({ event, info, id: 1 }), '*');
  const tell = () => say('infoDelivery', { currentTime: now(), duration: 300, playerState: state, videoData: { title: 'Cats for five minutes' } });
  const set = (to, place = now()) => { [at, since, state] = [place, Date.now(), to]; tell(); };
  window.player = () => ({ at: now(), state, volume });
  let asked = false;
  addEventListener('message', ({ data }) => {
    const { event, func, args } = JSON.parse(data);
    if (event === 'listening' && !asked) { asked = true; say('onReady'); setInterval(tell, 500); }
    if (func === 'playVideo') set(1);
    if (func === 'pauseVideo') set(2);
    if (func === 'seekTo') set(state, args[0]);
    if (func === 'setVolume') volume = args[0];
  });
</script>`;
const elsewhere = async (context) => {
  await context.route('https://www.youtube-nocookie.com/embed/**', (route) => route.fulfill({ contentType: 'text/html', body: TUBE }));
  await context.route('https://cats.example/**', (route) => {
    const from = Number(/bytes=(\d+)/.exec(route.request().headers().range ?? '')?.[1] ?? 0);
    return route.fulfill({ status: 206, contentType: 'audio/wav', headers: { 'accept-ranges': 'bytes', 'content-range': `bytes ${from}-${song.length - 1}/${song.length}` }, body: song.subarray(from) });
  });
};
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
/** While LiveKit is restarted, its library says that it can't be reached. */
let fallen = false;
/** While the server is started again with calls elsewhere, the browser says that a page lost it, and may not reach them. */
let moved = false;
const wrong = [];
const shot = async (page, name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `${name}.png`) });
/** Chooses something in the menu that opens from one's own picture. */
const you = async (page, what) => {
  await page.getByRole('button', { name: 'You and your settings' }).click();
  await page.locator('#self-menu').getByRole('button', { name: what }).click();
};
const button = (page, name) => page.getByRole('button', { name, exact: true });
const field = (page, name) => page.getByLabel(name, { exact: true });
const eventually = async (look, what, seconds = 15) => {
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(50)) {
    const found = await look();
    if (found) return found;
  }
  assert.fail(what);
};
const step = (() => {
  let last = Date.now();
  return (text) => {
    console.log(`ok   ${text} (${((Date.now() - last) / 1000).toFixed(1)} s)`);
    last = Date.now();
  };
})();

let devices = 0;
async function device(name, options = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', permissions: ['microphone', 'camera'], extraHTTPHeaders: { 'x-forwarded-for': `10.0.1.${++devices}` }, ...options });
  context.setDefaultTimeout(10000);
  // What the page plays isn't in the page, so it is remembered here.
  await context.addInitScript(() => {
    window.sounds = [];
    // The first pitch of each short sound that was made here.
    window.cues = [];
    const oscillator = AudioContext.prototype.createOscillator;
    AudioContext.prototype.createOscillator = function () {
      const made = oscillator.call(this);
      const set = made.frequency.setValueAtTime.bind(made.frequency);
      made.frequency.setValueAtTime = (pitch, at) => { window.cues.push(pitch); return set(pitch, at); };
      return made;
    };
    const make = document.createElement.bind(document);
    document.createElement = (what, ...more) => {
      const element = make(what, ...more);
      if (what === 'audio') window.sounds.push(element);
      return element;
    };
  });
  await elsewhere(context);
  await everything(context);
  const page = await context.newPage();
  page.on('pageerror', (error) => wrong.push(`${name}: ${error.message}`));
  page.on('console', (line) => {
    if (process.env.TALK) console.log(name, line.type(), line.text());
    if (line.type() === 'error' && !/Failed to load resource|WebSocket (connection|is already in)|while trying to \(re\)connect|DataChannel error on \w+: User-Initiated Abort|data channel .\w+. closed unexpectedly/.test(line.text()) && !(moved && /Content Security Policy|already in CLOSING or CLOSED/.test(line.text())) && !(fallen && /Failed to fetch|websocket error during connection establishment/.test(line.text()))) wrong.push(`${name}: ${line.text()}`);
  });
  return page;
}
async function signUp(name, options) {
  const page = await device(name, options);
  await page.goto(origin);
  await button(page, 'Make an account').click();
  await field(page, 'Name').fill(name);
  await field(page, 'Password').fill('correct horse battery');
  await button(page, 'Make account').click();
  await page.locator('.shell').waitFor();
  return page;
}
async function newVoice(page, name) {
  await button(page, 'New channel').click();
  await field(page, 'Name').fill(name);
  await field(page, 'Kind').selectOption('voice');
  await button(page, 'Make it').click();
  await page.locator('.channel', { hasText: name }).waitFor();
}
const channel = (page, name) => page.locator('.channel').filter({ has: page.locator('> button > span', { hasText: name }) });
const open = (page, name) => channel(page, name).locator('> button').first().click();
/** Who the list of channels says is in a call. */
const inside = (page, name) => channel(page, name).locator('.inside-call .called').allTextContents();
const insideIs = (page, name, who) => eventually(async () => String((await inside(page, name)).sort()) === String(who), `${name} has ${who}`);
const enter = async (page, name) => {
  await open(page, name);
  await button(page, 'Join the call').click();
  await page.locator('.stage .tile').first().waitFor();
};
const control = (page, name) => page.locator('.controls').getByRole('button', { name, exact: true });
const tile = (page, name) => page.locator('.tile').filter({ has: page.locator('footer span', { hasText: new RegExp(`^${name}$`) }) });
const speaks = (page, name) => page.locator('.tile[data-speaking]').filter({ has: page.locator('footer span', { hasText: new RegExp(`^${name}$`) }) }).waitFor({ timeout: 15000 });
/** The size of a moving picture. */
const moving = (page, name) => eventually(() => tile(page, name).evaluate(async (tile) => {
  const video = tile.querySelector('video');
  if (!video?.videoWidth) return null;
  const count = () => video.getVideoPlaybackQuality().totalVideoFrames;
  const before = count();
  await new Promise((done) => setTimeout(done, 300));
  return count() > before ? [video.videoWidth, video.videoHeight] : null;
}).catch(() => null), `${name} moves`);
const member = async (page, name) => {
  await page.locator('.members .member', { hasText: name }).click();
  await page.locator('dialog').waitFor();
};
const told = (page, text) => page.locator('.note', { hasText: text }).waitFor({ timeout: 15000 });

try {
  const ada = await signUp('ada');
  await button(ada, 'Make or join a Space').first().click();
  await field(ada, 'Name of a new Space').fill('Friends');
  await button(ada, 'Make it').click();
  await ada.getByPlaceholder('Message #general').waitFor();
  await newVoice(ada, 'Lounge');
  await newVoice(ada, 'Attic');
  const space = ada.url().split('/')[4];
  const members = async (name) => {
    const page = await signUp(name);
    sql(`insert into invites (id, space, account) select gen_random_uuid(), '${space}', owner from spaces where id = '${space}' and not exists (select from invites)`);
    await page.goto(`${origin}/invite/${sql('select id from invites limit 1')}`);
    await button(page, 'Join').click();
    await page.locator('.composer').waitFor();
    return page;
  };
  const [bo, cy] = await Promise.all(['bo', 'cy'].map(members));
  assert(!(await ada.evaluate(() => performance.getEntriesByType('resource').some(({ name }) => /livekit|call\.js/.test(name)))), 'the kit is only fetched for a call');

  await enter(ada, 'Lounge');
  await insideIs(ada, 'Lounge', ['ada']);
  await insideIs(cy, 'Lounge', ['ada']);
  await enter(bo, 'Lounge');
  await insideIs(cy, 'Lounge', ['ada', 'bo']);
  await Promise.all([speaks(ada, 'bo'), speaks(bo, 'ada')]);
  // One sound for being in, and one for who comes. Nobody hears one for those who were there before.
  const cues = async (page, those) => {
    const heard = () => page.evaluate(() => window.cues);
    await eventually(async () => String(await heard()) === String(those), `the sounds ${those}`).catch(async (error) => { throw new Error(`${error.message}, and not ${await heard()}`); });
  };
  await cues(ada, [523, 659, 440]);
  await cues(bo, [523, 659]);
  await cues(cy, []);
  await button(cy, 'Home').click();
  await cy.getByRole('region', { name: 'Live now' }).getByRole('button', { name: /^Join Lounge in .*, 2 people in the call$/ }).click();
  // That joins it.
  await insideIs(ada, 'Lounge', ['ada', 'bo', 'cy']);
  await cues(ada, [523, 659, 440, 440]);
  await button(cy, 'Leave the call').first().click();
  await cues(ada, [523, 659, 440, 440, 520]);
  await cues(cy, [523, 659, 523]);
  await insideIs(cy, 'Lounge', ['ada', 'bo']);
  await button(cy, 'Home').click();
  await shot(cy, 'home-call');
  await cy.goBack();
  step('two people hear each other, and a third sees who is there, also on the home page');

  // Also for who isn't in it.
  const looks = (page, name, how) => page.locator('.inside-call li', { hasText: name }).getByLabel(how, { exact: true });
  await control(ada, 'Mute').click();
  await tile(bo, 'ada').getByLabel('Muted').waitFor();
  await looks(cy, 'ada', 'Muted').waitFor();
  assert.equal(await looks(cy, 'bo', 'Muted').count(), 0);
  await control(ada, 'Unmute').click();
  await looks(cy, 'ada', 'Muted').waitFor({ state: 'detached' });
  await tile(bo, 'ada').getByLabel('Muted').waitFor({ state: 'detached' });
  await speaks(bo, 'ada');
  await control(ada, 'Deafen: hear nobody').click();
  await eventually(() => ada.evaluate(() => window.sounds.some((sound) => sound.srcObject) && window.sounds.every((sound) => sound.muted || !sound.srcObject)), 'nothing is heard');
  await tile(bo, 'ada').getByLabel('Muted').waitFor();
  await tile(bo, 'ada').getByLabel('Deafened').waitFor();
  await looks(cy, 'ada', 'Deafened').waitFor();
  await shot(cy, 'call-deafened');
  await control(ada, 'Hear the call again').click();
  await looks(cy, 'ada', 'Deafened').waitFor({ state: 'detached' });
  await eventually(() => ada.evaluate(() => window.sounds.some((sound) => !sound.muted && !sound.paused)), 'they are heard again');
  await speaks(bo, 'ada');
  await tile(ada, 'bo').hover();
  await tile(ada, 'bo').getByLabel('How loud bo is for you').fill('70');
  await eventually(() => ada.evaluate(() => window.sounds.some((sound) => Math.abs(sound.volume - 0.7) < 0.01)), 'they are quieter from the call itself');
  await shot(ada, 'call-loud');
  await member(ada, 'bo');
  await ada.getByLabel('How loud they are for you').fill('30');
  await eventually(() => ada.evaluate(() => window.sounds.some((sound) => Math.abs(sound.volume - 0.3) < 0.01)), 'they are quieter');
  await ada.keyboard.press('Escape');
  step('mute, deafen and how loud someone is');

  await control(ada, 'Turn the camera on').click();
  await moving(ada, 'You');
  await moving(bo, 'ada');
  await control(bo, 'Turn the camera on').click();
  await moving(ada, 'bo');
  await shot(ada, 'call-cameras');
  await button(bo, 'How to share').click();
  await bo.getByRole('switch', { name: "Share the computer's sound too" }).click();
  await button(bo, 'How to share').click();
  await bo.getByRole('switch', { name: "Share the computer's sound too", checked: true }).click();
  await control(bo, 'Share a screen').click();
  const size = await moving(ada, "bo's screen");
  await ada.locator('.tile[data-big][data-screen]').waitFor();
  await shot(ada, 'call-screen');
  await looks(cy, 'bo', 'Shares a screen').waitFor();
  await button(cy, 'Home').click();
  await cy.getByRole('region', { name: 'Live now' }).getByText('Screen shared').waitFor();
  await shot(cy, 'home-screen');
  await cy.goBack();
  // What plays there is as loud as they want, and the voice stays as it was.
  if (await tile(ada, "bo's screen").locator('.loud').count()) {
    await tile(ada, "bo's screen").getByLabel("How loud bo's screen is for you").fill('20');
    await eventually(() => ada.evaluate(() => window.sounds.some((sound) => Math.abs(sound.volume - 0.2) < 0.01) && window.sounds.some((sound) => Math.abs(sound.volume - 0.3) < 0.01)), 'only the screen is quieter');
    step('a shared screen has a volume of its own');
  } else console.log('--  this browser shares no sound with a tab');
  // In a window of its own, also while the call itself isn't on the screen.
  const [own] = await Promise.all([ada.context().waitForEvent('page'), button(ada, 'In a window of its own').click()]);
  await open(ada, 'general');
  const played = () => own.evaluate(() => document.querySelector('video')?.getVideoPlaybackQuality().totalVideoFrames ?? 0);
  const before = await played();
  await eventually(async () => (await played()) > before + 5, 'it moves there');
  await open(ada, 'Lounge');
  await moving(ada, "bo's screen");
  // Small ones are sent small.
  await eventually(async () => (await moving(ada, 'bo'))[0] <= 640, 'a small picture is a small stream');
  await button(ada, "Show everyone the same size").click();
  await ada.locator('.tile[data-big]').waitFor({ state: 'detached' });
  await control(bo, 'Stop sharing').click();
  await tile(ada, "bo's screen").waitFor({ state: 'detached' });
  await eventually(() => own.isClosed(), 'its window goes with it');
  step(`cameras and a shared screen (${size.join(' by ')})`);

  // A video for everyone. Nothing of it goes through the call.
  const together = async (page, link) => {
    await control(page, 'Play something together').click();
    await field(page, 'Link').fill(link);
    await page.locator('dialog .main').click();
  };
  const film = (page) => page.getByRole('region', { name: 'Watching together' });
  const player = (page) => page.frames().find((frame) => frame.url().startsWith('https://www.youtube-nocookie.com/embed/'))?.evaluate(() => window.player?.()).catch(() => null);
  const plays = (page, good, what) => eventually(async () => { const now = await player(page); return now && good(now); }, what);
  await together(ada, 'https://youtu.be/');
  await ada.getByText("That isn't a link to a YouTube video or to a file.").waitFor();
  await field(ada, 'Link').fill('https://youtu.be/dQw4w9WgXcQ');
  await button(ada, 'Start watching').click();
  await Promise.all([ada, bo].map((page) => film(page).getByText('Cats for five minutes').waitFor()));
  await Promise.all([ada, bo].map((page) => plays(page, ({ at, state }) => state === 1 && at > 0.5, 'it plays')));
  await shot(bo, 'call-film');
  await film(bo).getByLabel('Where it is, for everyone').fill('100');
  await plays(ada, ({ at }) => at >= 99 && at < 110, 'moved for everyone');
  await film(bo).getByRole('button', { name: 'Pause for everyone' }).click();
  await plays(ada, ({ state }) => state === 2, 'paused for everyone');
  await film(ada).getByLabel('How loud it is for you').fill('40');
  await plays(ada, ({ volume }) => volume === 40, 'quieter here');
  await plays(bo, ({ volume }) => volume === 100, 'and only here');
  // Who comes later is told.
  await enter(cy, 'Lounge');
  await plays(cy, ({ at, state }) => state === 2 && at >= 99 && at < 115, 'the same for who joins');
  await film(ada).getByRole('button', { name: 'Play for everyone' }).click();
  await plays(cy, ({ state }) => state === 1, 'and on it goes');
  await film(cy).getByRole('button', { name: 'Stop watching together' }).click();
  await Promise.all([ada, bo, cy].map((page) => film(page).waitFor({ state: 'detached' })));
  step('a video together');

  // A song, from another site: nobody's browser goes there before they say so.
  const music = (page) => page.getByRole('region', { name: 'Listening together' });
  const listens = (page) => page.evaluate(() => window.sounds.filter((sound) => sound.src.startsWith('https://cats.example/')).map((sound) => ({ at: sound.currentTime, paused: sound.paused, loud: sound.volume, muted: sound.muted })).at(-1));
  await together(ada, 'https://cats.example/My%20song.wav');
  await eventually(async () => (await listens(ada))?.at > 1, 'it plays for who chose it');
  await music(bo).getByText('cats.example').waitFor();
  assert.equal(await listens(bo), undefined, 'not yet');
  await shot(bo, 'call-song-ask');
  await music(bo).getByRole('button', { name: 'Play it' }).click();
  await eventually(async () => { const [one, two] = await Promise.all([listens(bo), listens(ada)]); return one && !one.paused && one.loud === 0.6 && Math.abs(one.at - two.at) < 1.5; }, 'at the same point, and not too loud');
  // It goes on while one writes elsewhere.
  await open(bo, 'general');
  await bo.locator('.composer textarea').fill('what a song');
  const then = (await listens(bo)).at;
  await wait(1000);
  assert((await listens(bo)).at > then + 0.5, 'it goes on');
  await music(bo).getByText('My song.wav').waitFor();
  await shot(bo, 'call-song');
  await button(bo, 'Deafen: hear nobody').first().click();
  await eventually(async () => (await listens(bo)).muted, 'deafened to that too');
  await button(bo, 'Hear the call again').first().click();
  await bo.locator('.composer textarea').fill('');
  await open(bo, 'Lounge');
  await bo.evaluate(() => (window.cues = []));
  await cy.evaluate(() => (window.cues = []));
  await button(cy, 'Leave the call').first().click();
  await cues(bo, [520]);
  await cues(cy, [523]);
  await music(cy).waitFor({ state: 'detached' });
  await music(bo).getByRole('button', { name: 'Stop listening together' }).click();
  await music(ada).waitFor({ state: 'detached' });
  await insideIs(ada, 'Lounge', ['ada', 'bo']);
  step('a song together');

  // A watch party that is on: whoever is there can start it with one press.
  const local = (at) => new Date(at - new Date(at).getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
  await button(ada, 'Events').click();
  await button(ada, 'New event').click();
  await field(ada, 'Title').fill('Film night');
  await field(ada, 'Starts').fill(local(Date.now() - 120_000));
  await field(ada, 'Ends (optional)').fill(local(Date.now() + 3_600_000));
  await field(ada, 'Where').selectOption({ label: '#Lounge' });
  await field(ada, 'Play something together').selectOption({ label: 'Watch together (video in the call)' });
  await field(ada, 'Link to play').fill('https://youtu.be/dQw4w9WgXcQ');
  await button(ada, 'Create event').click();
  await open(ada, 'Lounge');
  await bo.locator('.party', { hasText: 'Film night is on now.' }).waitFor();
  await shot(bo, 'call-party');
  await button(bo, 'Start watching').click();
  await plays(ada, ({ state }) => state === 1, 'it plays for everyone');
  assert.equal(await bo.locator('.party').count(), 0);
  await film(ada).getByRole('button', { name: 'Stop watching together' }).click();
  await button(ada, 'Not now').click();
  await bo.locator('.party').waitFor();
  await button(bo, 'Not now').click();
  step('a watch party');

  await member(ada, 'bo');
  await ada.getByRole('switch', { name: 'Muted by a moderator' }).click();
  await control(bo, 'A moderator muted you').waitFor();
  await tile(ada, 'bo').getByLabel('Muted').waitFor();
  // Whatever their app does, LiveKit takes no more sound from them.
  await ada.getByRole('switch', { name: 'Muted by a moderator' }).click();
  await control(bo, 'Unmute').click();
  await speaks(ada, 'bo');
  step('muted by a moderator, and not any more');

  await field(ada, 'In the call of').selectOption({ label: 'Attic' });
  await insideIs(cy, 'Attic', ['bo']);
  await bo.locator('.stage .tile').first().waitFor();
  assert.equal(await bo.locator('.chat > header h2').textContent(), 'Attic', 'the screen goes along');
  await insideIs(cy, 'Lounge', ['ada']);
  await button(ada, 'Take them out of the call').click();
  await told(bo, 'You were taken out of the call.');
  await insideIs(cy, 'Attic', []);
  await ada.keyboard.press('Escape');
  step('moved, and taken out');

  // A key to talk.
  await you(bo, 'Settings');
  await bo.getByRole('tab', { name: 'Calls' }).click();
  await field(bo, 'Microphone').waitFor();
  await bo.getByRole('switch', { name: 'Hold a key to talk' }).click();
  await button(bo, 'Hold to talk: change the key').click();
  await bo.keyboard.press('KeyG');
  await bo.locator('dialog kbd', { hasText: /^G$/ }).waitFor();
  // The made-up microphone is heard, and with other switches too.
  const level = () => bo.getByRole('meter', { name: 'How loud you are' }).getAttribute('aria-valuenow').then(Number).catch(() => 0);
  await button(bo, 'Test the microphone').click();
  await eventually(async () => (await level()) > 20, 'the meter moves');
  await bo.getByRole('switch', { name: 'Take out noise' }).click();
  await bo.getByRole('switch', { name: 'Hear myself' }).click();
  await eventually(async () => (await level()) > 20, 'and again with other choices');
  await eventually(() => bo.evaluate(() => window.sounds.some((sound) => sound.srcObject && !sound.paused && !sound.muted)) , 'they hear themselves');
  await shot(bo, 'call-settings');
  await button(bo, 'Stop the test').click();
  await bo.evaluate(() => (window.cues = []));
  await button(bo, 'Play a test sound').click();
  await cues(bo, [523, 784]);
  await button(bo, 'Deafen / undeafen: change the key').click();
  await bo.keyboard.press('Control+KeyH');
  await bo.locator('dialog kbd', { hasText: 'Ctrl+H' }).waitFor();
  await field(bo, 'How loud everyone is').fill('50');
  await bo.keyboard.press('Escape');
  await enter(bo, 'Lounge');
  await tile(ada, 'bo').getByLabel('Muted').waitFor();
  await wait(1500);
  assert.equal(await tile(ada, 'bo').getByLabel('Muted').count(), 1, 'silent until the key is held');
  await bo.keyboard.down('KeyG');
  await speaks(ada, 'bo');
  await bo.keyboard.up('KeyG');
  await tile(ada, 'bo').getByLabel('Muted').waitFor();
  await bo.locator('.composer textarea').press('KeyG');
  assert.equal(await bo.locator('.composer textarea').inputValue(), 'g', 'a letter in a message is a letter');
  await bo.keyboard.press('Control+KeyH');
  await control(bo, 'Hear the call again').waitFor();
  await bo.keyboard.press('Control+KeyH');
  await control(bo, 'Deafen: hear nobody').waitFor();
  await eventually(() => bo.evaluate(() => window.sounds.some((sound) => Math.abs(sound.volume - 0.5) < 0.01)), 'everyone is quieter');
  step('a key to talk, one to deafen, and the microphone tried');

  // The same person on another device.
  const second = await bo.context().newPage();
  await second.goto(bo.url());
  await button(second, 'Join here instead').click();
  await second.locator('.stage .tile').nth(1).waitFor();
  await told(bo, 'You joined the call on another device');
  await insideIs(cy, 'Lounge', ['ada', 'bo']);
  // As when its window is closed: Playwright's own way of closing doesn't tell the page.
  await second.goto('about:blank');
  await insideIs(cy, 'Lounge', ['ada']);
  step('on one device at a time, and gone when it closes');

  // What cuts one of them off later. It only counts for calls that begin after it was first set.
  const line = await cy.context().newCDPSession(cy);
  await line.send('Network.enable');
  const wifi = (on) => line.send('Network.emulateNetworkConditions', { offline: !on, latency: 1, downloadThroughput: 1e8, uploadThroughput: 1e8, packetLoss: on ? 0 : 100, packetQueueLength: 1000 });
  await wifi(true);

  // LiveKit falls over.
  fallen = true;
  execFileSync('docker', ['compose', '-f', join(import.meta.dirname, 'compose.yml'), 'restart', '-t', '1', 'livekit'], { stdio: 'ignore' });
  await enter(cy, 'Lounge');
  await eventually(async () => (await ada.locator('.tile').count()) === 2 && (await cy.locator('.tile').count()) === 2, 'the call comes back', 60);
  await speaks(cy, 'ada');
  await insideIs(ada, 'Lounge', ['ada', 'cy']);
  fallen = false;
  step('back by itself after LiveKit was restarted');

  // One of them loses their connection, for a moment and for longer, as when a phone leaves the Wi-Fi.
  /** How much sound someone gets. It only grows while the other is really heard. */
  const heard = (page) => page.evaluate(async () => {
    const sound = window.sounds.filter(({ srcObject }) => srcObject?.active && srcObject.getAudioTracks().some(({ readyState }) => readyState === 'live')).at(-1);
    if (!sound) return 0;
    const context = new AudioContext();
    const meter = context.createAnalyser();
    context.createMediaStreamSource(sound.srcObject).connect(meter);
    let loudest = 0;
    for (const until = Date.now() + 2000; Date.now() < until; await new Promise((done) => setTimeout(done, 50))) {
      const wave = new Float32Array(meter.fftSize);
      meter.getFloatTimeDomainData(wave);
      loudest = Math.max(loudest, ...wave.map(Math.abs));
    }
    await context.close();
    return loudest;
  });
  const hears = (page, who) => eventually(async () => (await heard(page)) > 0.01, `${who} is heard`, 60);
  const talking = () => Promise.all([hears(ada, 'cy'), hears(cy, 'ada')]);
  await eventually(async () => (await cy.locator('.tile').count()) === 2, 'both are there');
  await talking();
  fallen = true;
  for (const [seconds, muted] of [[4, false], [45, true]]) {
    await wifi(false);
    await eventually(async () => (await heard(ada)) < 0.001, `nothing comes from who is away for ${seconds} s`, 20);
    // Muted while they are away: nobody may hear them when they are back.
    if (muted) await control(cy, 'Mute').click();
    await wait(seconds * 1000);
    await wifi(true);
    const back = Date.now();
    if (muted) {
      await hears(cy, 'ada');
      await tile(ada, 'cy').waitFor();
      for (let times = 0; times < 3; times++) assert((await heard(ada)) < 0.001, 'still muted');
      await control(cy, 'Unmute').click();
    }
    await talking();
    await eventually(async () => String((await inside(ada, 'Lounge')).sort()) === 'ada,cy', 'both are in it', 30);
    assert.equal(sql('select count(*) from calls'), '2');
    step(`back by itself after ${seconds} s without a connection, ${((Date.now() - back) / 1000).toFixed(0)} s later`);
  }
  // LONG=minutes: a call that lasts, with one page out of sight, that then loses its connection. By then what let
  // them in has run out.
  if (process.env.LONG) {
    await cy.evaluate(() => {
      Object.defineProperty(document, 'hidden', { value: true, configurable: true });
      Object.defineProperty(document, 'visibilityState', { value: 'hidden', configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    });
    let times = 0;
    for (const until = Date.now() + process.env.LONG * 60_000; Date.now() < until; await wait(20_000), times++) {
      for (const page of [ada, cy]) assert((await heard(page)) > 0.01, `heard after ${times * 20} s`);
      assert.deepEqual((await inside(ada, 'Lounge')).sort(), ['ada', 'cy']);
    }
    step(`${process.env.LONG} minutes, heard each of ${times} times`);
    await wifi(false);
    await wait(45_000);
    await wifi(true);
    await talking();
    step('and back after a lost connection even then');
  }
  fallen = false;

  // The channel becomes private while someone is in it.
  await channel(ada, 'Lounge').hover();
  await button(ada, 'Settings of Lounge').click();
  await ada.getByRole('tab', { name: 'Who may do what' }).click();
  await field(ada, 'Join voice channels').selectOption('deny');
  await told(cy, 'You were taken out of the call.');
  await insideIs(ada, 'Lounge', ['ada']);
  await ada.keyboard.press('Escape');
  await button(ada, 'Leave the call').click();
  await insideIs(ada, 'Lounge', []);
  // LiveKit may still name them for a moment.
  await eventually(() => sql('select count(*) from calls') === '0', 'nobody is kept in the call');
  step('put out when they may not be there any more, and leaving');

  // On a phone.
  const phone = await device('ada', { viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true, userAgent: 'Mozilla/5.0 (Linux; Android 16; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Mobile Safari/537.36' });
  await phone.goto(origin);
  await field(phone, 'Name').fill('ada');
  await field(phone, 'Password').fill('correct horse battery');
  await button(phone, 'Sign in').click();
  await phone.locator('.rail .space:not(.dms, .add)').first().click();
  await enter(phone, 'Lounge');
  assert.equal(await phone.locator('.composer').count(), 0, 'the call has the screen to itself');
  // What keeps the browser awake once the phone is locked (`locked.mjs` does that on a real Android), and only a phone's.
  const playing = (page) => page.evaluate(() => [navigator.mediaSession.metadata?.title ?? '', navigator.mediaSession.playbackState]);
  await eventually(async () => String(await playing(phone)) === 'In a call,playing', 'the phone knows of the call');
  assert.deepEqual(await playing(ada), ['', 'none']);
  await control(phone, 'Turn the camera on').click();
  await moving(phone, 'You');
  await shot(phone, 'call-phone');
  await button(phone, 'Back to the channels').click();
  await shot(phone, 'call-phone-list');
  await open(phone, 'general');
  await phone.locator('.chat .callbar').waitFor();
  await shot(phone, 'call-phone-chat');
  step('on a phone');

  // Calls move to another address. A page that was open keeps the old one until it is loaded again, the usual way.
  await button(phone, 'Leave the call').click();
  await eventually(async () => String(await playing(phone)) === ',none', 'and that it is over');
  await open(ada, 'Lounge');
  moved = true;
  await server.down();
  server.set({ PURRLOR_LIVEKIT: LIVEKIT.PURRLOR_LIVEKIT.replace('127.0.0.1', 'localhost') });
  await server.up();
  await eventually(async () => {
    if (await button(ada, 'Join the call').isVisible()) await button(ada, 'Join the call').click();
    return ada.locator('.note', { hasText: 'Reload this page to join the call.' }).first().isVisible();
  }, 'it says what to do', 30);
  await ada.reload();
  await enter(ada, 'Lounge');
  moved = false;
  step('at a new address, after a reload');
} catch (error) {
  console.error(error);
  process.exitCode = 1;
  if (process.env.SHOTS) await Promise.all(browser.contexts().flatMap((context, at) => context.pages().map((page) => page.screenshot({ path: join(process.env.SHOTS, `end-${at}.png`) }).catch(() => {}))));
} finally {
  for (const line of new Set(wrong)) console.log('the page said:', line);
  if (wrong.length) process.exitCode = 1;
  await browser.close();
  await server.drop();
  rmSync(folder, { recursive: true });
}
