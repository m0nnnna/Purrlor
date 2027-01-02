import { describe, expect, it } from 'vitest';
import { MatrixEvent, type MatrixClient } from 'matrix-js-sdk';
import { buildMove, MAGIC, messagesOf, packMove, roomsToMove, type MoveIndex } from './moveMessages';

let count = 0;
const event = (content: Record<string, unknown>, extra: Record<string, unknown> = {}) =>
  new MatrixEvent({ event_id: `$${++count}`, type: 'm.room.message', sender: '@tom:x', origin_server_ts: 1000 + count, content, ...extra });
const read = (events: MatrixEvent[]) => messagesOf(events, '@me:x', (id) => id.slice(1, -2)).said;

describe('messagesOf', () => {
  it('applies edits by the author and leaves out what was deleted', () => {
    const first = event({ msgtype: 'm.text', body: 'helo' });
    const edit = (sender: string, body: string) =>
      event({ msgtype: 'm.text', body: `* ${body}`, 'm.new_content': { msgtype: 'm.text', body }, 'm.relates_to': { rel_type: 'm.replace', event_id: first.getId() } }, { sender });
    const gone = event({}, { unsigned: { redacted_because: { type: 'm.room.redaction' } } });
    const said = read([first, edit('@tom:x', 'hello'), edit('@eve:x', 'I am silly'), gone, event({ msgtype: 'm.text', body: 'mine' }, { sender: '@me:x' })]);
    expect(said.map(({ by, text, me }) => [by, text, me])).toEqual([['tom', 'hello', undefined], ['me', 'mine', true]]);
  });

  it('quotes what a reply answers, once', () => {
    const first = event({ msgtype: 'm.text', body: 'food?' });
    const reply = event({ msgtype: 'm.text', body: '> <@tom:x> food?\n\nyes', 'm.relates_to': { 'm.in_reply_to': { event_id: first.getId() } } });
    const again = event({ msgtype: 'm.text', body: 'now', 'm.relates_to': { 'm.in_reply_to': { event_id: reply.getId() } } });
    expect(read([first, reply, again]).map((message) => message.text)).toEqual(['food?', '> tom: food?\nyes', '> tom: yes\nnow']);
  });

  it('says what a thread is about, what people reacted with, and how they voted', () => {
    const root = event({ msgtype: 'm.text', body: 'trip?\nsoon' });
    const about = (event_id?: string, more = {}) => ({ 'm.relates_to': { rel_type: 'm.thread', event_id, ...more } });
    const inside = event({ msgtype: 'm.text', body: 'where', ...about(root.getId(), { is_falling_back: true, 'm.in_reply_to': { event_id: root.getId() } }) });
    const answer = event({ msgtype: 'm.text', body: 'sea', ...about(root.getId(), { 'm.in_reply_to': { event_id: inside.getId() } }) });
    const react = (sender: string, key: string, more = {}, extra = {}) => event({ 'm.relates_to': { rel_type: 'm.annotation', event_id: root.getId(), key }, ...more }, { type: 'm.reaction', sender, ...extra });
    const poll = event({ 'org.matrix.msc3381.poll.start': { question: { 'org.matrix.msc1767.text': 'tea?' }, answers: [{ id: 'y', 'org.matrix.msc1767.text': 'yes' }, { id: 'n', 'org.matrix.msc1767.text': 'no' }] } }, { type: 'org.matrix.msc3381.poll.start' });
    const vote = (sender: string, id: string) => event({ 'm.relates_to': { rel_type: 'm.reference', event_id: poll.getId() }, 'org.matrix.msc3381.poll.response': { answers: [id] } }, { type: 'org.matrix.msc3381.poll.response', sender });
    const end = () => event({ 'm.relates_to': { rel_type: 'm.reference', event_id: poll.getId() }, 'org.matrix.msc3381.poll.end': {}, body: 'over' }, { type: 'org.matrix.msc3381.poll.end' });
    const said = read([
      root, inside, answer, react('@me:x', '👍'), react('@tom:x', '👍'), react('@tom:x', 'mxc://x/w', { 'com.beeper.reaction.shortcode': ':wave:' }),
      react('@tom:x', '🙈', {}, { unsigned: { redacted_because: { type: 'm.room.redaction' } } }),
      poll, vote('@me:x', 'n'), vote('@tom:x', 'y'), vote('@me:x', 'y'), end(), vote('@tom:x', 'n'),
    ]);
    expect(said.map(({ text, reacted }) => [text, reacted])).toEqual([
      ['trip?\nsoon', [['👍', ['me', 'tom']], [':wave:', ['tom']]]],
      ['> tom: trip?\nwhere', undefined],
      ['> tom: where\nsea', undefined],
      ['tea?\n- yes (2)\n- no (0)', undefined],
    ]);
  });

  it('knows files with and without words, stickers, polls, and what is no message', () => {
    const file = { url: 'mxc://x/abc', key: {}, iv: 'i', hashes: {} };
    const said = read([
      event({ msgtype: 'm.image', body: 'cat.png', file, info: { mimetype: 'image/png', thumbnail_file: { ...file, url: 'mxc://x/small' } } }),
      event({ msgtype: 'm.image', body: 'look', filename: 'dog.png', file }),
      event({ body: 'wave', url: 'mxc://x/st', info: { mimetype: 'image/webp' } }, { type: 'm.sticker' }),
      event({ 'org.matrix.msc3381.poll.start': { question: { 'org.matrix.msc1767.text': 'tea?' }, answers: [{ 'org.matrix.msc1767.text': 'yes' }, { 'org.matrix.msc1767.text': 'no' }] } }, { type: 'org.matrix.msc3381.poll.start' }),
      event({ membership: 'join' }, { type: 'm.room.member' }),
      event({ msgtype: 'm.text', body: '' }),
    ]);
    expect(said.map(({ text, ref }) => [text, ref?.name, ref?.mxc])).toEqual([
      ['', 'cat.png', 'mxc://x/abc'],
      ['look', 'dog.png', 'mxc://x/abc'],
      ['', 'wave', 'mxc://x/st'],
      ['tea?\n- yes\n- no', undefined, undefined],
    ]);
  });
});

const ME = '@me:x';
const ENCRYPTED = { algorithm: 'm.megolm.v1.aes-sha2' };
type State = [type: string, key: string, content: Record<string, unknown>, sender?: string];
/** A room as the client knows it: its members only once they're asked for. */
function room(id: string, state: State[] = [], { members = [ME], name = id, type = undefined as string | undefined, in: membership = 'join' } = {}) {
  const events = state.map(([kind, key, content, sender = ME]) => new MatrixEvent({ type: kind, state_key: key, sender, content, event_id: `${id}${kind}${key}` }));
  let known = [ME];
  const member = (userId: string) => ({ userId, membership: 'join', rawDisplayName: userId.slice(1, -2) });
  return {
    roomId: id,
    name,
    isSpaceRoom: () => type === 'm.space',
    getType: () => type,
    getMyMembership: () => membership,
    getLastActiveTimestamp: () => 0,
    hasEncryptionStateEvent: () => state.some(([kind]) => kind === 'm.room.encryption'),
    loadMembersIfNeeded: async () => ((known = members), true),
    getMembers: () => known.map(member),
    getMember: (userId: string) => (known.includes(userId) ? member(userId) : null),
    currentState: {
      getStateEvents: (kind: string, key?: string) =>
        key === undefined ? events.filter((one) => one.getType() === kind) : events.find((one) => one.getType() === kind && one.getStateKey() === key) ?? null,
    },
  };
}
const link = (id: string, via = ['x']): State => ['m.space.child', id, via.length ? { via } : {}];
const parent = (id: string): State => ['m.space.parent', id, { via: ['x'] }];
const space = (id: string, children: State[], { by = ME, ...more } = {}) => room(id, [['m.room.create', '', { type: 'm.space' }, by], ...children], { type: 'm.space', ...more });
/** `shown` is what Spaces say is in them to someone who isn't; the others refuse. `said` is what was said in each room. */
const client = (rooms: ReturnType<typeof room>[], shown: Record<string, string[]> = {}, said: Record<string, MatrixEvent[]> = {}) =>
  ({
    getUserId: () => ME,
    getRooms: () => rooms,
    getRoom: (id: string) => rooms.find((one) => one.roomId === id) ?? null,
    getRoomHierarchy: async (id: string) => {
      if (!shown[id]) throw new Error('forbidden');
      return { rooms: [id, ...shown[id]].map((room_id) => ({ room_id })) };
    },
    http: { authedRequest: async (_: string, path: string) => ({ chunk: (said[decodeURIComponent(path.split('/')[2])] ?? []).map((one) => one.event).reverse() }) },
  }) as unknown as MatrixClient;
const chosen = async (mx: MatrixClient) => Object.fromEntries((await roomsToMove(mx)).map(({ room: { roomId }, dm, onlyEncrypted }) => [roomId, `${dm ? 'dm' : 'channel'}, ${onlyEncrypted ? 'encrypted' : 'all'}`]));

describe('roomsToMove', () => {
  it('reads conversations in full, whoever began them and whenever they were encrypted', async () => {
    // Nothing is in m.direct: that is only written for whoever began one.
    const rooms = [room('!plain:x'), room('!later:x', [['m.room.encryption', '', ENCRYPTED]]), room('!asked:x', [], { in: 'invite' }), room('!left:x', [], { in: 'leave' })];
    expect(await chosen(client(rooms))).toEqual({ '!plain:x': 'dm, all', '!later:x': 'dm, all' });
  });

  it("leaves a Space's channels to the server, but for what is encrypted", async () => {
    const rooms = [space('!s:x', [link('!open:x'), link('!secret:x')]), room('!open:x', [parent('!s:x')]), room('!secret:x', [parent('!s:x'), ['m.room.encryption', '', ENCRYPTED]])];
    expect(await chosen(client(rooms))).toEqual({ '!secret:x': 'channel, encrypted' });
  });

  it('reads a channel that was taken out of its Space', async () => {
    expect(await chosen(client([space('!s:x', [link('!out:x', [])]), room('!out:x', [parent('!s:x')])]))).toEqual({ '!out:x': 'dm, all' });
  });

  it("reads the channels of other servers' Spaces, which aren't brought", async () => {
    expect(await chosen(client([space('!s:y', [link('!far:y')], { by: '@them:y' }), room('!far:y')]))).toEqual({ '!far:y': 'channel, all' });
  });

  it("asks a Space one isn't in what is in it, and reads in full what it can't tell", async () => {
    const rooms = [
      room('!in:x', [parent('!public:x')]),
      room('!locked:x', [parent('!public:x'), ['m.room.encryption', '', ENCRYPTED]]),
      room('!out:x', [parent('!public:x')]),
      room('!hidden:x', [parent('!private:x')]),
      room('!new:x', [parent('!without-a-server')]),
      room('!far:y', [parent('!public:y')]),
    ];
    const shown = { '!public:x': ['!in:x', '!locked:x'], '!without-a-server': ['!new:x'], '!public:y': ['!far:y'] };
    expect(await chosen(client(rooms, shown))).toEqual({ '!locked:x': 'channel, encrypted', '!out:x': 'dm, all', '!hidden:x': 'dm, all', '!new:x': 'dm, all', '!far:y': 'dm, all' });
  });

  it('leaves out feeds, reports and what else is no conversation', async () => {
    const rooms = [
      room('!feed:x', [['xyz.nekous.channel_type', '', { type: 'feed' }]]),
      room('!page:x', [['xyz.nekous.feed', '', { owner: ME, profile: true }]]),
      room('!reports:x', [['m.room.encryption', '', ENCRYPTED]], { type: 'xyz.nekous.review_room' }),
    ];
    expect(await chosen(client(rooms))).toEqual({});
  });
});

describe('buildMove', () => {
  it('has the messages and names of a DM someone else began, before its members are known', async () => {
    const went = (sender: string, membership: string, displayname?: string) => event({ membership, ...(displayname && { displayname }) }, { type: 'm.room.member', state_key: sender, sender });
    const say = (sender: string, body: string) => event({ msgtype: 'm.text', body }, { sender });
    const mx = client([room('!dm:x', [], { members: [ME, '@tom:x'], name: 'Tom' }), room('!group:x', [], { members: [ME, '@tom:x'] }), space('!s:x', [link('!c:x')]), room('!c:x')], {}, {
      '!dm:x': [say('@tom:x', 'psst'), say(ME, 'what?')],
      // Whoever left isn't among the members any more.
      '!group:x': [went('@ann:x', 'join', 'Ann'), say('@ann:x', 'bye'), went('@ann:x', 'leave')],
      '!c:x': [say('@tom:x', 'the server brings this over')],
    });
    const { blob, counts } = await buildMove(mx, { includeFiles: false });
    expect(counts).toMatchObject({ talks: 2, messages: 3 });
    const reader = new FileReader();
    reader.readAsText(blob.slice(MAGIC.length + 4));
    await new Promise((resolve) => (reader.onload = resolve));
    const { talks } = JSON.parse(reader.result as string) as MoveIndex;
    expect(talks.map(({ room: id, name, dm, people, messages }) => [id, name, dm, people, messages.map(({ by, me, text }) => `${by}${me ? ' (me)' : ''}: ${text}`)])).toEqual([
      ['!dm:x', 'Tom', true, ['tom'], ['tom: psst', 'me (me): what?']],
      ['!group:x', '!group:x', true, ['tom', 'Ann'], ['Ann: bye']],
    ]);
  });
});

describe('packMove', () => {
  it('has the index in front of the files', async () => {
    const index: MoveIndex = { id: 'x', from: 'é.example', at: 1, talks: [] };
    const read = new FileReader();
    read.readAsArrayBuffer(packMove(index, [new Blob(['one']), new Blob(['two'])]));
    await new Promise((resolve) => (read.onload = resolve));
    const bytes = new Uint8Array(read.result as ArrayBuffer);
    const start = MAGIC.length + 4;
    const length = new DataView(bytes.buffer).getUint32(MAGIC.length);
    expect(new TextDecoder().decode(bytes.subarray(0, MAGIC.length))).toBe(MAGIC);
    expect(JSON.parse(new TextDecoder().decode(bytes.subarray(start, start + length)))).toEqual(index);
    expect(new TextDecoder().decode(bytes.subarray(start + length))).toBe('onetwo');
  });
});
