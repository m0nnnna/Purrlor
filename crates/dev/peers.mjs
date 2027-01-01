// Two real servers that know each other, with the real screens on both: approving each other on the command line,
// joining a Space next door, talking, files, DMs, posts, one of them being away, and parting again.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs      (both in crates/)
//   node crates/dev/peers.mjs                              (needs apps/web's npm ci, for Playwright)
//
// About a minute. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { chromium, start } from './server.mjs';

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const eventually = async (look, what) => {
  for (let tries = 0; tries < 200; tries++) {
    const found = await look();
    if (found) return found;
    await wait(100);
  }
  assert.fail(what);
};
/** A picture in one colour. */
function png(width, height, color) {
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
  const line = Buffer.from([0, ...Array(width).fill(color).flat()]);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), chunk('IDAT', deflateSync(Buffer.concat(Array(height).fill(line)))), chunk('IEND', Buffer.alloc(0))]);
}

const web = { PURRLOR_WEB: join(import.meta.dirname, '../target/web') };
const servers = await Promise.all([start('purr', { ...web, PURRLOR_DOMAIN: 'purr.test' }), start('meow', { ...web, PURRLOR_DOMAIN: 'meow.test' })]);
const [purr, meow] = servers;
const browser = await chromium.launch();
const wrong = [];
const shot = async (page, name) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `peers-${name}.png`) });
const button = (page, name) => page.getByRole('button', { name, exact: true });
const field = (page, name) => page.getByLabel(name, { exact: true });
const message = (page, text) => page.locator('.line .row').filter({ has: page.locator('.text', { hasText: text }) });
const seen = (page, text) => message(page, text).first().waitFor();
const post = (page, text) => page.locator('article.post:not(.unsent)').filter({ has: page.locator('.text', { hasText: text }) });
const say = async (page, text) => {
  await page.locator('.composer textarea').fill(text);
  await page.locator('.composer textarea').press('Enter');
};
const pages = [];
async function signUp(server, name) {
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark' })).newPage();
  page.setDefaultTimeout(10_000);
  pages.push([name, page]);
  page.on('pageerror', (error) => wrong.push(`${name}: ${error.message}`));
  page.on('console', (line) => ['error', 'warning'].includes(line.type()) && !/Failed to load resource|WebSocket (connection|is already)|preload/.test(line.text()) && wrong.push(`${name}: ${line.text()}`));
  await page.goto(server.origin);
  await button(page, 'Make an account').click();
  await field(page, 'Name').fill(name);
  await field(page, 'Password').fill('correct horse battery');
  await button(page, 'Make account').click();
  await page.locator('.shell').waitFor();
  return page;
}
const step = (what) => console.log(`${((performance.now() - began) / 1000).toFixed(1)} s  ${what}`);
const began = performance.now();

try {
  // Each admin asks who the other is, compares, and approves.
  const list = (server) => server.run('peers').toString();
  for (const [server, other, name] of [[purr, meow, 'meow.test'], [meow, purr, 'purr.test']]) {
    const said = server.run('peers', 'add', other.origin).toString();
    const print = said.match(/^ {4}([0-9a-f]{4}(?: [0-9a-f]{4}){7})$/m)?.[1];
    assert(print && said.includes(name), said);
    assert(list(other).includes(print), 'the other admin sees the same');
    const other_ = print.replace(/^./, (first) => (first === '0' ? '1' : '0'));
    assert.throws(() => server.run('peers', 'add', other.origin, other_), 'not with another fingerprint');
    assert(server.run('peers', 'add', other.origin, ...print.split(' ')).toString().includes('approved'));
  }
  const heard = (server) => server.sql('select count(*) from peers where heard_at is not null');
  await eventually(() => heard(purr) === '1' && heard(meow) === '1', 'they meet');
  step('two servers know each other');

  const [mochi, luna] = await Promise.all([signUp(purr, 'mochi'), signUp(meow, 'luna')]);
  await button(mochi, 'Make or join a Space').first().click();
  await field(mochi, 'Name of a new Space').fill('The Cat Club');
  await button(mochi, 'Make it').click();
  await mochi.getByPlaceholder('Message #general').waitFor();
  await say(mochi, 'Before anyone came');
  await seen(mochi, 'Before anyone came');
  await mochi.locator('.channels .title').click();
  await mochi.getByRole('tab', { name: 'Invites' }).click();
  await button(mochi, 'Make a link and copy it').click();
  await mochi.locator('.things li').first().waitFor();
  await mochi.keyboard.press('Escape');
  const link = `${purr.origin}/invite/${purr.sql('select id from invites')}`;

  // The link leads to the other server. Pasted at home it is the invite of a Space next door.
  await button(luna, 'Make or join a Space').first().click();
  await field(luna, 'Or an invite link').fill(link);
  await button(luna, 'Look at the invite').click();
  await luna.getByRole('dialog', { name: 'Join The Cat Club?' }).getByText('1 member, on purr.test').waitFor();
  await shot(luna, 'invite');
  await button(luna, 'Join').click();
  await seen(luna, 'Before anyone came');
  await luna.locator('.channels .title small', { hasText: 'purr.test' }).waitFor();
  await say(luna, 'Hello from **next door**');
  await message(mochi, 'Hello from next door').locator('b', { hasText: 'next door' }).waitFor();
  // Everyone is called by a whole name on the other side, and a short one at home.
  await mochi.locator('.member', { hasText: 'luna:meow.test' }).waitFor();
  assert.equal((await luna.locator('.member .name', { hasText: 'luna' }).textContent()).trim(), 'luna');
  await luna.locator('.member .name', { hasText: 'mochi:purr.test' }).waitFor();
  await say(mochi, 'Welcome @luna:meow.test');
  await message(luna, 'Welcome').locator('.mention').waitFor();
  step('a Space next door');

  // A picture, each way. Each looks at it on their own server.
  for (const [from, to, server, color] of [[luna, mochi, purr, [200, 90, 130]], [mochi, luna, meow, [90, 130, 200]]]) {
    const chooser = from.waitForEvent('filechooser');
    await button(from, 'Attach files').click();
    await (await chooser).setFiles([{ name: 'cat.png', mimeType: 'image/png', buffer: png(320, 200, color) }]);
    await from.waitForFunction(() => document.querySelector('.chosen li') && !document.querySelector('.chosen progress'));
    await say(from, `Look, in ${color[0]}`);
    const picture = message(to, `Look, in ${color[0]}`).locator('img').first();
    await eventually(() => picture.evaluate((img) => img.complete && img.naturalWidth > 0).catch(() => false), 'the picture shows');
    assert(new URL(await picture.evaluate((img) => img.src)).origin === server.origin);
  }
  await shot(luna, 'space');
  step('pictures');

  // Someone neither has met, found on the other server while their name is typed.
  const nova = await signUp(purr, 'novabright');
  const orin = await signUp(meow, 'orin');
  await button(orin, 'Write to someone').click();
  await field(orin, 'Find someone').pressSequentially('nov', { delay: 60 });
  await orin.locator('.found-person', { hasText: '@novabright:purr.test' }).waitFor();
  await shot(orin, 'found');
  await field(orin, 'Find someone').press('Enter');
  await orin.getByText('To: novabright').waitFor();
  await button(orin, 'Write to them').click();
  await orin.getByPlaceholder('Message novabright').waitFor();
  await say(orin, 'Hello over there');
  await nova.locator('.home').getByRole('button', { name: /orin/ }).click();
  await seen(nova, 'Hello over there');
  step('someone found by name on the other server');

  // A Space that anyone may join is among those to explore there too, and its news comes along.
  await button(nova, 'Make or join a Space').first().click();
  await field(nova, 'Name of a new Space').fill('Open Garden');
  await button(nova, 'Make it').click();
  await nova.locator('.channels .title', { hasText: 'Open Garden' }).click();
  await nova.getByRole('switch', { name: 'Anyone may join' }).click();
  await button(nova, 'Save').click();
  await nova.getByText('Saved.').waitFor();
  await nova.keyboard.press('Escape');
  await nova.locator('.channels').getByRole('button', { name: 'News' }).click();
  await button(nova, 'Write').click();
  await nova.getByRole('textbox', { name: 'News' }).fill('Bring your own watering can');
  await button(nova, 'Save').click();
  await nova.locator('.news .text').waitFor();
  await button(orin, 'Home').click();
  const garden = orin.locator('.to-join', { hasText: 'Open Garden' });
  await garden.getByText('1 member, on purr.test').waitFor();
  await button(garden, 'Join Open Garden').click();
  await orin.locator('.news .text', { hasText: 'Bring your own watering can' }).waitFor();
  step('a Space found on the other server, with its news');

  // An encrypted DM across.
  await mochi.locator('.member', { hasText: 'luna:meow.test' }).click();
  await button(mochi, 'Write to luna:meow.test').click();
  await mochi.getByPlaceholder('Message luna:meow.test').waitFor();
  await say(mochi, 'A secret for you');
  await luna.getByRole('button', { name: /^Direct messages, 1 unread/ }).click();
  await luna.locator('.channel.dm button', { hasText: 'mochi:purr.test' }).click();
  await luna.getByPlaceholder('Message mochi:purr.test').waitFor();
  await seen(luna, 'A secret for you');
  await say(luna, 'And one back');
  await seen(mochi, 'And one back');
  for (const server of servers) assert.equal(server.sql("select count(*) from messages where text like '%secret for you%' or position('secret for'::bytea in secret) > 0"), '0');
  await shot(luna, 'dm');
  step('a DM');

  // A profile, a post and what is under it.
  await mochi.goto(`${purr.origin}/following`);
  const form = mochi.locator('.column > .writer');
  await form.getByLabel('Who sees it').selectOption({ label: 'Everyone' });
  await form.locator('textarea').fill('A nap in the sun');
  await form.getByRole('button', { name: 'Post', exact: true }).click();
  await post(mochi, 'A nap in the sun').waitFor();
  await luna.goto(`${meow.origin}/u/mochi:purr.test`);
  await post(luna, 'A nap in the sun').waitFor();
  await button(luna, 'Follow').click();
  await button(luna, 'Following').waitFor();
  await post(luna, 'A nap in the sun').getByRole('button', { name: /^Like/ }).click();
  await eventually(() => purr.sql('select likes from posts') === '1', 'the like got there');
  await luna.goto(`${meow.origin}/following`);
  await post(luna, 'A nap in the sun').waitFor();
  await shot(luna, 'home');
  await mochi.goto(`${purr.origin}/activity`);
  await mochi.getByText('luna:meow.test').first().waitFor();
  await shot(mochi, 'activity');
  step('posts');

  // The Space's server goes away. What was said can be read, and what is written waits.
  const space = `/s/${purr.sql("select id from spaces where name = 'The Cat Club'")}`;
  await luna.goto(`${meow.origin}${space}`);
  await seen(luna, 'Before anyone came');
  await purr.down();
  await say(luna, 'Is anybody there');
  await message(luna, 'Is anybody there').waitFor();
  await wait(2000);
  await luna.reload();
  await seen(luna, 'Before anyone came');
  await seen(luna, 'Is anybody there');
  await shot(luna, 'away');
  assert.equal(meow.sql("select count(*) from messages where text = 'Is anybody there'"), '0');
  await purr.up();
  await mochi.goto(`${purr.origin}${space}`);
  await seen(mochi, 'Is anybody there');
  await luna.waitForFunction(() => !document.querySelector('[data-sending]'));
  assert.equal(purr.sql("select count(*) from messages where text = 'Is anybody there'"), '1');
  step('away and back');

  // Parting. Nothing of it stays, and nobody of it. A DM that lives here does, for whoever is here.
  purr.run('peers', 'remove', 'meow.test');
  await mochi.locator('.member', { hasText: 'luna:meow.test' }).waitFor({ state: 'detached' });
  meow.run('peers', 'remove', 'purr.test');
  const left = () => meow.sql("select 'space ' || name || ' of ' || home from spaces where home is not null union all select 'post ' || text from posts union all select 'peer ' || domain from peers");
  await eventually(() => left() === '', 'the copies are gone').catch((error) => assert.fail(`${error.message}: ${left()}`));
  await luna.goto(`${meow.origin}${space}`);
  await luna.locator('.shell').waitFor();
  // Its own copy may show for a moment, until the server says that it is gone.
  await luna.getByText('Before anyone came').waitFor({ state: 'detached' });
  assert(list(meow).includes('meow.test'));
  step('parted');
  assert.deepEqual(wrong, []);
  console.log('passed');
} catch (error) {
  for (const [name, page] of pages) await shot(page, `failed-${name}`);
  throw error;
} finally {
  await browser.close();
  await Promise.all(servers.map((server) => server.drop()));
}
