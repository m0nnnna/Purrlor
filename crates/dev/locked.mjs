// A call in Chrome on a real Android that is locked: whoever is in it stays in it, also when they joined muted, which
// leaves the browser without a microphone in use. Without `stayAwake` in call.js Android puts the browser to sleep
// and the call ends for them within half a minute.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs      (both in crates/)
//   node crates/dev/locked.mjs                             (needs apps/web's npm ci, for Playwright)
//
// It wants an emulator whose Chrome may be wiped: `adb` reaches it (ANDROID_SERIAL chooses among several). It takes
// about two minutes. FOR=600 keeps it locked for ten minutes each time instead of 45 seconds, on battery and in
// Android's deep sleep.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { LIVEKIT, chromium, freePort, start } from './server.mjs';

const CHROME = 'com.android.chrome';
const locked = Number(process.env.FOR) || 45;
const adb = (...args) => execFileSync('adb', args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, stdio: ['ignore', 'pipe', 'pipe'] });
const shell = (text) => adb('shell', text);
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const eventually = async (look, what, seconds = 20) => {
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(200)) {
    const found = await look();
    if (found) return found;
  }
  assert.fail(what);
};

// A LiveKit of the test's own: its address for calls is how the emulator sees this computer.
const [port, signal, udp, tcp] = [await freePort(), await freePort(), await freePort(), await freePort()];
const livekit = `purrlor-locked-livekit-${process.pid}`;
execFileSync('docker', ['run', '-d', '--rm', '--name', livekit, '--network', 'host', '-e', `LIVEKIT_CONFIG=${JSON.stringify({
  port: signal,
  rtc: { udp_port: udp, tcp_port: tcp, node_ip: '10.0.2.2', enable_loopback_candidate: true },
  room: { empty_timeout: 5, departure_timeout: 5 },
  webhook: { api_key: 'dev-key', urls: [`http://127.0.0.1:${port}/api/v1/voice/news`] },
  keys: { 'dev-key': LIVEKIT.PURRLOR_LIVEKIT_SECRET },
})}`, 'livekit/livekit-server:v1.13.10', '--bind', '127.0.0.1', '--node-ip', '10.0.2.2'], { stdio: 'ignore' });

let server, browser;
let failed = false;
try {
  await eventually(() => fetch(`http://127.0.0.1:${signal}/`).then((answer) => answer.ok, () => false), 'LiveKit answers');
  server = await start('locked', { ...LIVEKIT, PORT: String(port), PURRLOR_LIVEKIT: `ws://localhost:${signal}`, PURRLOR_LIVEKIT_INSIDE: `http://127.0.0.1:${signal}`, PURRLOR_WEB: join(import.meta.dirname, '../target/web') });
  for (const each of [port, signal]) adb('reverse', `tcp:${each}`, `tcp:${each}`);
  const button = (page, name) => page.getByRole('button', { name, exact: true });
  const field = (page, name) => page.getByLabel(name, { exact: true });
  const signUp = async (page, name) => {
    await button(page, 'Make an account').click();
    await field(page, 'Name').fill(name);
    await field(page, 'Password').fill('correct horse battery');
    await button(page, 'Make account').click();
  };

  // The friend, on a computer.
  browser = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] });
  const ada = await (await browser.newContext({ viewport: { width: 1200, height: 800 }, permissions: ['microphone'] })).newPage();
  await ada.goto(server.origin);
  await signUp(ada, 'ada');
  await button(ada, 'Make or join a Space').first().click();
  await field(ada, 'Name of a new Space').fill('Friends');
  await button(ada, 'Make it').click();
  await ada.getByPlaceholder('Message #general').waitFor();
  await button(ada, 'New channel').click();
  await field(ada, 'Name').fill('Lounge');
  await field(ada, 'Kind').selectOption('voice');
  await button(ada, 'Make it').click();
  const lounge = (page) => page.locator('.channel', { hasText: 'Lounge' }).locator('button').first();
  await lounge(ada).click();
  await button(ada, 'Join the call').click();
  const space = ada.url().split('/')[4];
  const invite = randomUUID();
  server.sql(`insert into invites (id, space, account) select '${invite}', id, owner from spaces where id = '${space}'`);
  const there = async () => (await ada.locator('.tile footer').allTextContents()).includes('pip');

  // Someone on a phone.
  shell(`am force-stop ${CHROME}; pm clear ${CHROME}; echo "_ --disable-fre --no-default-browser-check --no-first-run" > /data/local/tmp/chrome-command-line; am set-debug-app --persistent ${CHROME}`);
  for (const what of ['RECORD_AUDIO', 'POST_NOTIFICATIONS']) shell(`pm grant ${CHROME} android.permission.${what}`);
  shell('input keyevent 224; wm dismiss-keyguard');
  shell(`am start -W -a android.intent.action.VIEW -d ${server.origin}/invite/${invite} ${CHROME}`);
  const debug = await freePort();
  adb('forward', `tcp:${debug}`, 'localabstract:chrome_devtools_remote');
  /** Does something on the phone's page. Nothing stays connected to it, which could keep it awake. */
  const phone = async (work) => {
    const chrome = await eventually(() => chromium.connectOverCDP(`http://127.0.0.1:${debug}`).catch(() => null), 'Chrome answers');
    try {
      const page = await eventually(() => chrome.contexts()[0].pages().find((page) => page.url().startsWith(server.origin)), 'the page');
      page.setDefaultTimeout(20_000);
      return await work(page);
    } finally {
      await chrome.close();
    }
  };
  /** Presses this on the phone's own screen. */
  const tap = (text) => eventually(() => {
    shell('uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true');
    const at = shell('cat /sdcard/ui.xml').match(/<node [^>]*>/g)?.find((node) => node.includes(`text="${text}"`))?.match(/bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/)?.slice(1).map(Number);
    if (at) shell(`input tap ${(at[0] + at[2]) >> 1} ${(at[1] + at[3]) >> 1}`);
    return at;
  }, `"${text}" on the phone's screen`);
  const mute = (page) => page.locator('.controls').getByRole('button', { name: 'Mute', exact: true });

  await phone(async (page) => {
    await signUp(page, 'pip');
    await button(page, 'Join').click();
    await page.waitForURL(/\/s\//);
    await wait(1000);
    await page.goto(`${server.origin}/s/${space}`);
    await lounge(page).or(button(page, 'Back to the channels')).first().click();
    if (!(await button(page, 'Join the call').isVisible())) await lounge(page).click();
    await button(page, 'Join the call').click();
    await page.locator('.stage .tile').nth(1).waitFor();
    await tap('Allow while visiting the site');
    await mute(page).waitFor();
  });

  for (const muted of [false, true]) {
    // Muted in one call, one is muted in the next from the start.
    if (muted) await phone(async (page) => {
      await mute(page).click();
      await page.locator('.controls').getByRole('button', { name: 'Leave', exact: true }).click();
      await button(page, 'Join the call').click();
      await page.locator('.stage .tile').nth(1).waitFor();
    });
    await eventually(there, 'they are in the call');
    await wait(3000);
    if (process.env.FOR) shell('dumpsys battery unplug');
    shell('input keyevent 223');
    const since = Date.now();
    for (let deep = false; Date.now() - since < locked * 1000; await wait(1000)) {
      assert(await there(), `still in the call ${Math.round((Date.now() - since) / 1000)} s after the phone was locked${muted ? ', having joined muted' : ''}`);
      if (process.env.FOR && !deep && Date.now() - since > 20_000) deep = shell('dumpsys deviceidle force-idle').includes('forced');
    }
    shell('dumpsys deviceidle unforce; dumpsys battery reset; input keyevent 224; wm dismiss-keyguard');
    await phone((page) => page.locator('b[data-state="On"]').first().waitFor({ state: 'attached' }));
    console.log(`ok   locked for ${locked} s${muted ? ', having joined muted' : ''}`);
  }
} catch (error) {
  failed = true;
  console.error(error);
} finally {
  shell(`dumpsys deviceidle unforce; dumpsys battery reset; am force-stop ${CHROME}; am clear-debug-app; rm -f /data/local/tmp/chrome-command-line`);
  adb('reverse', '--remove-all');
  adb('forward', '--remove-all');
  await browser?.close();
  await server?.drop();
  execFileSync('docker', ['rm', '-f', livekit], { stdio: 'ignore' });
}
process.exit(failed ? 1 : 0);
