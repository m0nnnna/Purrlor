import { describe, expect, it } from 'vitest';
import { MatrixEvent } from 'matrix-js-sdk';
import { MAGIC, messagesOf, packMove, type MoveIndex } from './moveMessages';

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
