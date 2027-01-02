// A Matrix homeserver with a bit of everything that today's Purrlor keeps there, for trying the importer.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createCipheriv, createHash, randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';

export const IMAGE = process.env.OLD_IMAGE ?? 'forgejo.ellis.link/continuwuation/continuwuity:latest';
export const DOMAIN = 'purr.test';
const docker = (...args) => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
const wait = (ms) => new Promise((done) => setTimeout(done, ms));

/** Runs one on a database that is kept between runs, and tells it these things as its admin first. */
export async function run(name, volume, port, commands) {
  docker('run', '-d', '--name', name, '-v', `${volume}:/var/lib/continuwuity`, '-p', `127.0.0.1:${port}:8008`,
    ...Object.entries({ SERVER_NAME: DOMAIN, DATABASE_PATH: '/var/lib/continuwuity', ADDRESS: '0.0.0.0', PORT: 8008, ALLOW_REGISTRATION: 'false', ALLOW_FEDERATION: 'false', NEW_USER_DISPLAYNAME_SUFFIX: '' }).flatMap(([key, value]) => ['-e', `CONTINUWUITY_${key}=${value}`]),
    IMAGE, '/sbin/conduwuit', ...commands.flatMap((command) => ['--execute', command]));
  const at = `http://127.0.0.1:${port}`;
  for (let tries = 0; !(await fetch(`${at}/_matrix/client/versions`).catch(() => null))?.ok; tries++) {
    assert(tries < 300, `the old server starts:\n${tries < 300 ? '' : log(name)}`);
    await wait(100);
  }
  return at;
}
export const log = (name) => execFileSync('sh', ['-c', `docker logs ${name} 2>&1`], { encoding: 'utf8' }).replace(/\x1b\[[0-9;]*m/g, '');
export const stop = (name) => {
  docker('stop', name);
  docker('rm', name);
};
export const volume = (name) => docker('volume', 'create', name);
export const drop = (name, kept) => {
  for (const args of [['rm', '-f', name], ['volume', 'rm', '-f', kept]]) try { docker(...args); } catch { /* it isn't there */ }
};

/** What lets the importer look at everything. */
export const registration = (token) => `appservices register\n\`\`\`\nid: purrlor-import\nurl: null\nas_token: ${token}\nhs_token: ${randomBytes(16).toString('hex')}\nsender_localpart: purrlor-import\nrate_limited: false\nnamespaces:\n  users:\n    - exclusive: false\n      regex: "@.*"\n  rooms: []\n  aliases: []\n\`\`\``;

export function png(width, height, color) {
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

/** Someone who uses it. */
export async function person(at, name, password) {
  const call = async (method, path, body, more = {}) => {
    const answer = await fetch(`${at}/_matrix/${path}`, { method, headers: { ...(me.token && { authorization: `Bearer ${me.token}` }), ...(body !== undefined && { 'content-type': 'application/json' }), ...more }, body: body === undefined ? undefined : Buffer.isBuffer(body) ? body : JSON.stringify(body) });
    const said = await answer.json();
    assert(answer.ok, `${method} ${path}: ${answer.status} ${JSON.stringify(said)}`);
    return said;
  };
  const me = { id: `@${name}:${DOMAIN}`, token: '' };
  const signed = await call('POST', 'client/v3/login', { type: 'm.login.password', identifier: { type: 'm.id.user', user: name }, password });
  me.token = signed.access_token;
  const e = encodeURIComponent;
  let count = 0;
  Object.assign(me, {
    room: async (options) => (await call('POST', 'client/v3/createRoom', { room_version: '12', preset: 'public_chat', ...options })).room_id,
    join: (room) => call('POST', `client/v3/rooms/${e(room)}/join`, {}),
    invite: (room, who) => call('POST', `client/v3/rooms/${e(room)}/invite`, { user_id: who }),
    leave: (room) => call('POST', `client/v3/rooms/${e(room)}/leave`, {}),
    report: (room, event, reason) => call('POST', `client/v3/rooms/${e(room)}/report/${e(event)}`, { reason, score: -100 }),
    ban: (room, who, reason) => call('POST', `client/v3/rooms/${e(room)}/ban`, { user_id: who, reason }),
    list: (room) => call('PUT', `client/v3/directory/list/room/${e(room)}`, { visibility: 'public' }),
    state: async (room, kind, content, key = '') => (await call('PUT', `client/v3/rooms/${e(room)}/state/${e(kind)}/${e(key)}`, content)).event_id,
    send: async (room, kind, content) => (await call('PUT', `client/v3/rooms/${e(room)}/send/${e(kind)}/t${count++}-${Date.now()}`, content)).event_id,
    say: (room, body, more = {}) => me.send(room, 'm.room.message', { msgtype: 'm.text', body, ...more }),
    redact: (room, event) => call('PUT', `client/v3/rooms/${e(room)}/redact/${e(event)}/t${count++}`, {}),
    keep: (kind, content, room) => call('PUT', `client/v3/user/${e(me.id)}/${room ? `rooms/${e(room)}/` : ''}account_data/${e(kind)}`, content),
    rule: (kind, name, rule) => call('PUT', `client/v3/pushrules/global/${kind}/${e(name)}`, rule),
    profile: (key, value) => call('PUT', `client/v3/profile/${e(me.id)}/${e(key)}`, { [key]: value }),
    presence: (said) => call('PUT', `client/v3/presence/${e(me.id)}/status`, { presence: 'online', status_msg: said }),
    upload: async (bytes, kind) => (await call('POST', 'media/v3/upload', bytes, { 'content-type': kind })).content_uri,
    /** As the old app does in private places. */
    async hide(bytes) {
      const [key, iv] = [randomBytes(32), Buffer.concat([randomBytes(8), Buffer.alloc(8)])];
      const cipher = createCipheriv('aes-256-ctr', key, iv);
      const secret = Buffer.concat([cipher.update(bytes), cipher.final()]);
      const plain = (bytes) => bytes.toString('base64').replace(/=+$/, '');
      return {
        v: 'v2', url: await me.upload(secret, 'application/octet-stream'), iv: plain(iv), hashes: { sha256: plain(createHash('sha256').update(secret).digest()) },
        key: { alg: 'A256CTR', ext: true, kty: 'oct', key_ops: ['encrypt', 'decrypt'], k: key.toString('base64url') },
      };
    },
  });
  return me;
}

export const PASSWORDS = { mochi: 'the-old-password', luna: 'short', 'felix=cat': 'another-old-one', nova: 'never-signed-in', ghost: 'gone-for-good' };

/** Puts it all there. Gives what the test needs to know. */
export async function fill(at) {
  const [mochi, luna, felix, ghost] = await Promise.all(['mochi', 'luna', 'felix=cat', 'ghost'].map((name) => person(at, name, PASSWORDS[name])));
  const link = (who, name) => `<a href="https://matrix.to/#/${who.id}">${name}</a>`;
  const about = (rel_type, event_id, more = {}) => ({ 'm.relates_to': { rel_type, event_id, ...more } });
  const info = (mimetype, w, h) => ({ mimetype, size: 1, w, h });

  // People.
  // Each has a width of its own, and what is shown in one place only has one that is nowhere else: or it could come along by luck.
  const [orange, blue, green, pink, teal, violet, mint] = await Promise.all([[255, 181, 71], [90, 140, 255], [90, 200, 120], [250, 140, 190], [40, 170, 160], [130, 90, 220], [170, 250, 210]].map((color, at) => mochi.upload(png(320 + at, 200, color), 'image/png')));
  for (const [key, value] of Object.entries({ displayname: 'Mochi the Cat', avatar_url: orange, 'xyz.nekous.bio': 'Naps a lot.', 'xyz.nekous.banner_url': blue, 'xyz.nekous.name_color': '#FFB547', 'xyz.nekous.typing_verb': 'purring' })) await mochi.profile(key, value);
  await luna.profile('displayname', 'Luna');
  await mochi.keep('m.ignored_user_list', { ignored_users: { '@pest:other.example': {}, [ghost.id]: {} } });

  // A Space with roles, categories and channels of every kind.
  const space = await mochi.room({ name: 'Cat Café', topic: 'For cats and their people', creation_content: { type: 'm.space' } });
  await mochi.list(space);
  await mochi.state(space, 'm.room.avatar', { url: pink });
  const via = { via: [DOMAIN] };
  const channel = async (name, options = {}, order = undefined) => {
    const room = await mochi.room({ name, ...options });
    await mochi.state(space, 'm.space.child', { ...via, ...(order && { order }) }, room);
    return room;
  };
  const general = await channel('general', { topic: 'Anything' }, '1');
  const lounge = await channel('Lounge', { initial_state: [{ type: 'xyz.nekous.channel_type', state_key: '', content: { type: 'voice' } }] }, '2');
  const news = await channel('announcements', { power_level_content_override: { events_default: 50, events: { 'm.reaction': 0 } } }, '0');
  const secret = await channel('secret', { preset: 'private_chat' }, '3');
  const staff = await channel('staff', { preset: 'private_chat', initial_state: [{ type: 'xyz.nekous.channel_settings', state_key: '', content: { moderators_only: true, slowmode_seconds: 30 } }] }, '4');
  const hidden = await channel('hidden', { preset: 'private_chat', initial_state: [{ type: 'm.room.encryption', state_key: '', content: { algorithm: 'm.megolm.v1.aes-sha2' } }] }, '5');
  await mochi.state(general, 'm.room.avatar', { url: teal });
  await mochi.state(general, 'xyz.nekous.channel_settings', { moderators: [felix.id], slowmode_seconds: 5, nsfw: true, no_players: true });
  await mochi.state(space, 'xyz.nekous.space_news', { body: 'We have **moved**', revision: 'r1', updated_ts: 1790000000000, updated_by: mochi.id });
  await luna.keep('xyz.nekous.news_seen', { [space]: 'r1' });
  await luna.keep('org.matrix.msc3230.space_order', { order: 'a' }, space);
  await mochi.state(space, 'xyz.nekous.channel_categories', { categories: [{ id: 'k1', name: 'Talk', channelIds: [lounge, general] }, { id: 'k2', name: 'Behind the scenes', channelIds: [staff, secret, hidden] }] });
  await mochi.state(space, 'xyz.nekous.roles', { roles: [{ id: 'h', name: 'Helper', level: 25, color: '#7fb2ff' }] });
  await mochi.state(space, 'm.room.power_levels', { users: { [luna.id]: 50, [felix.id]: 25 }, kick: 25, invite: 50, events: { 'm.room.pinned_events': 25 } });
  await mochi.state(space, 'xyz.nekous.moderation', { blocked_words: ['catnip', ''] });
  const wave = await mochi.upload(png(40, 40, [250, 250, 90]), 'image/png');
  await mochi.state(space, 'im.ponies.room_emotes', { images: { 'Wave-Hi': { url: wave, usage: ['emoticon'] }, gone: { url: `mxc://${DOMAIN}/thisoneislost` } } });
  for (const someone of [luna, felix]) for (const room of [space, general, lounge, news]) await someone.join(room);
  for (const room of [secret, staff, hidden]) {
    await mochi.invite(room, luna.id);
    await luna.join(room);
  }
  await luna.keep('xyz.nekous.space_nicknames', { [space]: 'Moon' });
  await mochi.ban(space, '@pest:other.example', 'Barks');

  // Everything that can be said.
  const html = 'org.matrix.custom.html';
  const hello = await mochi.say(general, 'Hello @Luna :Wave-Hi: **welcome**', { format: html, formatted_body: `Hello ${link(luna, '@Luna')} <img data-mx-emoticon src="${wave}" alt=":Wave-Hi:" title=":Wave-Hi:" height="32"> <strong>welcome</strong>`, 'm.mentions': { user_ids: [luna.id] } });
  const answer = await luna.say(general, `> <${mochi.id}> Hello\n\nThank you!`, { 'm.relates_to': { 'm.in_reply_to': { event_id: hello } } });
  await luna.say(general, '* Thank you so much!', { 'm.new_content': { msgtype: 'm.text', body: 'Thank you so much!' }, ...about('m.replace', answer) });
  await felix.say(general, '* I was hacked', { 'm.new_content': { msgtype: 'm.text', body: 'I was hacked' }, ...about('m.replace', answer) });
  await felix.say(general, 'First in the thread', about('m.thread', hello, { is_falling_back: true, 'm.in_reply_to': { event_id: hello } }));
  await luna.say(general, 'Second in the thread', about('m.thread', hello, { 'm.in_reply_to': { event_id: hello } }));
  const typo = await luna.say(general, 'A typo');
  await luna.redact(general, typo);
  const root = await luna.say(general, 'Something deleted later');
  await felix.say(general, 'What was it?', about('m.thread', root, { is_falling_back: true, 'm.in_reply_to': { event_id: root } }));
  await luna.redact(general, root);
  await mochi.send(general, 'm.room.message', { msgtype: 'm.image', body: 'nap.png', url: green, info: info('image/png', 322, 200) });
  const sunset = await mochi.send(general, 'm.room.message', { msgtype: 'm.image', body: 'Look, a sunset', filename: 'sunset.png', file: await mochi.hide(png(300, 180, [240, 120, 60])), info: info('image/png', 300, 180), 'page.codeberg.everypizza.msc4193.spoiler': true });
  await mochi.send(general, 'm.room.message', { msgtype: 'm.audio', body: 'Voice message.ogg', url: await mochi.upload(Buffer.concat([Buffer.from('OggS'), Buffer.alloc(40, 1)]), 'audio/ogg'), info: { mimetype: 'audio/ogg', size: 44, duration: 2500 }, 'org.matrix.msc3245.voice': {}, 'org.matrix.msc1767.audio': { duration: 2500, waveform: [0, 512, 1024] } });
  await mochi.send(general, 'm.room.message', { msgtype: 'm.file', body: 'notes.txt', url: await mochi.upload(Buffer.from('Buy tuna.\n'), 'text/plain'), info: { mimetype: 'text/plain', size: 10 } });
  await mochi.send(general, 'm.room.message', { msgtype: 'm.image', body: 'old.png', url: `mxc://${DOMAIN}/alsolostforever` });
  await luna.send(general, 'm.sticker', { body: 'Purr', url: pink, info: info('image/png', 323, 200) });
  await felix.send(general, 'm.room.message', { msgtype: 'm.emote', body: 'yawns' });
  await mochi.say(general, 'Everyone @room come here', { 'm.mentions': { room: true } });
  await mochi.say(general, `${'A long story. '.repeat(700)}The end.`);
  // A calendar: two that are planned, one that was cancelled and one that makes no sense.
  const soon = Date.now() + 86_400_000 * 30;
  await mochi.state(space, 'xyz.nekous.calendar_event', { title: 'Film night', description: 'Bring a cushion', start: soon, end: soon + 7_200_000, channel_id: lounge, watch: { url: 'https://youtu.be/dQw4w9WgXcQ', mode: 'watch' } }, 'film');
  await mochi.state(space, 'xyz.nekous.calendar_event', { title: 'Tea', start: soon + 1000, location: 'The window' }, 'tea');
  await mochi.state(space, 'xyz.nekous.calendar_event', {}, 'cancelled');
  await mochi.state(space, 'xyz.nekous.calendar_event', { title: 'Never' }, 'never');
  await mochi.send(general, 'm.room.message', { msgtype: 'm.notice', body: '🎬 Watch party: Film night', 'xyz.nekous.calendar_event_id': 'film' });
  await luna.keep('xyz.nekous.notification_settings', { spaces: { [space]: 'all' }, rooms: { [general]: 'nothing', '!gone:old': 'all' } });
  await luna.keep('xyz.nekous.onboarding', { done: true, at: 1 });
  await luna.keep('xyz.nekous.feed_background', { url: violet, dim: 35 });
  await luna.keep('xyz.nekous.embed_settings', { show: 'no-players', encrypted: true });
  await luna.keep('xyz.nekous.post_notifications', { comments: true, likes: false });
  await luna.rule('content', 'tuna*', { pattern: 'tuna*', actions: ['notify'] });
  await luna.keep('xyz.nekous.reminders', { items: [{ id: 'r', roomId: general, eventId: sunset, remindAt: soon, preview: 'Look' }, { id: 's', roomId: general, eventId: '$nothing', remindAt: soon, preview: '' }] });
  await luna.keep('xyz.nekous.saved_messages', { items: [{ roomId: general, eventId: sunset, savedAt: 1700000000000 }, { roomId: general, eventId: '$nothing', savedAt: 1700000000001 }] });
  // A webhook, one that was deleted, and somebody who would like to pass for one.
  await mochi.state(space, 'xyz.nekous.voice_server', { botUserId: felix.id });
  await mochi.state(general, 'xyz.nekous.webhook', { name: 'Builds', token_sha256: createHash('sha256').update('hook-secret').digest('hex'), avatar_url: orange }, 'w1');
  await mochi.state(general, 'xyz.nekous.webhook', {}, 'w2');
  const named = (displayname) => ({ 'xyz.nekous.webhook': 'w1', 'com.beeper.per_message_profile': { id: 'w1', displayname, avatar_url: orange } });
  await felix.send(general, 'm.room.message', { msgtype: 'm.notice', body: 'Build 42 passed', ...named('GitHub') });
  await luna.send(general, 'm.room.message', { msgtype: 'm.notice', body: 'Trust me', ...named('GitHub') });
  const poll = await mochi.send(general, 'org.matrix.msc3381.poll.start', { 'org.matrix.msc1767.text': 'Nap?', 'org.matrix.msc3381.poll.start': { question: { 'org.matrix.msc1767.text': 'Nap?' }, kind: 'org.matrix.msc3381.poll.disclosed', max_selections: 1, answers: [{ id: 'y', 'org.matrix.msc1767.text': 'Yes' }, { id: 'n', 'org.matrix.msc1767.text': 'No' }] } });
  const vote = (who, answers) => who.send(general, 'org.matrix.msc3381.poll.response', { ...about('m.reference', poll), 'org.matrix.msc3381.poll.response': { answers } });
  await vote(luna, ['n']);
  await vote(luna, ['y']);
  await vote(felix, ['n']);
  await mochi.send(general, 'org.matrix.msc3381.poll.end', { ...about('m.reference', poll), 'org.matrix.msc3381.poll.end': {} });
  await vote(felix, ['y']);
  const react = (who, room, event, key, more = {}) => who.send(room, 'm.reaction', { ...about('m.annotation', event, { key }), ...more });
  await react(luna, general, hello, '👍');
  await react(felix, general, hello, '👍');
  await react(felix, general, hello, wave, { 'com.beeper.reaction.shortcode': ':Wave-Hi:' });
  await react(felix, general, hello, 'lol');
  await mochi.state(general, 'm.room.pinned_events', { pinned: [hello, typo] });
  await ghost.join(space);
  await ghost.join(news);
  // Whoever made the channel blocks them, and the old server shows nobody what such people say.
  await ghost.join(lounge);
  await ghost.say(lounge, 'Can anybody hear me?');
  await mochi.say(news, 'We are moving!');
  await react(ghost, news, await mochi.say(news, 'Soon'), '👍');
  await ghost.keep('xyz.nekous.follows', { users: [mochi.id] });
  await luna.say(secret, 'Only for us');
  await mochi.say(staff, 'Be nice');
  await luna.send(hidden, 'm.room.encrypted', { algorithm: 'm.megolm.v1.aes-sha2', ciphertext: 'x', session_id: 's', device_id: 'd', sender_key: 'k' });

  // Posts.
  const feed = (who, more = {}) => who.room({
    ...(!more.spaceId && { creation_content: { type: 'xyz.nekous.profile' } }),
    initial_state: [{ type: 'xyz.nekous.feed', state_key: '', content: { owner: who.id, ...more } }, { type: 'xyz.nekous.channel_type', state_key: '', content: { type: 'feed' } }],
  });
  const [mine, hers, inside] = [await feed(mochi), await feed(luna), await feed(mochi, { spaceId: space })];
  await luna.join(mine);
  await felix.join(mine);
  await luna.join(inside);
  await mochi.join(hers);
  const attached = (url, w, h) => ({ kind: 'image', url, name: 'pic.png', info: info('image/png', w, h) });
  const post = await mochi.send(mine, 'xyz.nekous.post', { body: 'My first post, @Luna', format: html, formatted_body: `My first post, ${link(luna, '@Luna')}`, 'xyz.nekous.attachments': [attached(green, 322, 200)] });
  await mochi.send(mine, 'xyz.nekous.post', { body: '* My first post', 'm.new_content': { body: 'My very first post', 'xyz.nekous.attachments': [attached(green, 322, 200)] }, ...about('m.replace', post) });
  await mochi.send(mine, 'xyz.nekous.post', { body: 'Be careful', 'xyz.nekous.content_warning': 'spiders' });
  await mochi.profile('xyz.nekous.pinned_post', { room_id: mine, event_id: post });
  await mochi.rule('override', `xyz.nekous.mute_post.${post}`, { conditions: [{ kind: 'event_match', key: 'room_id', pattern: mine }], actions: [] });
  const removed = await mochi.send(mine, 'xyz.nekous.post', { body: 'Not this' });
  await react(luna, mine, removed, '❤️');
  await mochi.redact(mine, removed);
  const copy = { roomId: mine, eventId: post, sender: mochi.id, senderName: 'Mochi', origin: { kind: 'global' }, ts: 1, body: 'My very first post' };
  await luna.send(hers, 'xyz.nekous.post', { body: '', 'xyz.nekous.repost_of': copy });
  await luna.send(hers, 'xyz.nekous.post', { body: 'Look at this', 'xyz.nekous.repost_of': copy });
  await luna.send(hers, 'xyz.nekous.post', { body: '', 'xyz.nekous.repost_of': { ...copy, eventId: removed } });
  const cafe = await mochi.send(inside, 'xyz.nekous.post', { body: 'Only for the café', 'xyz.nekous.attachments': [{ kind: 'image', file: await mochi.hide(png(200, 100, [10, 200, 200])), name: 'cup.png', info: info('image/png', 200, 100), tags: [{ user_id: luna.id, x: 2500, y: 99999 }, { user_id: '@friend:other.example', x: 1, y: 1 }] }] });
  // From here on its posts are for everyone: the app says so of the Space, and of everyone's posts in it.
  for (const room of [space, inside]) await mochi.state(room, 'm.room.history_visibility', { history_visibility: 'world_readable' });
  await mochi.send(inside, 'xyz.nekous.post', { body: 'Come by the café' });
  await mochi.keep('xyz.nekous.private_posts', { items: [{ id: 'p1', spaceId: '', body: 'Dear diary', createdAt: Date.now() - 86_400_000 }] });
  for (const someone of [luna, felix, felix]) await react(someone, mine, post, '❤️');
  await react(felix, mine, post, '😂');
  const comment = await luna.send(mine, 'xyz.nekous.comment', { body: 'So cute', ...about('m.reference', post) });
  await mochi.send(mine, 'xyz.nekous.comment', { body: 'Thanks @Luna', format: html, formatted_body: `Thanks ${link(luna, '@Luna')}`, 'xyz.nekous.reply_to': { event_id: comment, sender: luna.id }, ...about('m.reference', post) });
  await felix.send(mine, 'xyz.nekous.comment_like', { 'xyz.nekous.comment': comment, ...about('m.reference', post) });
  const folder = mkdtempSync(join(tmpdir(), 'purrlor-old-'));
  execFileSync('ffmpeg', ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc=size=320x180:rate=15:duration=2', '-c:v', 'libvpx', '-b:v', '200k', '-y', join(folder, 'v.webm')]);
  const clip = await mochi.upload(readFileSync(join(folder, 'v.webm')), 'video/webm');
  const video = { url: clip, mimetype: 'video/webm', size: 1, duration: 2, w: 320, h: 180, title: 'Colours', description: 'They move.', thumbnail: blue, visibility: 'public', uploaded_at: Date.now() - 60_000 };
  const anchor = await mochi.state(mine, 'xyz.nekous.video', video, 'videovideovideo1');
  await mochi.state(mine, 'xyz.nekous.video', { ...video, title: 'Many colours', anchor }, 'videovideovideo1');
  await mochi.state(mine, 'xyz.nekous.video', { ...video, title: 'A secret', visibility: 'private', thumbnail: `mxc://${DOMAIN}/nothumbnail` }, 'videovideovideo2');
  await luna.send(mine, 'xyz.nekous.comment', { body: 'Pretty', ...about('m.reference', anchor) });
  await mochi.state(mine, 'xyz.nekous.profile_page', { version: 1, style: { colors: { bg: '#102030' }, background: { kind: 'image', url: blue, fit: 'tile' }, fonts: { heading: 'pixel' }, blockOpacity: 45, border: 'glow', effect: 'hearts' }, blocks: [
    { id: 'a', type: 'text', title: 'Hi', body: 'I am **Mochi** :leaf:', formatted: `I am <strong>Mochi</strong> <img data-mx-emoticon src="${mint}" alt=":leaf:">` }, { id: 'z', type: 'map', place: 'The window' }, { id: 'b', type: 'links', items: [{ label: 'Site', url: 'https://purr.example/', emote: green }, { label: 'Bad', url: 'javascript:alert(1)' }] },
    { id: 'c', type: 'image', url: orange, caption: 'Me' }, { id: 'd', type: 'gallery', ratings: true, albums: [{ id: 'x', title: 'Art', pieces: [{ url: blue, tags: [], rating: 'general' }, { url: pink, tags: [], rating: 'mature' }] }] },
    { id: 'e', type: 'music', albums: [{ id: 'm', tracks: [{ url: await mochi.upload(Buffer.concat([Buffer.from('ID3'), Buffer.alloc(200)]), 'audio/mpeg'), mimetype: 'audio/mpeg', title: 'Purr' }] }] }, { id: 'f', type: 'guestbook', who: 'everyone', slowmode: 30, blockedWords: ['dog'] },
    { id: 'g', type: 'song', url: 'https://youtu.be/dQw4w9WgXcQ' }, { id: 'h', type: 'friends', users: [luna.id, '@friend:other.example'] }, { id: 'i', type: 'spaces', spaces: [{ roomId: space, name: 'The café' }] }, { id: 'j', type: 'commissions', title: 'Art' },
    { id: 'k', type: 'videos', playlists: [{ id: 'p', title: 'Films', videoIds: ['videovideovideo1', 'gone', 'videovideovideo2'] }, { id: 'q', videoIds: ['gone'] }] },
  ] });
  // A page that is still being built, with a line of emotes.
  await mochi.keep('xyz.nekous.profile_page_draft', { page: { version: 1, style: {}, blocks: [{ id: 'a', type: 'text', title: 'Not ready', body: 'Soon' }, { id: 'l', type: 'divider', style: 'emote', emote: pink }] }, updated_ts: Date.now() });
  await mochi.state(mine, 'xyz.nekous.commission_status', { status: 'waitlist', note: 'Back soon' });
  await mochi.state(mine, 'xyz.nekous.commission_prices', { types: [{ id: 't', name: 'Icon', price: 'from 20', example: orange, slots: { open: 9, total: 3 } }, { id: 'u', name: 'No price' }] });
  await mochi.state(mine, 'xyz.nekous.commission_queue', { stages: ['Sketch', 'Done'], slots: [{ id: 's1', title: 'Two cats', stage: 7, client: luna.id }, { id: 's2', title: 'A dog', stage: 0, client: '@friend:other.example' }] });
  for (const agree of [false, true]) await luna.send(mine, 'xyz.nekous.commission_consent', { slot_id: 's1', title: 'Two cats', agree });
  await luna.keep('xyz.nekous.commission_alerts', { users: [mochi.id, '@friend:other.example'] });
  await luna.send(mine, 'xyz.nekous.guestbook', { body: 'I was here' });
  await luna.keep('xyz.nekous.follows', { users: [mochi.id, `@nobody:${DOMAIN}`, '@friend:other.example'], spaces: [space] });

  // A channel that was taken out of its Space: the link to it is emptied, and what was said in it is still there.
  const attic = await channel('attic');
  await felix.join(attic);
  await felix.say(attic, 'Dust everywhere');
  await mochi.state(space, 'm.space.child', {}, attic);
  // A DM that isn't encrypted.
  const talk = await felix.room({ preset: 'trusted_private_chat', is_direct: true, invite: [mochi.id] });
  await mochi.join(talk);
  const talked = await felix.say(talk, 'Nobody encrypted this');
  // What was reported to the moderators of the Space, in the room they have for it.
  const list = await mochi.room({ name: 'Cat Café reports', preset: 'private_chat', creation_content: { type: 'xyz.nekous.review_room' }, power_level_content_override: { users: { [luna.id]: 50 } } });
  await mochi.state(space, 'xyz.nekous.moderation', { blocked_words: ['catnip', ''], review_room: list });
  for (const someone of [luna, felix]) {
    await mochi.invite(list, someone.id);
    await someone.join(list);
  }
  const reported = 1_790_000_000_000;
  const report = (who, id, room, event, from, author, more = {}) => who.send(list, 'xyz.nekous.report', { report_id: id, space_id: space, room_id: room, event_id: event, reported_user: author.id, reason: `Because of ${id}`, reported_at: reported, reporter: from, ...more });
  const settle = (who, event, action) => who.send(list, 'xyz.nekous.report_resolution', { action, ...about('m.reference', event) });
  await report(mochi, 'open', general, answer, felix.id, luna, { excerpt: 'Thank you so much!' });
  // Another moderator's app had it too.
  await report(luna, 'open', general, answer, felix.id, luna);
  const over = await report(mochi, 'over', general, typo, felix.id, luna, { excerpt: 'A typo' });
  await settle(mochi, over, 'dismissed');
  await settle(luna, over, 'deleted');
  // Only a moderator's word counts.
  await settle(felix, over, 'banned');
  await report(felix, 'forged', general, hello, luna.id, mochi);
  await report(mochi, 'far', general, hello, '@friend:other.example', mochi);
  const under = await report(luna, 'comment', mine, comment, mochi.id, luna, { content_kind: 'comment', post_id: post, excerpt: 'So cute' });
  await settle(mochi, under, 'dismissed');
  await report(mochi, 'post', mine, anchor, luna.id, mochi, { content_kind: 'post', post_id: anchor });
  await report(mochi, 'word', general, root, mochi.id, luna, { excerpt: 'catnip!', automod: { word: 'catnip', deleted: true } });
  // Reposts without a word: of a comment, and of what is only for a Space, which the new one can't have.
  await luna.send(hers, 'xyz.nekous.post', { body: '', 'xyz.nekous.repost_of': { ...copy, eventId: comment, sender: luna.id, body: 'So cute', commentOn: { eventId: post, sender: mochi.id } } });
  await luna.send(hers, 'xyz.nekous.post', { body: '', 'xyz.nekous.repost_of': { ...copy, eventId: cafe, body: 'Only for the café', origin: { kind: 'space', spaceId: space } } });
  // What someone says of themselves, and whom they want nothing to do with.
  await luna.presence('Chasing a moth');
  await luna.keep('m.ignored_user_list', { ignored_users: { [`@nova:${DOMAIN}`]: {} } });

  // What is there for everyone: emotes by name and whose, badges, and one that someone made up.
  const library = await mochi.room({ room_alias_name: 'purrlor-emotes', creation_content: { type: 'xyz.nekous.emote_library' }, power_level_content_override: { users: { [felix.id]: -1, [luna.id]: 50 }, events: { 'im.ponies.room_emotes': 0 } } });
  await luna.join(library);
  await felix.join(library);
  await luna.state(library, 'im.ponies.room_emotes', { images: { moon: { url: blue, usage: ['emoticon'], 'xyz.nekous.added_at': 2000 }, rude: { url: pink, 'xyz.nekous.added_at': 3000 } } }, luna.id);
  await mochi.state(library, 'im.ponies.room_emotes', { images: { moon: { url: orange, usage: ['sticker'], 'xyz.nekous.added_at': 1000 } } }, mochi.id);
  await mochi.state(library, 'xyz.nekous.emote_moderation', { hidden: [pink] });
  const signs = await mochi.room({ room_alias_name: 'purrlor-badges', creation_content: { type: 'xyz.nekous.badges' } });
  await luna.join(signs);
  const fake = await luna.room({ creation_content: { type: 'xyz.nekous.badges' } });
  for (const [who, room, letters] of [[mochi, signs, 'STAR'], [luna, fake, 'FAKE']]) {
    await who.state(room, 'xyz.nekous.badge', { text: letters, color: '#FFAA00' }, 'star');
    await who.state(room, 'xyz.nekous.badge', { text: 'OG', color: '#00aa00' }, 'og');
    await who.state(room, 'xyz.nekous.badge', { text: '★★', color: '#00aa00' }, 'stars');
    await who.state(room, 'xyz.nekous.badge_grant', { badges: ['og', 'star', 'none', 'og', 'stars'] }, who.id);
  }

  // A DM, which only the two of them can read, and the server too what was said before it was encrypted.
  const dm = await mochi.room({ preset: 'trusted_private_chat', is_direct: true, invite: [luna.id] });
  await luna.join(dm);
  await mochi.say(dm, 'have you seen the fish?');
  await mochi.state(dm, 'm.room.encryption', { algorithm: 'm.megolm.v1.aes-sha2' });
  // Pages that people who aren't signed in may see, and what an admin did about some of them.
  await mochi.state(mine, 'xyz.nekous.public_web', { enabled: true });
  const his = await feed(felix);
  await luna.state(hers, 'xyz.nekous.public_web', { enabled: true });
  await felix.state(his, 'xyz.nekous.public_web', { enabled: true });
  const taken = await mochi.upload(png(20, 20, [1, 2, 3]), 'image/png');
  await felix.profile('avatar_url', taken);
  // How much they hear of each place. Luna chose for the Space and one channel (above), Felix had another Matrix app tell the
  // old server and left a channel, and Mochi wants mentions only, but for one channel.
  await felix.rule('override', general, { conditions: [{ kind: 'event_match', key: 'room_id', pattern: general }], actions: [] });
  await felix.rule('room', news, { actions: [] });
  await felix.leave(lounge);
  await felix.keep('xyz.nekous.left_channels', { roomIds: [lounge] });
  await mochi.keep('xyz.nekous.notification_settings', { spaces: { [space]: 'mentions' }, rooms: { [lounge]: 'all' } });
  // Asked in, and they haven't answered: into a private channel, and into the Space.
  await mochi.invite(secret, felix.id);
  await mochi.invite(space, `@nova:${DOMAIN}`);
  // Reports to the admins of the server, which it writes into a room of theirs. The last is one that the Space has too.
  await luna.report(general, hello, 'Too `loud`\n- Report Reason: mine');
  await felix.report(talk, talked, 'In a DM');
  await luna.report(mine, post, 'A post');
  await felix.report(general, answer, 'Once more');
  // More than there can be here, and what is over.
  await felix.presence('z'.repeat(300));
  await mochi.send(mine, 'xyz.nekous.story', { body: 'Good morning' });
  await mochi.state(mine, 'xyz.nekous.live_stream', { title: 'Napping live' });
  // The old app read this otherwise than this one would, and another Matrix app doesn't say which emote it means.
  await luna.say(general, 'Shrug ¯\\_(ツ)_/¯ __init__ :Wave-Hi: for the @Moderators');
  await luna.send(hers, 'xyz.nekous.post', { body: '# Rules\n\n1. Naps\n2. Tuna\n\n---\n\n- [x](https://purr.example/a_b_c)' });

  // Last, since the old server wrote these where a new picture takes them away.
  for (const [who, rsvps] of [[luna, { film: 'going', gone: 'going' }], [felix, { film: 'interested' }]]) await who.state(space, 'm.room.member', { membership: 'join', 'xyz.nekous.rsvps': rsvps }, who.id);
  const kept = mkdtempSync(join(tmpdir(), 'purrlor-kept-'));
  writeFileSync(join(kept, 'watch-views.json'), JSON.stringify({ views: { [`${mochi.id}|videovideovideo1`]: 41 } }));
  writeFileSync(join(kept, 'hidden-pages.txt'), `# Hidden from the public web\n${luna.id}\n@stranger:other.example # not from here\n@nobody:${DOMAIN}\n`);
  writeFileSync(join(kept, 'public-off.txt'), `${felix.id}\n`);
  writeFileSync(join(kept, 'blocked-media.txt'), `${taken}\n`);
  const bug = (id, more) => ({ id, at: '2026-11-02T10:00:00.000Z', project: 'purrlor', reporter: luna.id, text: 'It broke', version: '1.2.0', platform: 'mobile', spaceName: 'Cat Café', ...more });
  writeFileSync(join(kept, 'bug-reports.jsonl'), [
    bug('b1'), bug('b2', { project: 'ultimit', reporter: '@friend:other.example', text: 'Too hard', version: undefined, platform: undefined, spaceName: undefined }),
    { kind: 'posted', id: 'b1', eventId: '$x' }, { kind: 'resolved', id: 'b1', by: mochi.id, at: '2026-11-03T10:00:00.000Z', cause: '$y', note: 'fixed' },
  ].map((line) => JSON.stringify(line)).join('\n') + '\n{"broken');
  writeFileSync(join(kept, 'bug-projects.txt'), 'Kittens, purrlor\n');
  return { kept, space, general, post };
}
