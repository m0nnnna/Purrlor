// How fast the web app is, against the plan's targets. Run it alone, on the full build:
//
//   node dev/web.mjs && cargo build --release -p purrlor-server && node dev/speed.mjs    (in crates/)
//
// "A phone" is imitated as for today's app in apps/web/perf: a processor slowed down four times, on 4G.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { everything, chromium, seed, start } from './server.mjs';

const server = await start('speed', { PURRLOR_WEB: process.env.PURRLOR_WEB ?? join(import.meta.dirname, '../target/web') }, 'release');
const { origin, sql } = server;
const browser = await chromium.launch();
const median = (all) => all.toSorted((a, b) => a - b)[all.length >> 1];
const phone = { cpu: 4, network: { offline: false, latency: 100, downloadThroughput: 1.25e6, uploadThroughput: 375e3 } };
const results = [];
const note = (what, value, unit, target) => results.push({ what, value: `${Math.round(value * 100) / 100} ${unit}`, target: target ? `${target} ${unit}` : 'none', ok: !target || value <= target ? 'yes' : 'NO' });

try {
  const first = await browser.newContext();
  await everything(first);
  const page = await first.newPage();
  await page.goto(origin);
  await page.getByRole('button', { name: 'Make an account' }).click();
  await page.getByLabel('Name', { exact: true }).fill('mochi');
  await page.getByLabel('Password', { exact: true }).fill('correct horse battery');
  await page.getByRole('button', { name: 'Make account' }).click();
  await page.getByRole('button', { name: 'Make or join a Space' }).first().click();
  await page.getByLabel('Name of a new Space').fill('Busy');
  await page.getByRole('button', { name: 'Make it' }).click();
  await page.getByPlaceholder('Message #general').waitFor();
  const [, , , , space, general] = page.url().split('/');
  // A video on WATCH, put there like any other, for many to be made of.
  const folder = mkdtempSync(join(tmpdir(), 'purrlor-speed-'));
  const clip = join(folder, 'clip.webm');
  execFileSync('ffmpeg', ['-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc=size=1280x720:rate=25:duration=3', '-c:v', 'libvpx', '-b:v', '1M', '-deadline', 'realtime', clip]);
  await page.getByRole('button', { name: 'WATCH', exact: true }).click();
  await page.getByRole('button', { name: 'Put a video on WATCH' }).click();
  const chooser = page.waitForEvent('filechooser');
  await page.getByRole('button', { name: 'Choose an MP4 or WebM' }).click();
  await (await chooser).setFiles(clip);
  await page.getByLabel('Title', { exact: true }).fill('The first video');
  await page.locator('.thumb-choice img').waitFor();
  await page.getByRole('button', { name: 'Post', exact: true }).click();
  await page.locator('.video-card img').waitFor();
  rmSync(folder, { recursive: true });
  // Many Spaces and channels, as the tests of today's app had, with messages in ten of this Space's.
  const me = sql("select id from accounts where name = 'mochi'");
  sql(`do $$ declare s uuid; begin
    for i in 1..49 loop
      s := gen_random_uuid();
      insert into spaces (id, name, owner) values (s, 'Space ' || i, '${me}');
      insert into roles select s, s, name, color, position, can from roles where id = '${space}';
      insert into logs (id) values ('s/' || s);
      insert into members (space, account, since) values (s, '${me}', 0);
      insert into channels (id, space, name, position) select gen_random_uuid(), s, 'channel-' || j, j from generate_series(1, 10) j;
    end loop;
    insert into channels (id, space, name, position) select gen_random_uuid(), '${space}', 'channel-' || j, j + 10 from generate_series(1, 9) j;
  end $$`);
  const channels = sql(`select id from channels where space = '${space}' order by position`).split('\n');
  for (const channel of channels) seed(sql, space, channel, 'mochi', channel === general ? 15000 : 300);
  // A long feed in this Space.
  sql(`with clock as (update feed_clock set last = last + 2000 returning last - 2000 as before)
    insert into posts (id, account, n, at, audience, space, text, likes, comments)
    select gen_random_uuid(), '${me}', before + i, (extract(epoch from now()) * 1000)::bigint - (2000 - i)::bigint * 400000, 'space', '${space}',
      'Post ' || i || '. ' || repeat('Words of a post that may be long. ', i * 7 % 11) || case when i % 4 = 0 then 'With **some** of it marked, and a link: https://example.invalid/' || i else '' end, i % 30, i % 7 from clock, generate_series(1, 2000) i`);
  sql(`with src as (select * from posts where title = 'The first video'), clock as (update feed_clock set last = last + 1000 returning last - 1000 as before),
    made as (insert into posts (id, account, n, at, audience, text, files, title, duration, thumbnail, views)
      select gen_random_uuid(), src.account, before + i, src.at - (1000 - i)::bigint * 400000, 'public', '', src.files, 'Video ' || i || repeat(' with a longer name', i % 4), src.duration, src.thumbnail, i from src, clock, generate_series(1, 1000) i returning id)
    insert into post_media (post, hash, embed) select made.id, m.hash, m.embed from made, post_media m, src where m.post = src.id and m.comment is null`);
  await server.down();
  await server.up();
  const state = await first.storageState();
  await first.close();

  /** Opens the app and says how long until the messages are there, and how much came. */
  const visit = async (context, how, path = `/s/${space}/${general}`) => {
    const page = await context.newPage();
    const devtools = await context.newCDPSession(page);
    await devtools.send('Network.enable');
    if (how) {
      await devtools.send('Emulation.setCPUThrottlingRate', { rate: how.cpu });
      await devtools.send('Network.emulateNetworkConditions', how.network);
    }
    let bytes = 0;
    devtools.on('Network.loadingFinished', ({ encodedDataLength }) => (bytes += encodedDataLength));
    devtools.on('Network.webSocketFrameReceived', ({ response }) => (bytes += response.payloadData.length * 0.75));
    const from = Date.now();
    await page.goto(origin + path, { waitUntil: 'commit' });
    // Looked for in every frame. Playwright's own waiting looks twice a second in the end.
    const there = await page.waitForFunction(() => [...document.querySelectorAll('.text')].some((text) => text.textContent.includes('Message 15000.')) && performance.timeOrigin + performance.now(), null, { polling: 'raf', timeout: 60000 });
    return { page, devtools, took: (await there.jsonValue()) - from, bytes };
  };

  const slow = await browser.newContext({ storageState: state, viewport: { width: 390, height: 780 }, isMobile: true, hasTouch: true });
  const new_ = await visit(slow, phone);
  note('First visit on a phone', new_.took / 1000, 's', 3);
  note('Downloaded for it', new_.bytes / 1024 / 1024, 'MB', 2);
  await new_.page.waitForTimeout(1500);
  await new_.page.close();
  note('Opened again on a phone', (await visit(slow, phone)).took / 1000, 's');

  const context = await browser.newContext({ storageState: state, viewport: { width: 1280, height: 800 } });
  const here = await visit(context);
  await here.page.waitForTimeout(1500);
  await here.page.close();
  const again = [];
  for (let i = 0; i < 5; i++) {
    const { page, took } = await visit(context);
    again.push(took);
    await page.close();
  }
  note('Opened again on this PC', median(again) / 1000, 's', 0.5);

  const { page: open, devtools } = await visit(context);
  /** Clicks through the channels and times each from the click to the frame that shows it. */
  const switches = (names) => open.evaluate(async (names) => {
    const times = [];
    for (const name of names) {
      const button = [...document.querySelectorAll('.channel > button:first-child')].find((there) => there.textContent.trim() === name);
      const from = performance.now();
      button.click();
      while (!(document.querySelector('.chat h2').textContent === name && document.querySelector('.line .text'))) await new Promise((done) => setTimeout(done, 0));
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
      times.push(performance.now() - from);
      await new Promise((done) => setTimeout(done, 250));
    }
    return times;
  }, names);
  const names = Array.from({ length: 9 }, (_, at) => `channel-${at + 1}`);
  await switches(names);
  await devtools.send('Emulation.setCPUThrottlingRate', { rate: 4 });
  const switched = await switches([...names, 'general']);
  note('Switching channels, slowed 4 times, middle one', median(switched), 'ms', 100);
  note('Switching channels, slowed 4 times, slowest', Math.max(...switched), 'ms', 150);

  /** Scrolls back for a while and gives the share of frames that came late. */
  const scroll = (speed) => open.evaluate(async (speed) => {
    const list = document.querySelector('.scroller');
    list.scrollTop = list.scrollHeight;
    await new Promise((done) => setTimeout(done, 500));
    const frames = [];
    let last = performance.now();
    const end = last + 5000;
    while (last < end) {
      list.scrollTop -= speed;
      const now = await new Promise((done) => requestAnimationFrame(done));
      frames.push(now - last);
      last = now;
    }
    return { late: (100 * frames.filter((time) => time > 20).length) / frames.length, rate: 1000 / (frames.reduce((all, time) => all + time, 0) / frames.length) };
  }, speed);
  for (const [name, speed] of [['Scrolling back at reading speed', 8], ['Scrolling back fast', 50]]) {
    const { late, rate } = await scroll(speed);
    note(`${name}, slowed 4 times, late frames at ${Math.round(rate)} fps`, late, '%', 1);
  }
  // The feed: how soon its first post is there, and whether it stays smooth while more of it arrives.
  const feeds = await open.evaluate(async () => {
    const times = [];
    for (let i = 0; i < 6; i++) {
      // The first time it is asked for. After that it is kept.
      const from = performance.now();
      [...document.querySelectorAll('.channel > button:first-child')].find((there) => there.textContent.trim() === 'Posts').click();
      while (!document.querySelector('.social article.post')) await new Promise((done) => setTimeout(done, 0));
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
      times.push(performance.now() - from);
      await new Promise((done) => setTimeout(done, 300));
      [...document.querySelectorAll('.channel > button:first-child')].find((there) => there.textContent.trim() === 'general').click();
      await new Promise((done) => setTimeout(done, 300));
    }
    return times;
  });
  note('First post in the feed, slowed 4 times', feeds[0], 'ms', 1000);
  note('The feed again, slowed 4 times, middle one', median(feeds.slice(1)), 'ms', 100);
  await open.locator('.channel button', { hasText: 'Posts' }).click();
  await open.locator('.social article.post').first().waitFor();
  /** Scrolls down the feed for a while: the share of late frames, how far it got, and the most posts drawn. */
  const down = (speed) => open.evaluate(async (speed) => {
    const list = document.querySelector('.feed');
    await new Promise((done) => setTimeout(done, 500));
    const frames = [];
    let [last, drawn] = [performance.now(), 0];
    const end = last + 8000;
    while (last < end) {
      list.scrollTop += speed;
      const now = await new Promise((done) => requestAnimationFrame(done));
      frames.push(now - last);
      last = now;
      drawn = Math.max(drawn, list.getElementsByTagName('article').length);
    }
    return { late: (100 * frames.filter((time) => time > 20).length) / frames.length, rate: 1000 / (frames.reduce((all, time) => all + time, 0) / frames.length), posts: list.getElementsByClassName('slot').length, drawn };
  }, speed);
  for (const [name, speed] of [['Scrolling the feed at reading speed', 8], ['Scrolling the feed fast', 50]]) {
    const { late, rate, posts, drawn } = await down(speed);
    note(`${name}, slowed 4 times, late frames at ${Math.round(rate)} fps (${posts} posts, ${drawn} drawn at most)`, late, '%', 1);
  }
  // WATCH: how soon its first videos are there with their pictures, and whether the grid stays smooth.
  const grids = await open.evaluate(async () => {
    const times = [];
    for (let i = 0; i < 6; i++) {
      // The first time it is asked for. After that it is kept.
      const from = performance.now();
      document.querySelector('.rail [aria-label="WATCH"]').click();
      while (!document.querySelector('.video-card img')?.complete) await new Promise((done) => setTimeout(done, 0));
      await new Promise((done) => requestAnimationFrame(() => setTimeout(done, 0)));
      times.push(performance.now() - from);
      await new Promise((done) => setTimeout(done, 300));
      document.querySelector('.rail [aria-label^="Feed"]').click();
      await new Promise((done) => setTimeout(done, 300));
    }
    return times;
  });
  note('WATCH opened first, slowed 4 times', grids[0], 'ms', 1000);
  note('WATCH again, slowed 4 times, middle one', median(grids.slice(1)), 'ms', 100);
  await open.locator('.rail [aria-label="WATCH"]').click();
  await open.locator('.video-card').first().waitFor();
  for (const [name, speed] of [['Scrolling WATCH at reading speed', 8], ['Scrolling WATCH fast', 50]]) {
    const { late, rate, posts, drawn } = await down(speed);
    note(`${name}, slowed 4 times, late frames at ${Math.round(rate)} fps (${posts} videos, ${drawn} drawn at most)`, late, '%', 1);
  }
  await devtools.send('Emulation.setCPUThrottlingRate', { rate: 1 });
  console.table(results);
} finally {
  await browser.close();
  await server.drop();
}
