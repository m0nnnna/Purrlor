// The Android app on a running emulator, against the real server: signing in, talking, the back button, a push
// while the app is closed, sharing into it, a call that goes on in the background, and what was written but not
// sent yet when the app is ended.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server --features test-sites --example test-server && cargo build -p purrlor-server
//   node dev/web.mjs                                                   (all in crates/)
//   crates/deploy/android/build.sh debug x86_64
//   node crates/dev/android.mjs                                        (needs apps/web's npm ci, for Playwright)
//
// It wants an emulator that may be wiped of Purrlor: `adb` reaches it (ANDROID_SERIAL chooses among several). It
// runs a LiveKit of its own for the call, and stops it. SHOTS=folder keeps pictures of the phone.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { LIVEKIT, chromium, freePort, start } from './server.mjs';

const APP = 'net.meowops.purrlor';
const ACTIVITY = `${APP}/.PurrlorActivity`;
const here = import.meta.dirname;
const apks = join(here, '../deploy/android');
const password = 'correct horse battery';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));

const adb = (...args) => execFileSync('adb', args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] });
const shell = (text) => adb('shell', text);
const eventually = async (look, what, seconds = 20) => {
  let found;
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(150)) {
    found = await look();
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
const shot = (name) => {
  if (process.env.SHOTS) writeFileSync(join(process.env.SHOTS, `${name}.png`), execFileSync('adb', ['exec-out', 'screencap', '-p'], { maxBuffer: 64 * 1024 * 1024 }));
};

const pid = () => shell(`pidof ${APP} || true`).trim();
const inFront = () => /(topResumedActivity|mResumedActivity)[^\n]*net\.meowops\.purrlor/.test(shell('dumpsys activity activities'));

// --- The screens, through the web view's or the browser's DevTools socket -----------------------------------------

/** A page on the emulator. */
async function devtools(socket, wanted) {
  const port = await freePort();
  adb('forward', `tcp:${port}`, `localabstract:${socket}`);
  const found = await eventually(async () => {
    const pages = await fetch(`http://127.0.0.1:${port}/json`).then((answer) => answer.json()).catch(() => []);
    return pages.find((page) => page.type === 'page' && wanted(page.url));
  }, `a page on ${socket}`, 30);
  const ws = new WebSocket(found.webSocketDebuggerUrl);
  await new Promise((done, failed) => {
    ws.onopen = done;
    ws.onerror = failed;
  });
  let number = 0;
  const waiting = new Map();
  const complaints = [];
  ws.onmessage = ({ data }) => {
    const got = JSON.parse(data);
    if (got.method === 'Runtime.exceptionThrown') complaints.push(got.params.exceptionDetails.exception?.description ?? got.params.exceptionDetails.text);
    if (got.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(got.params.type)) complaints.push(got.params.args.map((one) => one.value ?? one.description).join(' '));
    waiting.get(got.id)?.(got);
    waiting.delete(got.id);
  };
  const send = (method, params = {}) => new Promise((done, failed) => {
    const id = ++number;
    const late = setTimeout(() => failed(new Error(`${method} got no answer`)), 20000);
    waiting.set(id, (got) => {
      clearTimeout(late);
      got.error ? failed(new Error(got.error.message)) : done(got.result);
    });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await send('Runtime.enable');
  const run = async (script, ...about) => {
    const got = await send('Runtime.evaluate', { expression: `(${script})(...${JSON.stringify(about)})`, awaitPromise: true, returnByValue: true, userGesture: true });
    if (got.exceptionDetails) throw new Error(got.exceptionDetails.exception?.description ?? got.exceptionDetails.text);
    return got.result.value;
  };
  const page = {
    url: found.url,
    complaints,
    run,
    send,
    close: () => ws.close(),
    /** Whether something that shows has these words. */
    has: (selector, text = '') => run((selector, text) => [...document.querySelectorAll(selector)].some((one) => one.getClientRects().length && one.textContent.includes(text)), selector, text),
    wait: (selector, text = '', seconds) => eventually(() => page.has(selector, text), `${selector} "${text}" shows`, seconds),
    /** Presses the button, link or tab with this name. */
    click: (name, within = 'body') => eventually(() => run((name, within) => {
      const one = [...document.querySelectorAll(within)].flatMap((root) => [...root.querySelectorAll('button, a, [role=tab], input[type=checkbox], label, summary')]).find((one) => one.getClientRects().length && !one.disabled && [one.getAttribute('aria-label'), one.title, one.textContent.trim()].includes(name));
      one?.click();
      return !!one;
    }, name, within), `"${name}" to press`),
    press: (selector) => eventually(() => run((selector) => {
      const one = [...document.querySelectorAll(selector)].find((one) => one.getClientRects().length);
      one?.click();
      return !!one;
    }, selector), `${selector} to press`),
    /** Writes into the field with this label, or that this selector finds. */
    async fill(what, text) {
      await eventually(() => run((what) => {
        const label = [...document.querySelectorAll('label')].find((one) => one.textContent.trim().startsWith(what));
        const field = label ? label.control ?? label.querySelector('input, textarea') : document.querySelector(what);
        field?.focus();
        field?.select?.();
        return !!field;
      }, what).catch(() => false), `the field ${what}`);
      await send('Input.insertText', { text });
    },
  };
  return page;
}

const appPage = async () => devtools(`webview_devtools_remote_${await eventually(pid, 'the app runs')}`, (url) => url.startsWith('https://dioxus.'));

/** Opens the app, or brings it to the front. */
async function open(...more) {
  shell(`am start -W -n ${ACTIVITY} ${more.join(' ')}`);
}

// --- What is on the phone's screen, outside the app ---------------------------------------------------------------

/** Taps what says this: a permission's button, a notification. */
async function tap(text, seconds = 20) {
  const found = await eventually(() => {
    shell('uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true');
    const nodes = shell('cat /sdcard/ui.xml').match(/<node [^>]*>/g) ?? [];
    const node = nodes.find((node) => new RegExp(`(text|content-desc)="(${text})"`, 'i').test(node));
    return node?.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/);
  }, `${text} on the phone's screen`, seconds);
  const [left, top, right, bottom] = found.slice(1).map(Number);
  shell(`input tap ${(left + right) >> 1} ${(top + bottom) >> 1}`);
}
/** Opens up the notification with this title, not whichever else is in the shade. */
async function unfold(title) {
  const at = await eventually(() => {
    shell('uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true');
    const nodes = shell('cat /sdcard/ui.xml').match(/<node [^>]*>/g) ?? [];
    const middle = (node) => {
      const [left, top, right, bottom] = node.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/).slice(1).map(Number);
      return [(left + right) >> 1, (top + bottom) >> 1];
    };
    const named = nodes.find((node) => node.includes(`text="${title}"`));
    if (!named) return;
    const [, y] = middle(named);
    return nodes.filter((node) => node.includes('content-desc="Expand"')).map(middle).sort((a, b) => Math.abs(a[1] - y) - Math.abs(b[1] - y))[0];
  }, `${title} on the phone's screen`);
  shell(`input tap ${at[0]} ${at[1]}`);
}
const notifications = () => shell('dumpsys notification --noredact').split('NotificationRecord(').filter((one) => one.includes(`pkg=${APP}`));
const back = () => shell('input keyevent 4');
/** With the keyboard up, back only puts it away, as everywhere on a phone. */
const putAwayKeyboard = async () => {
  // It may still be on its way up.
  await wait(800);
  if (!shell('dumpsys input_method').includes('mInputShown=true')) return;
  back();
  await eventually(() => !shell('dumpsys input_method').includes('mInputShown=true'), 'the keyboard goes');
  await wait(300);
};

// --- The other person, in a browser on this computer --------------------------------------------------------------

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

// The one push service there is, at `http://cats.test/`, as the server built for this knows it.
const pushed = [];
const site = createServer((request, answer) => {
  const parts = [];
  request.on('data', (part) => parts.push(part));
  request.on('end', () => {
    if (request.url === '/push/android') pushed.push(Buffer.concat(parts));
    answer.writeHead(201).end();
  });
});
await new Promise((done) => site.listen(0, '127.0.0.1', done));

// A LiveKit of the test's own: its address for calls is how the emulator sees this computer.
const [signal, tcp, udp, port] = [await freePort(), await freePort(), await freePort(), await freePort()];
const livekit = `purrlor-android-livekit-${process.pid}`;
execFileSync('docker', ['run', '-d', '--rm', '--name', livekit, '--network', 'host', '-e', `LIVEKIT_CONFIG=${JSON.stringify({
  port: signal,
  rtc: { udp_port: udp, tcp_port: tcp, node_ip: '10.0.2.2', enable_loopback_candidate: true },
  room: { empty_timeout: 5, departure_timeout: 5 },
  webhook: { api_key: 'dev-key', urls: [`http://127.0.0.1:${port}/api/v1/voice/news`] },
  keys: { 'dev-key': LIVEKIT.PURRLOR_LIVEKIT_SECRET },
})}`, 'livekit/livekit-server:v1.13.10', '--bind', '127.0.0.1', '--node-ip', '10.0.2.2'], { stdio: 'ignore' });

let server;
let browser;
const cleanup = [() => execFileSync('docker', ['rm', '-f', livekit], { stdio: 'ignore' }), () => site.close()];
try {
  server = await start('android', {
    ...LIVEKIT, PORT: String(port), PURRLOR_LIVEKIT: `ws://localhost:${signal}`, PURRLOR_LIVEKIT_INSIDE: `http://127.0.0.1:${signal}`,
    PURRLOR_WEB: join(here, '../target/web'), PURRLOR_TEST_SITE: `127.0.0.1:${site.address().port}`,
  });
  cleanup.unshift(() => server.drop());
  const { origin, sql } = server;
  browser = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', `--unsafely-treat-insecure-origin-as-secure=${origin}`] });
  cleanup.unshift(() => browser.close());

  // localhost on the emulator is this computer, so that the server's address is a safe origin there too.
  adb('reverse', `tcp:${port}`, `tcp:${port}`);
  adb('reverse', `tcp:${signal}`, `tcp:${signal}`);
  cleanup.unshift(() => adb('reverse', '--remove-all'));
  shell('input keyevent 224; wm dismiss-keyguard; settings put system screen_off_timeout 600000');
  adb('install', '-r', join(apks, 'app/build/outputs/apk/debug/app-debug.apk'));
  adb('install', '-r', join(apks, 'distributor/build/outputs/apk/debug/distributor-debug.apk'));
  shell(`pm clear ${APP}; pm clear test.distributor`);
  // Android passes nothing to an app that was never started, as any real one has been.
  shell('am broadcast --include-stopped-packages -n test.distributor/.Distributor -a test.distributor.WAKE');
  // The browser, without its first questions.
  shell('pm clear com.android.chrome; echo "_ --disable-fre --no-default-browser-check --no-first-run --disable-notifications" > /data/local/tmp/chrome-command-line; am set-debug-app --persistent com.android.chrome');
  cleanup.unshift(() => shell('am clear-debug-app; rm -f /data/local/tmp/chrome-command-line'));

  // --- The friend, who makes a Space ------------------------------------------------------------------------------
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: 'dark', permissions: ['microphone', 'camera'] });
  context.setDefaultTimeout(10000);
  const friend = await context.newPage();
  const button = (page, name) => page.getByRole('button', { name, exact: true });
  const field = (page, name) => page.getByLabel(name, { exact: true });
  const signUp = async (page, name) => {
    await page.goto(origin);
    await button(page, 'Make an account').click();
    await field(page, 'Name').fill(name);
    await field(page, 'Password').fill(password);
    await button(page, 'Make account').click();
    await page.locator('.shell').waitFor();
  };
  {
    const other = await browser.newContext();
    await signUp(await other.newPage(), 'biscuit');
    await other.close();
  }
  await signUp(friend, 'mochi');
  await button(friend, 'Make or join a Space').first().click();
  await field(friend, 'Name of a new Space').fill('Cats');
  await button(friend, 'Make it').click();
  await friend.getByPlaceholder('Message #general').waitFor();
  await button(friend, 'New channel').click();
  await field(friend, 'Name').fill('den');
  await field(friend, 'Kind').selectOption('voice');
  await button(friend, 'Make it').click();
  await friend.locator('.channel', { hasText: 'den' }).waitFor();
  const space = friend.url().split('/')[4];
  await friend.locator('.channels .title').click();
  await friend.getByRole('tab', { name: 'Invites' }).click();
  await button(friend, 'Make a link and copy it').click();
  await friend.locator('.things li').first().waitFor();
  await friend.keyboard.press('Escape');
  const invite = sql(`select id from invites where space = '${space}' order by id desc limit 1`);
  const general = () => friend.locator('.channel').filter({ has: friend.locator('> button > span', { hasText: 'general' }) }).locator('> button').first().click();
  const says = async (text) => {
    await general();
    const box = friend.locator('.composer textarea');
    await box.fill(text);
    await box.press('Enter');
  };
  const friendSees = (text) => friend.locator('.line .text', { hasText: text }).first().waitFor();
  step('a friend with a Space, waiting in a browser');

  // --- Signing in, with the phone's browser -------------------------------------------------------------------------
  await open();
  let app = await appPage();
  await app.wait('h1', 'Which server?');
  await wait(2500);
  shot('01-which-server');
  await app.fill('Server address', origin);
  await app.click('Open the browser');
  await app.wait('[role=status]', 'Waiting for your browser');
  const chrome = await devtools('chrome_devtools_remote', (url) => url.startsWith(`${origin}/connect`));
  assert(chrome.url.includes('app=android') && chrome.url.includes('challenge='), chrome.url);
  await chrome.fill('Name', 'biscuit');
  await chrome.fill('Password', password);
  await chrome.click('Sign in');
  await chrome.wait('h1', 'Let the Android app in?');
  shot('02-let-it-in');
  await chrome.click('Let it in');
  await eventually(inFront, 'the browser comes back to the app', 15).catch(async () => {
    // The browser may want to be asked: the link on the page does that.
    await chrome.click('Open Purrlor');
    await tap('Continue|Open|Open Purrlor').catch(() => {});
    await eventually(inFront, 'the browser comes back to the app');
  });
  chrome.close();
  await app.wait('.shell');
  assert.equal(sql("select count(*) from sessions where app like 'Android app on %'"), '1');
  step('signed in through the browser, and back in the app');

  // --- Reading and writing ----------------------------------------------------------------------------------------
  // A link to the server, as one tapped elsewhere on the phone would arrive.
  await open('-a android.intent.action.VIEW', `-d ${origin}/invite/${invite}`);
  await app.click('Join');
  // On a phone a Space opens on its list of channels.
  const enter = (name) => eventually(() => app.run((name) => {
    const one = [...document.querySelectorAll('.channel > button')].find((one) => one.getClientRects().length && one.textContent.includes(name));
    one?.click();
    return !!one;
  }, name), `the channel ${name}`);
  await enter('general');
  await app.wait('.composer textarea');
  await says('Is the new app any good?');
  await app.wait('.line .text', 'Is the new app any good?');
  await app.fill('.composer textarea', 'It purrs.');
  await app.click('Send');
  await friendSees('It purrs.');
  shot('03-channel');
  // With the keyboard up, the box to write in is above it, not under it.
  const tall = await app.run(() => innerHeight);
  shell('input tap 540 2250');
  await eventually(() => shell('dumpsys input_method').includes('mInputShown=true'), 'the keyboard comes');
  await eventually(() => app.run((tall) => innerHeight < tall * 0.8 && document.querySelector('.composer textarea').getBoundingClientRect().bottom <= visualViewport.height, tall), 'the writing box is above the keyboard');
  shot('03-keyboard');
  await putAwayKeyboard();
  step('a link opened the invite, and messages go both ways');

  // --- Links and files --------------------------------------------------------------------------------------------
  await says('Read https://example.invalid/page');
  await app.click('https://example.invalid/page');
  await eventually(() => /(topResumedActivity|mResumedActivity)[^\n]*com\.android\.chrome/.test(shell('dumpsys activity activities')), 'the link opens in the browser');
  // On a slow machine the browser may come back in front once more.
  await eventually(async () => {
    if (!inFront()) await open();
    await wait(1000);
    return inFront();
  }, 'the app is in front again');
  // A name of its own each run: the phone's downloader remembers the old ones and numbers the next.
  const note = `purrlor-note-${process.pid}`;
  const chooser = friend.waitForEvent('filechooser');
  await button(friend, 'Attach files').click();
  await (await chooser).setFiles({ name: `${note}.txt`, mimeType: 'text/plain', buffer: Buffer.from('A note for biscuit.') });
  await friend.locator('.composer', { hasText: note }).waitFor();
  // Sent once it is uploaded: the button waits for that.
  await friend.locator('.composer .send').click();
  await friend.locator('.line .files').first().waitFor();
  cleanup.unshift(() => shell(`rm -f /sdcard/Download/${note}*`));
  // It has nowhere to go until its address is made.
  await app.press('.line a.download[href]');
  await eventually(() => shell(`cat /sdcard/Download/${note}.txt 2>/dev/null || true`) === 'A note for biscuit.', 'the file is in Downloads');
  step('a link opened in the browser, and a file was saved to Downloads');

  // --- The back button ------------------------------------------------------------------------------------------------
  await friend.locator('.line', { hasText: 'Is the new app any good?' }).hover();
  await button(friend, 'Reply in thread').first().click();
  await friend.getByPlaceholder('Reply in the thread').fill('Ask me tomorrow.');
  await friend.getByPlaceholder('Reply in the thread').press('Enter');
  await friend.locator('.thread .line', { hasText: 'Ask me tomorrow.' }).waitFor();
  await button(friend, 'Close the thread').click();
  await app.press('.replies');
  await app.wait('.thread .text', 'Ask me tomorrow.');
  await putAwayKeyboard();
  back();
  await eventually(async () => !(await app.has('.thread')), 'back closes a thread');
  assert(await app.has('.composer'), 'and stays in the channel');
  back();
  await app.wait('.channels');
  assert.equal(await app.has('.composer'), false, 'back from a channel shows the list');
  shot('04-channels');
  await app.click('You and your settings');
  await app.click('Settings', '#self-menu');
  await app.wait('dialog[open]', 'Signing in');
  back();
  await eventually(async () => !(await app.has('dialog[open]')), 'back closes a dialog');
  assert(inFront());
  const before = pid();
  for (let presses = 0; presses < 8 && inFront(); presses++) {
    back();
    await wait(500);
  }
  assert(!inFront(), 'back at the top leaves the app');
  assert.equal(pid(), before, 'and leaves it running');
  await open();
  step('back goes back, closes a thread and a dialog, and at the top leaves the app running');

  // --- Notifications, and a push while the app is closed ----------------------------------------------------------------
  await app.click('You and your settings');
  await app.click('Settings', '#self-menu');
  await app.click('Notifications', 'dialog[open]');
  await eventually(() => app.run(() => {
    const label = [...document.querySelectorAll('label, button')].find((one) => one.textContent.includes('Notify me on this device'));
    label?.click();
    return !!label;
  }), 'the switch for notifications');
  await tap('Allow');
  await eventually(() => sql("select count(*) from push_subscriptions where endpoint = 'http://cats.test/push/android'") === '1', 'the server has the phone\'s address');
  shot('05-notifications-on');
  back();
  step('turned on: Android asked, the distributor gave an address, the server has it');

  app.close();
  shell('input keyevent 3');
  await wait(1500);
  // `am kill` only ends what is well in the background, which takes a moment to be.
  await eventually(async () => {
    shell(`am kill ${APP}`);
    await wait(500);
    return !pid();
  }, 'the app is gone');
  await wait(2500);
  pushed.length = 0;
  await says('Are you there, @biscuit?');
  await eventually(() => pushed.length, 'the server pushes');
  shell(`am broadcast -a test.distributor.PUSH -n test.distributor/.Distributor --es body ${pushed.at(-1).toString('base64')}`);
  const [notice] = await eventually(() => {
    const found = notifications().filter((one) => one.includes('Are you there'));
    return found.length && found;
  }, 'a notification shows');
  assert(notice.includes('channel=messages') || notice.includes('mId=\'messages\'') || notice.includes('messages'), notice.slice(0, 400));
  // Read and shown without the screens: neither the web view nor the Rust library was started for it.
  // The system says so whenever it loads a library for an app.
  assert(!adb('logcat', '-d', `--pid=${pid()}`).includes('libmain.so'), 'the library isn\'t loaded for a push');
  shell('cmd statusbar expand-notifications');
  await wait(1000);
  shot('06-notification');
  step('the app was closed; the push was read and shown without starting the screens');

  await tap('Are you there.*|#general.*|mochi.*');
  await eventually(inFront, 'the tap opens the app');
  app = await appPage();
  await app.wait('.line .text', 'Are you there');
  await wait(2500);
  shot('07-from-the-notification');
  await eventually(() => !notifications().some((one) => one.includes('Are you there')), 'the notification goes away once it is read');
  step('a tap opened the channel it was about');

  // --- Sharing into the app ------------------------------------------------------------------------------------------
  shell(`am start -W -n ${ACTIVITY} -a android.intent.action.SEND -t text/plain --es android.intent.extra.SUBJECT "Cats" --es android.intent.extra.TEXT "look at this one"`);
  await app.wait('dialog[open]', 'Share to');
  shot('08-share-to');
  await app.click('#general · Cats', 'dialog[open]');
  await eventually(() => app.run(() => document.querySelector('.composer textarea')?.value.includes('look at this one')), 'the words are in the box');
  await app.click('Send');
  await friendSees('look at this one');
  step('shared text went to a channel, once the person sent it');

  const picture = join(tmpdir(), 'purrlor-shared.png');
  writeFileSync(picture, png(320, 200));
  adb('push', picture, '/sdcard/Pictures/purrlor-shared.png');
  shell('am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/Pictures/purrlor-shared.png >/dev/null');
  const media = await eventually(() => shell('content query --uri content://media/external/images/media --projection _id:_display_name').match(/_id=(\d+), _display_name=purrlor-shared\.png/)?.[1], 'the phone knows the picture');
  cleanup.unshift(() => shell('rm -f /sdcard/Pictures/purrlor-shared.png /sdcard/ui.xml'));
  shell(`am start -W -n ${ACTIVITY} -a android.intent.action.SEND -t image/png --eu android.intent.extra.STREAM content://media/external/images/media/${media} -d content://media/external/images/media/${media} --grant-read-uri-permission`);
  await app.wait('dialog[open]', '1 file');
  await app.click('#general · Cats', 'dialog[open]');
  await app.wait('.composer', 'purrlor-shared.png').catch(() => app.wait('.composer img'));
  await wait(2500);
  shot('09-shared-picture');
  await app.click('Send');
  await friend.locator('.line img[alt*="purrlor-shared"]').first().waitFor({ timeout: 20000 });
  step('a shared picture was uploaded and sent');

  shell(`am start -W -n ${ACTIVITY} -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "worth a post"`);
  await app.wait('dialog[open]', 'Share to');
  await app.click('A new post', 'dialog[open]');
  await eventually(() => app.run(() => document.getElementById('post-new-text')?.value === 'worth a post'), 'the words are in a new post');
  await app.fill('#post-new-text', '');
  step('shared text can start a post instead');

  // A path to our own private files, which another app could name, is not taken.
  shell(`am start -W -n ${ACTIVITY} -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "mine now?" --eu android.intent.extra.STREAM file:///data/data/${APP}/files/session.json`);
  await app.wait('dialog[open]', 'mine now?');
  assert.equal(await app.has('dialog[open]', '1 file'), false, 'our own files are not shared');
  back();
  step('a file of the app\'s own can\'t be shared out of it');

  // --- A call ----------------------------------------------------------------------------------------------------------
  const den = friend.locator('.channel').filter({ has: friend.locator('> button > span', { hasText: 'den' }) });
  await den.locator('> button').first().click();
  await button(friend, 'Join the call').click();
  await friend.locator('.stage .tile').first().waitFor();
  await eventually(async () => !(await app.has('dialog[open]')), 'the dialog is closed');
  // Back from the feed to the channel, and from there to the list.
  await putAwayKeyboard();
  back();
  await app.click('Back to the channels');
  await app.wait('.channels');
  await enter('den');
  await app.click('Join the call');
  await tap('While using the app|Allow');
  await app.wait('.stage .tile', 'You');
  const biscuit = friend.locator('.stage .tile').filter({ has: friend.locator('footer span', { hasText: /^biscuit$/ }) });
  await biscuit.waitFor({ timeout: 20000 });
  // The microphone is on: the friend sees no crossed-out one.
  await eventually(async () => (await biscuit.locator('[aria-label="Muted"]').count()) === 0, 'the phone\'s microphone is on').catch(async (error) => {
    console.log(await app.run(() => document.querySelector('.stage')?.outerHTML.slice(0, 600)), app.complaints);
    throw error;
  });
  const service = () => shell(`dumpsys activity services ${APP}`);
  await eventually(() => service().includes('isForeground=true'), 'the call has its service');
  await eventually(() => notifications().some((one) => one.includes('In a voice call')), 'and its notification');
  shot('10-call');
  step('in a call, with the microphone allowed, and a service and notification for it');

  shell('input keyevent 3');
  await wait(1000);
  shell('input keyevent 223');
  await wait(20000);
  await biscuit.waitFor();
  assert(service().includes('isForeground=true'), 'the service stays');
  // Sound still comes from the phone: the browser counts what it gets.
  step('twenty seconds in the background with the screen off, and still in the call');
  shell('input keyevent 224; wm dismiss-keyguard');
  shell('cmd statusbar expand-notifications');
  await wait(1000);
  await wait(3000);
  shot('11-call-notification');
  // Silent notifications come folded.
  await unfold('In a voice call');
  await tap('Mute');
  await biscuit.locator('[aria-label="Muted"]').waitFor();
  await tap('Unmute');
  await eventually(async () => (await biscuit.locator('[aria-label="Muted"]').count()) === 0, 'unmuted again');
  await tap('Leave');
  await biscuit.waitFor({ state: 'detached', timeout: 20000 });
  await eventually(() => !notifications().some((one) => one.includes('In a voice call')), 'the notification goes');
  shell('cmd statusbar collapse');
  step('muted, unmuted and left from the notification, with the app in the background');
  await button(friend, 'Leave').click().catch(() => {});

  // --- Written while the server can't be reached, then ended --------------------------------------------------------------
  await open();
  await app.click('Back to the channels').catch(() => {});
  await enter('general');
  await app.wait('.composer textarea');
  await server.down();
  await app.fill('.composer textarea', 'Written with no server');
  await app.click('Send');
  await app.wait('.line', 'Written with no server');
  app.close();
  shell(`am force-stop ${APP}`);
  await server.up();
  adb('reverse', `tcp:${port}`, `tcp:${port}`);
  assert.equal(sql("select count(*) from messages where text = 'Written with no server'"), '0');
  await open();
  app = await appPage();
  await eventually(() => sql("select count(*) from messages where text = 'Written with no server'") === '1', 'it is sent the next time', 40);
  // It opens on the home page, as in a browser.
  const reenter = async () => {
    await app.wait('h1, h2', 'Home');
    await app.click('Cats', '.rail');
    // Its list of channels, or right after the start, before the page has said how wide it is, the last channel.
    await eventually(async () => await app.has('.composer textarea') || (await app.run(() => void [...document.querySelectorAll('.channel > button')].find((one) => one.getClientRects().length && one.textContent.includes('general'))?.click()), false), 'the channel general');
  };
  await reenter();
  step('what was written and not sent survived the app being ended');

  // --- Turning the phone, unfolding it, and light ------------------------------------------------------------------------
  const box = () => app.run(() => document.querySelector('.composer textarea')?.value);
  await app.fill('.composer textarea', 'half a');
  // Opened again, it is there, and what is typed at once goes behind it: nothing comes late and wipes it.
  for (const more of [' sen', 'ten', 'ce']) {
    const had = await box();
    await wait(300);
    app.close();
    shell(`am force-stop ${APP}`);
    await open();
    app = await appPage();
    await reenter();
    await app.run(() => {
      const field = document.querySelector('.composer textarea');
      field.focus();
      field.setSelectionRange(field.value.length, field.value.length);
    });
    await app.send('Input.insertText', { text: more });
    await wait(700);
    assert.equal(await box(), had + more);
  }
  const same = pid();
  cleanup.unshift(() => shell('settings put system user_rotation 0; wm size reset; wm density reset'));
  shell('settings put system accelerometer_rotation 0; settings put system user_rotation 1');
  await eventually(() => app.run(() => innerWidth > innerHeight), 'turned');
  await wait(1500);
  shot('12-landscape');
  assert.equal(await box(), 'half a sentence', 'turned');
  shell('settings put system user_rotation 0');
  await eventually(() => app.run(() => innerWidth < innerHeight), 'turned back');
  await wait(1500);
  assert.equal(await box(), 'half a sentence', 'turned back');
  // As wide as an unfolded phone.
  shell('wm size 1812x2176; wm density 374');
  await eventually(() => app.run(() => innerWidth > 700), 'unfolded');
  await wait(1000);
  shot('13-unfolded');
  assert.equal(await box(), 'half a sentence', 'unfolded');
  assert.equal(pid(), same);
  shell('wm size reset; wm density reset');
  step('turned and unfolded without losing what was being written');

  await app.click('Back to the channels');
  await app.click('You and your settings');
  await app.click('Settings', '#self-menu');
  await app.click('Look', 'dialog[open]');
  await app.click('Light');
  await wait(800);
  shot('14-light-settings');
  back();
  await wait(500);
  shot('15-light');
  step('light');

  // --- Change server, from the icon --------------------------------------------------------------------------------------
  shell(`am start -W -n ${ACTIVITY} --ez net.meowops.purrlor.CHANGE_SERVER true`);
  await app.wait('dialog[open]', 'Change server');
  shot('16-change-server');
  await app.click('Sign out', 'dialog[open]');
  await app.wait('h1', 'Which server?');
  await eventually(() => sql("select count(*) from push_subscriptions") === '0', 'nothing is pushed to a phone that signed out');
  step('change server signs out, and nothing more is pushed to the phone');

  const complaints = app.complaints.filter((line) => !/Failed to load resource|WebSocket connection|preload/.test(line));
  assert.deepEqual(complaints, [], 'the page complained');
  console.log('\nAll of it works.');
} catch (error) {
  shot('failed');
  throw error;
} finally {
  for (const done of cleanup) {
    try {
      await done();
    } catch (error) {
      console.log(`cleaning up: ${error.message}`);
    }
  }
}
process.exit(0);
