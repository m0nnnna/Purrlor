/* global process, console, fetch, performance */
/**
 * Fills the test homeserver (e2e/start-homeserver.sh) with the account the rebuild's speed targets
 * are measured on: a reader in SPACES Spaces with CHANNELS channels, one channel of BIG messages,
 * (20,000, not the plan's 100,000: the homeserver slows down so much as one busy channel grows that
 * 100,000 would take hours, and the app reads back a page of 30 at a time however many there are),
 * and PEOPLE people with posts of their own. Writes what it made to perf/seed.json.
 */
import { writeFile } from 'node:fs/promises';

const n = (name, fallback) => Number(process.env[name] ?? fallback);
const SPACES = n('SPACES', 50);
const CHANNELS = n('CHANNELS', 500);
const BIG = n('BIG', 20_000);
const PER_CHANNEL = n('PER_CHANNEL', 30);
const PEOPLE = n('PEOPLE', 100);
const POSTS = n('POSTS', 20);
const PARALLEL = n('PARALLEL', 64);
const HOMESERVER = process.env.E2E_HOMESERVER ?? 'http://127.0.0.1:6167';
const TOKEN = process.env.E2E_REGISTRATION_TOKEN ?? 'e2e-registration-token';

const enc = encodeURIComponent;
const run = Date.now().toString(36);
let txn = 0;
let made = 0;
/** A room's ID is a hash of its create event, so two alike in the same millisecond would be one room. */
const marker = () => ({ 'purrlor.perf': `${run}-${(made += 1)}` });

async function request(method, path, body, token) {
  for (let attempt = 0; ; attempt += 1) {
    const res = await fetch(`${HOMESERVER}/_matrix/client/v3${path}`, {
      method,
      headers: { 'Content-Type': 'application/json', ...(token && { Authorization: `Bearer ${token}` }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const data = await res.json().catch(() => ({}));
    if (res.ok || (res.status === 401 && path === '/register')) return data;
    if (attempt === 5) throw new Error(`${method} ${path}: ${res.status} ${JSON.stringify(data)}`);
    await new Promise((done) => setTimeout(done, data.retry_after_ms ?? 200 * 2 ** attempt));
  }
}

async function user(name) {
  const body = { username: `${name}-${run}`, password: `pw-${name}-${run}` };
  const { session } = await request('POST', '/register', body);
  const made = await request('POST', '/register', { ...body, auth: { type: 'm.login.registration_token', token: TOKEN, session } });
  await request('PUT', `/user/${enc(made.user_id)}/account_data/xyz.nekous.onboarding`, { done: true }, made.access_token);
  return { userId: made.user_id, localpart: body.username, password: body.password, accessToken: made.access_token };
}

async function each(items, limit, task) {
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(limit, items.length) }, async () => {
      while (next < items.length) {
        const index = next++;
        await task(items[index], index);
      }
    })
  );
}

const range = (length) => Array.from({ length }, (_, i) => i);
const LINES = [
  'morning all',
  'did the build finish? I left it running overnight and forgot to look before work',
  'yes, **twelve** warnings and no errors, which I will take',
  'here is the page I meant: https://example.com/notes/42 (second half)',
  '😹😹 no way',
  'ok so the plan is: move the camera first, then the lights, and only then worry about the sound, because every time we did it the other way round we had to start again from nothing',
  '`cargo build` then try it again',
  'brb',
];
const send = (from, room, type, content) => request('PUT', `/rooms/${enc(room)}/send/${type}/${run}-${(txn += 1)}`, content, from.accessToken);
const say = (from, room, i) => send(from, room, 'm.room.message', { msgtype: 'm.text', body: `${LINES[i % LINES.length]} #${i}` });
const step = (label) => console.log(`${(performance.now() / 1000).toFixed(1)}s ${label}`);

const reader = await user('reader');
const talkers = await Promise.all(range(8).map((i) => user(`talker${i}`)));
step('accounts');

const join = (who, room) => request('POST', `/join/${enc(room)}`, {}, who.accessToken);
const spaces = [];
await each(range(SPACES), 16, async (i) => {
  const { room_id: id } = await request('POST', '/createRoom', { name: `Space ${i}`, preset: 'public_chat', creation_content: { type: 'm.space', ...marker() } }, talkers[0].accessToken);
  spaces[i] = { id, name: `Space ${i}`, channels: [] };
  await join(reader, id);
});
await each(range(CHANNELS), 16, async (i) => {
  const space = spaces[i % SPACES];
  const name = `channel-${i}`;
  const { room_id: id } = await request(
    'POST',
    '/createRoom',
    { name, preset: 'public_chat', creation_content: marker(), initial_state: [{ type: 'm.space.parent', state_key: space.id, content: { via: ['localhost'], canonical: true } }] },
    talkers[0].accessToken
  );
  await request('PUT', `/rooms/${enc(space.id)}/state/m.space.child/${enc(id)}`, { via: ['localhost'] }, talkers[0].accessToken);
  await join(reader, id);
  await join(talkers[1], id);
  space.channels.push({ id, name });
});
step('Spaces and channels');

const big = spaces[0].channels[0];
await each(talkers.slice(2), 8, (who) => join(who, big.id));
const seedFile = new URL('./seed.json', import.meta.url);
const people = [];
const save = (messages) => writeFile(seedFile, JSON.stringify({ homeserver: HOMESERVER, reader, talkers, spaces, big, bigMessages: messages, people }, null, 1));

// Different rooms don't wait on each other, so the quiet channels, the posts and the big channel go together.
await Promise.all([
  each(spaces.flatMap((s) => s.channels).filter((c) => c !== big), 16, async (channel) => {
    for (let i = 0; i < PER_CHANNEL; i += 1) await say(talkers[i % 2], channel.id, i);
  }).then(() => step('quiet channels')),
  each(range(PEOPLE), 12, async (p) => {
    const who = await user(`person${p}`);
    const { room_id: room } = await request(
      'POST',
      '/createRoom',
      {
        name: `Person ${p}`,
        visibility: 'public',
        creation_content: { type: 'xyz.nekous.profile', ...marker() },
        power_level_content_override: { events: { 'xyz.nekous.post': 100 } },
        initial_state: [
          { type: 'm.room.join_rules', state_key: '', content: { join_rule: 'public' } },
          { type: 'm.room.history_visibility', state_key: '', content: { history_visibility: 'world_readable' } },
          { type: 'xyz.nekous.channel_type', state_key: '', content: { type: 'feed' } },
          { type: 'xyz.nekous.feed', state_key: '', content: { owner: who.userId, profile: true } },
        ],
      },
      who.accessToken
    );
    for (let i = 0; i < POSTS; i += 1) await send(who, room, 'xyz.nekous.post', { body: `${LINES[(p + i) % LINES.length]} (person ${p}, post ${i})` });
    people.push({ userId: who.userId, room });
  }).then(() => step('people and posts')),
  each(range(BIG), 8, async (i) => {
    await say(talkers[i % talkers.length], big.id, i);
    if (i % 5_000 === 4_999) {
      step(`big channel ${i + 1}`);
      await save(i + 1);
    }
  }),
]);
await save(BIG);
step('done');
