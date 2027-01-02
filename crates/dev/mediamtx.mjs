// What the tests of live streams share: a server with a real MediaMTX beside it, and ffmpeg sending what OBS sends.
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { freePort, start } from './server.mjs';

const secret = 'secretofthestreamtests0123456789abcdef';
/** What is running, so that nothing is left behind when the test itself is stopped. */
const sending = new Set();
const containers = new Set();
let made = 0;
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.once(signal, () => {
    for (const ffmpeg of sending) ffmpeg.kill('SIGKILL');
    for (const container of containers) execFileSync('docker', ['rm', '-f', container], { stdio: 'ignore' });
    process.exit(1);
  });
}
process.on('exit', () => {
  for (const ffmpeg of sending) ffmpeg.kill('SIGKILL');
  for (const container of containers) execFileSync('docker', ['rm', '-f', container], { stdio: 'ignore' });
});

/** `more` is what the server is told besides. `stop` takes all of it away again. */
export async function media(what, more = {}) {
  const [rtmp, api, hls, webrtc, udp] = await Promise.all(Array.from({ length: 5 }, freePort));
  const folder = mkdtempSync(join(tmpdir(), 'purrlor-streams-'));
  mkdirSync(join(folder, 'new'));
  const server = await start(what, {
    PURRLOR_STREAMS: `rtmp://127.0.0.1:${rtmp}/live`, PURRLOR_MEDIAMTX: `http://127.0.0.1:${api}`, PURRLOR_MEDIAMTX_HLS: `http://127.0.0.1:${hls}`,
    PURRLOR_MEDIAMTX_WEBRTC: `http://127.0.0.1:${webrtc}`, PURRLOR_MEDIAMTX_SECRET: secret, PURRLOR_STREAMS_FOLDER: folder, ...more,
  });
  const container = `purrlor-${what}-${process.pid}-${made++}`;
  const settings = {
    MTX_AUTHHTTPADDRESS: `${server.origin}/api/v1/streams/door?secret=${secret}`, MTX_HLSCDNSECRET: secret, MTX_RTMPADDRESS: `127.0.0.1:${rtmp}`, MTX_APIADDRESS: `127.0.0.1:${api}`,
    ...Object.fromEntries(Object.entries(process.env).filter(([name]) => name.startsWith('MTX_'))),
    MTX_HLSADDRESS: `127.0.0.1:${hls}`, MTX_WEBRTCADDRESS: `127.0.0.1:${webrtc}`, MTX_WEBRTCLOCALUDPADDRESS: `127.0.0.1:${udp}`, MTX_WEBRTCADDITIONALHOSTS: '127.0.0.1',
  };
  containers.add(container);
  execFileSync('docker', ['run', '-d', '--name', container, '--network', 'host', '--user', `${process.getuid()}:${process.getgid()}`, '-v', `${join(import.meta.dirname, '../deploy/mediamtx.yml')}:/mediamtx.yml:ro`, '-v', `${folder}:/recordings`,
    ...Object.entries(settings).flatMap(([name, value]) => ['-e', `${name}=${value}`]), 'bluenviron/mediamtx:1.23.0']);
  // A busy computer takes a while to start it.
  for (let tries = 0; tries < 300 && !(await fetch(`http://127.0.0.1:${webrtc}/`).catch(() => null)); tries++) await new Promise((done) => setTimeout(done, 100));
  const stop = async () => {
    execFileSync('docker', ['rm', '-f', container]);
    containers.delete(container);
    await server.drop();
    rmSync(folder, { recursive: true });
  };
  return { server, folder, container, ports: { rtmp, api, hls, webrtc }, stop };
}

// Each picture has the time in it, as 32 fields that are black or white.
const [WIDTH, HEIGHT, RATE] = [640, 360, 30];
/** What OBS sends: H.264 with pictures that depend on later ones, a whole one every two seconds, and AAC.
 *  `noisy` makes it take as much room as it is allowed, which a plain clock doesn't. */
export function obs(setup, { noisy = false } = {}) {
  const ffmpeg = spawn('ffmpeg', ['-v', 'error', '-f', 'rawvideo', '-pix_fmt', 'gray', '-s', `${WIDTH}x${HEIGHT}`, '-r', RATE, '-i', '-', '-re', '-f', 'lavfi', '-i', 'sine=frequency=300:sample_rate=48000',
    ...(noisy ? ['-vf', 'noise=alls=50:allf=t'] : []),
    '-c:v', 'libx264', '-preset', 'veryfast', '-pix_fmt', 'yuv420p', '-bf', '2', '-g', RATE * 2, '-b:v', '2500k', '-maxrate', '2500k', '-bufsize', '2500k', '-c:a', 'aac', '-b:a', '160k', '-f', 'flv', `${setup.address}/${setup.key}`], { stdio: ['pipe', 'ignore', 'inherit'] });
  sending.add(ffmpeg);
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
  const ended = new Promise((done) => ffmpeg.once('exit', (code) => { clearInterval(clock); sending.delete(ffmpeg); done(code); }));
  return { ended, kill: () => { ffmpeg.kill('SIGKILL'); return ended; } };
}

/** Puts `readClock(video)` in the page: the time that is in the picture. */
export const readClock = () => {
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
