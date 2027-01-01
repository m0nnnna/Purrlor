// A server with a database of its own, for the tests in this folder.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const here = import.meta.dirname;
export const { chromium } = createRequire(join(here, '../../apps/web/package.json'))('@playwright/test');

/** A port nothing uses, so that several tests can run at once. */
export const freePort = () => new Promise((done) => {
  const found = createServer().listen(0, '127.0.0.1', () => {
    const { port } = found.address();
    found.close(() => done(port));
  });
});

/** What connects a server to the LiveKit of compose.yml, whose news goes to this one port. */
export const LIVEKIT = {
  PURRLOR_LIVEKIT: 'ws://127.0.0.1:57880', PURRLOR_LIVEKIT_INSIDE: 'http://127.0.0.1:57880',
  PURRLOR_LIVEKIT_KEY: 'dev-key', PURRLOR_LIVEKIT_SECRET: 'dev-secret-that-is-long-enough-for-livekit',
};
export const NEWS_PORT = 57883;

/** `program` is another server than the one built here, such as an older one. */
export async function start(what, more = {}, build = 'debug', program = join(here, `../target/${build}/purrlor-server`)) {
  // `PORT`: for a LiveKit of the test's own, which sends its news there.
  const port = Number(more.PORT) || (more.PURRLOR_LIVEKIT ? NEWS_PORT : await freePort());
  const origin = `http://localhost:${port}`;
  const folder = mkdtempSync(join(tmpdir(), `purrlor-${what}-`));
  const database = `${what}_${process.pid}`;
  const sql = (text, on = database) => execFileSync('docker', ['compose', '-f', join(here, 'compose.yml'), 'exec', '-T', 'postgres', 'psql', '-U', 'postgres', '-d', on, '-qAtv', 'ON_ERROR_STOP=1'], { input: text, encoding: 'utf8' }).trim();
  // With a site of the test's own for link previews, the server is the one built to reach it.
  let serving = more.PURRLOR_TEST_SITE ? join(here, `../target/${build}/examples/test-server`) : program;
  const env = {
    ...process.env,
    DATABASE_URL: `postgres://postgres:purrlor@127.0.0.1:55432/${database}`,
    PURRLOR_DOMAIN: 'localhost', PURRLOR_ORIGIN: origin, PURRLOR_LISTEN: `127.0.0.1:${port}`,
    PURRLOR_SIGN_UP: 'on', PURRLOR_SECRET_FILE: join(folder, 'secret.key'), PURRLOR_MEDIA: join(folder, 'media'), ...more,
  };
  sql(`create database ${database}`, 'postgres');
  let running;
  const up = async () => {
    running = spawn(serving, { env, stdio: ['ignore', 'inherit', 'inherit'] });
    for (let tries = 0; !(await fetch(`${origin}/healthz`).catch(() => null))?.ok; tries++) {
      assert(tries < 100, 'the server starts');
      await new Promise((done) => setTimeout(done, 100));
    }
    // Nobody is shown the welcome guide, which would be in the way of what is tested. Older servers have none.
    sql("do $$ begin alter table accounts alter column welcomed set default true; exception when undefined_column then null; end $$");
  };
  const down = async (signal) => {
    if (!running || running.exitCode !== null || running.signalCode !== null) return running?.exitCode;
    const ended = new Promise((done) => running.once('exit', done));
    running.kill(signal);
    return ended;
  };
  await up();
  return {
    origin, sql, up, down,
    /** Other settings from the next `up` on. */
    set: (more) => Object.assign(env, more),
    /** Another program from the next `up` on, on the same database. */
    swap: (other) => (serving = program = other),
    /** Runs one of its commands. */
    run: (...args) => execFileSync(program, args, { env }),
    secret: env.PURRLOR_SECRET_FILE,
    async drop() {
      await down();
      sql(`drop database if exists ${database} with (force)`, 'postgres');
      rmSync(folder, { recursive: true });
    },
  };
}

/** Puts many messages in a channel, as if they had been written over the last days. */
export function seed(sql, space, channel, by, count) {
  sql(`with log as (update logs set last = last + ${count}, first = last + ${count} + 1 where id = 's/${space}' returning last - ${count} as before)
    insert into messages (id, channel, n, changed, at, by, text)
    select gen_random_uuid(), '${channel}', before + i, before + i, (extract(epoch from now()) * 1000)::bigint - (${count} - i)::bigint * 400000, case when i % 5 < 3 then '@${by}:localhost' else '@someone:localhost' end,
      'Message ' || i || '. ' || repeat('Words of a message that may be long. ', i * 7 % 11) from log, generate_series(1, ${count}) i`);
  sql(`insert into read_markers select account, '${channel}', (select last from logs where id = 's/${space}') from members where space = '${space}' on conflict (account, channel) do update set n = excluded.n`);
}

/** A device that has passkeys. `verified` is whether its fingerprint reader knows the person. */
export async function passkeyDevice(page, verified = true) {
  const devtools = await page.context().newCDPSession(page);
  await devtools.send('WebAuthn.enable');
  await devtools.send('WebAuthn.addVirtualAuthenticator', {
    options: { protocol: 'ctap2', transport: 'internal', hasResidentKey: true, hasUserVerification: true, isUserVerified: verified, automaticPresenceSimulation: true },
  });
}

/** A mail server that only keeps what it gets, as `{ to, text }`. */
export async function mailbox() {
  const mails = [];
  const there = createServer((socket) => {
    let [rest, to, text, inside] = ['', '', '', false];
    socket.on('error', () => {});
    socket.write('220 here\r\n');
    socket.on('data', (data) => {
      const lines = (rest + data).split('\r\n');
      rest = lines.pop();
      for (const line of lines) {
        if (inside && line !== '.') {
          text += `${line}\n`;
          continue;
        }
        if (inside) mails.push({ to, text });
        if (line.startsWith('RCPT TO:')) to = line.slice(9, -1);
        inside = line === 'DATA';
        if (inside) text = '';
        socket.write(inside ? '354 go on\r\n' : '250 yes\r\n');
      }
    });
  });
  await new Promise((done) => there.listen(0, '127.0.0.1', done));
  return { address: `smtp://127.0.0.1:${there.address().port}`, mails, close: () => there.close() };
}

/** These browsers have no graphics card, and the app would draw less in them. It is to be tested as most people see it. */
export const everything = (context) => context.addInitScript(() => {
  try {
    localStorage.setItem('weak', '[false, 9000000000000000]');
  } catch {}
});
