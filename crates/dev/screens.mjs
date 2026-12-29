// The real screens in a real browser against the real server: people signing up, talking and running a Space.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs     (in crates/)
//   node crates/dev/screens.mjs [part]                    (needs apps/web's npm ci, for Playwright)
//
// Each part is a story with people of its own, and they run side by side. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';
import { join } from 'node:path';
import { chromium, passkeyDevice, seed, start } from './server.mjs';

const only = process.argv[2];
const server = await start('screens', { PURRLOR_WEB: join(import.meta.dirname, '../target/web') });
const { origin, sql } = server;
const browser = await chromium.launch();
const password = 'correct horse battery';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const wrong = [];

/** A device of one person's. Anything the page complains about fails the test. */
async function device(name, options = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', ...options });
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

const parts = {
  /** Two people talk: formatting, replies, edits, deletions, unread badges and what is new. */
  async talk() {
    const mochi = await signUp('mochi');
    await shot(mochi, 'welcome');
    await makeSpace(mochi, 'The Cat Club');
    const link = await invite(mochi);
    const pepper = await signUp('pepper');
    await join_(pepper, link);
    await pepper.getByPlaceholder('Message #general').waitFor();

    await say(mochi, 'Hello **there**, see https://example.com and `code`');
    await seen(pepper, 'Hello there');
    assert.equal(await message(pepper, 'Hello there').locator('.text b').textContent(), 'there');
    assert.equal(await message(pepper, 'Hello there').locator('.text a').getAttribute('href'), 'https://example.com');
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
  await server.drop();
}
