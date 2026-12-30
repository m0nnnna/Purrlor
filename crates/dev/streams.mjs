// Real live streams: a real MediaMTX with the settings that ship, ffmpeg sending what OBS sends, and browsers
// that watch. A clock is drawn into the picture, so that the delay is what a viewer really has.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server                         (in crates/)
//   node crates/dev/streams.mjs                           (needs Docker, ffmpeg and apps/web's npm ci)
//
// It takes about a minute. TALK=1 shows what MediaMTX says.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium, freePort, start } from './server.mjs';

const secret = 'secretofthestreamtests0123456789abcdef';
const [rtmp, api, hls, webrtc, udp] = await Promise.all(Array.from({ length: 5 }, freePort));
const folder = mkdtempSync(join(tmpdir(), 'purrlor-streams-'));
mkdirSync(join(folder, 'new'));
const server = await start('streams', {
  PURRLOR_STREAMS: `rtmp://127.0.0.1:${rtmp}/live`, PURRLOR_MEDIAMTX: `http://127.0.0.1:${api}`, PURRLOR_MEDIAMTX_HLS: `http://127.0.0.1:${hls}`,
  PURRLOR_MEDIAMTX_WEBRTC: `http://127.0.0.1:${webrtc}`, PURRLOR_MEDIAMTX_SECRET: secret, PURRLOR_STREAMS_FOLDER: folder,
});
const { origin } = server;
const container = `purrlor-streams-${process.pid}`;
const settings = {
  MTX_AUTHHTTPADDRESS: `${origin}/api/v1/streams/door?secret=${secret}`, MTX_HLSCDNSECRET: secret, MTX_RTMPADDRESS: `127.0.0.1:${rtmp}`, MTX_APIADDRESS: `127.0.0.1:${api}`,
  ...Object.fromEntries(Object.entries(process.env).filter(([name]) => name.startsWith('MTX_'))),
  MTX_HLSADDRESS: `127.0.0.1:${hls}`, MTX_WEBRTCADDRESS: `127.0.0.1:${webrtc}`, MTX_WEBRTCLOCALUDPADDRESS: `127.0.0.1:${udp}`, MTX_WEBRTCADDITIONALHOSTS: '127.0.0.1',
};
execFileSync('docker', ['run', '-d', '--name', container, '--network', 'host', '--user', `${process.getuid()}:${process.getgid()}`, '-v', `${join(import.meta.dirname, '../deploy/mediamtx.yml')}:/mediamtx.yml:ro`, '-v', `${folder}:/recordings`,
  ...Object.entries(settings).flatMap(([name, value]) => ['-e', `${name}=${value}`]), 'bluenviron/mediamtx:1.23.0']);

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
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

// As much of CBOR as frames need.
const id = randomUUID;
function pack(value) {
  const head = (kind, count) => count < 24 ? Buffer.from([kind << 5 | count]) : Buffer.from([kind << 5 | 26, count >>> 24, count >>> 16 & 255, count >>> 8 & 255, count & 255]);
  if (value === null) return Buffer.from([0xf6]);
  if (typeof value === 'boolean') return Buffer.from([value ? 0xf5 : 0xf4]);
  if (typeof value === 'number') return head(0, value);
  if (typeof value === 'string') return Buffer.concat([head(3, Buffer.byteLength(value)), Buffer.from(value)]);
  if (Buffer.isBuffer(value)) return Buffer.concat([head(2, value.length), value]);
  if (Array.isArray(value)) return Buffer.concat([head(4, value.length), ...value.map(pack)]);
  const all = Object.entries(value);
  return Buffer.concat([head(5, all.length), ...all.flatMap(([name, inside]) => [pack(name), pack(inside)])]);
}
function unpack(bytes) {
  let at = 0;
  const count = (small) => {
    if (small < 24) return small;
    const size = 1 << (small - 24);
    at += size;
    return size === 8 ? Number(bytes.readBigUInt64BE(at - 8)) : bytes.readUIntBE(at - size, size);
  };
  const next = () => {
    const [kind, small] = [bytes[at] >> 5, bytes[at++] & 31];
    if (kind === 7) return { 20: false, 21: true, 22: null }[small] ?? (count(small), 0);
    if (small === 31) {
      // As long as it goes on.
      const all = [];
      for (; bytes[at] !== 0xff;) all.push(kind === 5 ? [String(next()), next()] : next());
      at++;
      return kind === 5 ? Object.fromEntries(all) : all;
    }
    const size = count(small);
    if (kind === 0) return size;
    if (kind === 1) return -1 - size;
    if (kind === 2) return Buffer.from(bytes.subarray(at, at += size));
    if (kind === 3) return bytes.toString('utf8', at, at += size);
    if (kind === 4) return Array.from({ length: size }, next);
    if (kind === 5) return Object.fromEntries(Array.from({ length: size }, () => [String(next()), next()]));
    throw new Error(`CBOR of kind ${kind}`);
  };
  return next();
}

/** Someone with a live connection. */
async function person(name) {
  const made = await fetch(`${origin}/api/v1/auth/sign-up`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name, password: 'correct horse battery', app: 'test' }) });
  const { session } = await made.json();
  const socket = new WebSocket(`${origin.replace('http', 'ws')}/api/v1/live`);
  socket.binaryType = 'arraybuffer';
  await new Promise((done, failed) => { socket.onopen = done; socket.onerror = failed; });
  const [waiting, news] = [new Map(), []];
  let [last, bye] = [0, 'still connected'];
  socket.onclose = ({ code, reason }) => { bye = `hung up on: ${code} ${reason}`; };
  socket.onmessage = ({ data }) => {
    const frame = unpack(Buffer.from(data));
    if (frame.t === 'stream') news.push(frame);
    if (frame.t === 'error' && !frame.id) bye = JSON.stringify(frame);
    waiting.get(frame.id)?.(frame);
  };
  const send = (frame) => socket.send(pack(frame));
  const ask = async (frame) => {
    const answer = await Promise.race([new Promise((done) => { waiting.set(++last, done); send({ ...frame, id: last }); }), wait(10000).then(() => assert.fail(`${name}: no answer to ${JSON.stringify(frame)}, ${bye}`))]);
    if (answer.t === 'error') throw new Error(`${JSON.stringify(frame)}: ${answer.code}`);
    return answer.data;
  };
  send({ t: 'hello', protocol: 1, app: 'test', token: session });
  await wait(300);
  return { news, send, act: (action, data = {}) => ask({ t: 'do', action, data }), get: (get, data = {}) => ask({ t: 'get', get, data }), close: () => socket.close() };
}

// Each picture has the time in it, as 32 fields that are black or white.
const [WIDTH, HEIGHT, RATE] = [640, 360, 30];
/** What OBS sends: H.264 with pictures that depend on later ones, a whole one every two seconds, and AAC. */
function obs(setup) {
  const ffmpeg = spawn('ffmpeg', ['-v', 'error', '-f', 'rawvideo', '-pix_fmt', 'gray', '-s', `${WIDTH}x${HEIGHT}`, '-r', RATE, '-i', '-', '-re', '-f', 'lavfi', '-i', 'sine=frequency=300:sample_rate=48000',
    '-c:v', 'libx264', '-preset', 'veryfast', '-pix_fmt', 'yuv420p', '-bf', '2', '-g', RATE * 2, '-b:v', '2500k', '-maxrate', '2500k', '-bufsize', '2500k', '-c:a', 'aac', '-b:a', '160k', '-f', 'flv', `${setup.address}/${setup.key}`], { stdio: ['pipe', 'ignore', 'inherit'] });
  ffmpeg.stdin.on('error', () => {});
  const picture = Buffer.alloc(WIDTH * HEIGHT);
  const begun = Date.now();
  let sent = 0;
  const clock = setInterval(() => {
    for (; sent < (Date.now() - begun) * RATE / 1000; sent++) {
      const time = Date.now() % 2 ** 32;
      for (let field = 0; field < 32; field++) {
        const value = Math.floor(time / 2 ** field) % 2 ? 235 : 16;
        for (let y = 0; y < HEIGHT / 4; y++) picture.fill(value, (Math.floor(field / 8) * HEIGHT / 4 + y) * WIDTH + field % 8 * WIDTH / 8, (Math.floor(field / 8) * HEIGHT / 4 + y) * WIDTH + (field % 8 + 1) * WIDTH / 8);
      }
      if (ffmpeg.stdin.writable) ffmpeg.stdin.write(Buffer.from(picture));
    }
  }, 5);
  const ended = new Promise((done) => ffmpeg.once('exit', (code) => { clearInterval(clock); done(code); }));
  return { ended, kill: () => { ffmpeg.kill('SIGKILL'); return ended; } };
}
const readClock = () => {
  window.readClock = (video) => {
    const canvas = Object.assign(document.createElement('canvas'), { width: 32, height: 16 });
    const context = canvas.getContext('2d', { willReadFrequently: true });
    context.drawImage(video, 0, 0, 32, 16);
    const { data } = context.getImageData(0, 0, 32, 16);
    let time = 0;
    for (let field = 0; field < 32; field++) if (data[((Math.floor(field / 8) * 4 + 2) * 32 + field % 8 * 4 + 2) * 4] > 128) time += 2 ** field;
    return time;
  };
};

const browser = await chromium.launch({ channel: 'chromium', args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--mute-audio'] });
const wrong = [];
async function tab() {
  const page = await browser.newPage();
  page.on('pageerror', (error) => wrong.push(error.message));
  await page.route('**/blank', (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html><video muted></video>' }));
  await page.goto(`${origin}/blank`);
  await page.evaluate(readClock);
  return page;
}
let library;
/** Plays a stream as the web app will: with hls.js. */
async function watch(path) {
  library ??= await (await fetch(`http://127.0.0.1:${hls}/live/${'0'.repeat(32)}/hls.min.js`)).text();
  const page = await tab();
  await page.addScriptTag({ content: library });
  await page.evaluate((path) => {
    const video = document.querySelector('video');
    window.trouble = [];
    window.stalls = 0;
    const play = () => {
      const hls = new Hls({ maxLiveSyncPlaybackRate: 1.5 });
      hls.on(Hls.Events.ERROR, (_, error) => {
        window.trouble.push(`${error.details} ${error.response?.code ?? ''}`);
        if (error.details === 'bufferStalledError') window.stalls++;
        if (error.fatal) { hls.destroy(); setTimeout(play, 1000); }
      });
      hls.on(Hls.Events.MANIFEST_PARSED, () => video.play());
      hls.loadSource(path);
      hls.attachMedia(video);
      window.hls = hls;
    };
    play();
  }, path);
  return page;
}
const moves = (page, what) => eventually(() => page.evaluate(async () => {
  const video = document.querySelector('video');
  const before = video.currentTime;
  await new Promise((done) => setTimeout(done, 300));
  return video.videoWidth > 0 && video.currentTime > before && video.currentTime;
}), `${what} plays`, 20);
/** How long after it was drawn a viewer sees a picture, in seconds: the middle and the longest. */
async function delay(page, seconds) {
  const all = [];
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(100)) all.push(await page.evaluate(() => (Date.now() % 2 ** 32 - readClock(document.querySelector('video'))) / 1000));
  all.sort((a, b) => a - b);
  return [all[Math.floor(all.length / 2)], all.at(-1)];
}

try {
  const [ada, bo] = [await person('ada'), await person('bo')];
  await ada.act('stream.set', { title: 'Naps' });
  // The server was there before MediaMTX, and finds it.
  await eventually(async () => (await ada.get('stream.setup')).problem === undefined, 'MediaMTX is found');
  const setup = await ada.get('stream.setup');
  let sending = obs(setup);
  const [stream] = await eventually(async () => { const { live } = await bo.get('streams'); return live.length && live; }, 'it goes live');
  assert.equal(stream.title, 'Naps');
  // MediaMTX itself answers nobody else, not even on the inside.
  const refused = await Promise.all([`${api}/v3/paths/list`, `${hls}/live/${setup.key.split('?')[0]}/index.m3u8`].map(async (there) => (await fetch(`http://127.0.0.1:${there}`)).status));
  assert.deepEqual(refused, [401, 401]);
  step('OBS starts, and it is live');

  const { watch: path } = await bo.get('stream', { stream: stream.id });
  const viewer = await watch(path);
  await moves(viewer, 'the stream');
  step('a browser plays it');
  bo.send({ t: 'watch_stream', stream: stream.id, after: 0 });
  await ada.act('stream.say', { stream: stream.id, line: id(), text: 'hello' });
  await eventually(() => bo.news.some((news) => news.lines?.[0]?.text === 'hello'), 'the chat');
  await eventually(() => bo.news.some((news) => news.now?.viewers === 1), 'one viewer is counted');
  step('chat and viewers');
  // An iPhone gives up when a playlist promises shorter pieces than it then has, or changes its mind.
  const lists = [];
  for (let count = 0; count < 12; count++) {
    lists.push(await (await fetch(`${origin}${path.replace('index.m3u8', 'video1_stream.m3u8')}`)).text());
    await wait(500);
  }
  const promised = new Set(lists.map((list) => list.match(/PART-TARGET=([\d.]+)/)[1]));
  const pieces = lists.flatMap((list) => [...list.matchAll(/#EXT-X-PART:DURATION=([\d.]+)/g)].map((found) => Number(found[1])));
  if (process.env.TALK) console.log(lists.at(-1), promised, Math.max(...pieces));
  assert.equal(promised.size, 1, `one length for all pieces: ${[...promised]}`);
  assert(Math.max(...pieces) <= Number([...promised][0]), 'no piece is longer');
  await viewer.evaluate(() => { window.stalls = 0; });
  const [middle, longest] = await delay(viewer, 8);
  const stalls = await viewer.evaluate(() => window.stalls);
  assert(middle > 0 && middle < 6, `a delay of ${middle} s`);
  assert.equal(stalls, 0, 'it never stops');
  step(`a delay of ${middle.toFixed(1)} s, at most ${longest.toFixed(1)} s`);
  // Players that aren't in a browser, such as Android's, get it from the same address.
  execFileSync('ffmpeg', ['-v', 'error', '-xerror', '-i', `${origin}${path}`, '-t', '1', '-f', 'null', '-'], { timeout: 20000 });
  step('ffmpeg plays it too');

  await sending.kill();
  await eventually(() => bo.news.at(-1)?.now?.away || bo.news.some((news) => news.now?.away), 'the streamer is away');
  sending = obs(setup);
  await eventually(() => bo.news.findLast((news) => news.now)?.now.away === undefined, 'the streamer is back');
  const again = (await bo.get('streams')).live;
  assert.deepEqual([again.length, again[0].id], [1, stream.id], 'it is the same stream');
  await eventually(async () => (await delay(viewer, 0.5))[0] < 6 && await viewer.evaluate(() => !document.querySelector('video').paused), 'the viewer sees it again', 25);
  await wait(4000);
  step('OBS lost its connection, came back, and the viewer goes on');

  await ada.act('stream.end', { stream: stream.id });
  await sending.ended;
  const more = obs(setup);
  await more.ended;
  assert.deepEqual((await bo.get('streams')).live, []);
  assert.equal((await ada.get('stream.setup')).problem, 'resting');
  step('ended from the app: OBS is cut off and can not start again');
  const { replay } = await eventually(async () => { const page = await bo.get('stream', { stream: stream.id }); return page.replay?.length === 2 && page; }, 'the replay');
  for (const part of replay) {
    const file = `${origin}${part.path}`;
    execFileSync('ffmpeg', ['-v', 'error', '-xerror', '-i', file, '-f', 'null', '-'], { timeout: 30000 });
    const page = await tab();
    const [length, clocks] = await page.evaluate(async (file) => {
      const video = document.querySelector('video');
      const heard = (event) => new Promise((done, failed) => { video.addEventListener(event, done, { once: true }); video.onerror = () => failed(new Error(video.error.message)); });
      video.crossOrigin = 'anonymous';
      video.src = file;
      await heard('loadeddata');
      const clocks = [];
      for (const at of [0.7, 0.2, 0.5]) {
        video.currentTime = video.duration * at;
        await heard('seeked');
        clocks.push([video.currentTime, readClock(video)]);
      }
      return [video.duration, clocks];
    }, file);
    assert(Math.abs(length - part.seconds) < 1.5, `${length} s, said to be ${part.seconds}`);
    // The clock in the picture is where the seeking said it would be.
    const starts = clocks.map(([at, clock]) => clock / 1000 - at);
    assert(Math.max(...starts) - Math.min(...starts) < 0.15, `jumps go where they should: ${JSON.stringify(clocks)}`);
    await page.close();
  }
  step(`a replay in two parts of ${replay.map((part) => `${part.seconds} s`).join(' and ')}, to jump around in`);
  await viewer.close();

  // Bo streams from the browser.
  const { whip, bearer } = await bo.get('stream.setup');
  const source = await tab();
  await source.context().grantPermissions(['camera', 'microphone'], { origin });
  const codec = await source.evaluate(async ([whip, bearer]) => {
    const media = await navigator.mediaDevices.getUserMedia({ video: { width: 640, height: 360 }, audio: true });
    const peer = window.peer = new RTCPeerConnection();
    for (const track of media.getTracks()) peer.addTransceiver(track, { direction: 'sendonly' });
    const video = peer.getTransceivers().find((one) => one.sender.track.kind === 'video');
    const known = RTCRtpSender.getCapabilities('video').codecs;
    const wanted = ['video/H264', 'video/VP9'].map((kind) => known.filter((codec) => codec.mimeType === kind)).find((some) => some.length);
    video.setCodecPreferences(wanted);
    await peer.setLocalDescription();
    await new Promise((done) => { peer.onicegatheringstatechange = () => peer.iceGatheringState === 'complete' && done(); });
    const answer = await fetch(whip, { method: 'POST', headers: { 'content-type': 'application/sdp', authorization: `Bearer ${bearer}` }, body: peer.localDescription.sdp });
    if (answer.status !== 201) throw new Error(`${answer.status} ${await answer.text()}`);
    window.session = answer.headers.get('location');
    await peer.setRemoteDescription({ type: 'answer', sdp: await answer.text() });
    return wanted[0].mimeType;
  }, [whip, bearer]);
  const [own] = await eventually(async () => { const { live } = await ada.get('streams'); return live.length && live; }, 'the browser goes live', 20);
  const other = await watch((await ada.get('stream', { stream: own.id })).watch);
  await moves(other, 'the stream from a browser');
  await wait(3000);
  await source.evaluate((bearer) => fetch(window.session, { method: 'DELETE', headers: { authorization: `Bearer ${bearer}` } }), bearer);
  await eventually(async () => (await ada.get('streams')).live[0]?.away, 'it stops');
  await bo.act('stream.end', { stream: own.id });
  const made = await eventually(async () => { const page = await ada.get('stream', { stream: own.id }); return page.replay?.length && page; }, 'its replay');
  execFileSync('ffmpeg', ['-v', 'error', '-xerror', '-i', `${origin}${made.replay[0].path}`, '-f', 'null', '-'], { timeout: 30000 });
  step(`a stream from a browser, with ${codec}`);
  assert.deepEqual(wrong, []);
  ada.close();
  bo.close();
} finally {
  if (process.env.TALK) console.log(execFileSync('docker', ['logs', container], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] }));
  await browser.close();
  execFileSync('docker', ['rm', '-f', container]);
  await server.drop();
  rmSync(folder, { recursive: true });
}
