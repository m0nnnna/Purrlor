import { EventType, Method, MatrixEvent, type IEvent, type MatrixClient, type Room } from 'matrix-js-sdk';
import { collectMedia, directRoomIds, fetchMediaBytes, type MediaRef } from './dataExport';
import { readFeedMarker } from './feed';
import { isRedacted } from './ownEvents';
import { findParentSpaceId } from './spaceChildren';

/**
 * "Move my messages" (Account Settings → Your data): the direct messages and encrypted channels this
 * account can read, in one file for the new Purrlor. The server can't bring these over itself
 * (docs/importing.md): only a browser with the keys can read them.
 *
 * The file is MAGIC, the length of the index (4 bytes, big-endian), the index (MoveIndex as JSON,
 * UTF-8) and then the files, one after the other; MovedFile.from counts from the first of those.
 * The new app reads it in `crates/app/web/page.js` (`bring`).
 */

export const MAGIC = 'purrlor messages 1\n';

export type MovedFile = { name: string; type: string; from: number; size: number };
export type MovedMessage = { at: number; by: string; me?: true; text: string; files?: MovedFile[]; lost?: string[] };
/** `room` is how the new app knows a conversation again that it has from an earlier file. */
export type MovedTalk = { room: string; name: string; dm: boolean; people: string[]; messages: MovedMessage[] };
export type MoveIndex = { id: string; from: string; at: number; talks: MovedTalk[] };

export type MoveProgress = { step: 'rooms' | 'files'; done: number; total: number };
export type MoveOptions = { includeFiles: boolean; onProgress?: (progress: MoveProgress) => void; signal?: AbortSignal };
export type MoveResult = {
  blob: Blob;
  fileName: string;
  counts: { talks: number; messages: number; files: number; filesFailed: number; undecryptable: number };
};

const PAGE_SIZE = 100;

/** A room's whole history, oldest first, decrypted where this session has the keys. */
async function readRoom(mx: MatrixClient, room: Room, signal?: AbortSignal): Promise<MatrixEvent[]> {
  const raw: Partial<IEvent>[] = [];
  let from: string | undefined;
  for (;;) {
    signal?.throwIfAborted();
    const page = await mx.http.authedRequest<{ chunk?: Partial<IEvent>[]; end?: string }>(
      Method.Get,
      `/rooms/${encodeURIComponent(room.roomId)}/messages`,
      { dir: 'b', limit: String(PAGE_SIZE), ...(from && { from }) }
    );
    const chunk = page.chunk ?? [];
    raw.push(...chunk);
    // A page can be empty before the start is reached: only a missing or repeated token ends it.
    if (!page.end || page.end === from) break;
    from = page.end;
  }
  const events = raw.reverse().map((event) => new MatrixEvent({ ...event, room_id: room.roomId }));
  for (const event of events) {
    signal?.throwIfAborted();
    if (event.isEncrypted()) await mx.decryptEventIfNeeded(event).catch(() => undefined);
  }
  return events;
}

type Content = Record<string, unknown>;
const object = (value: unknown): Content => (value && typeof value === 'object' && !Array.isArray(value) ? (value as Content) : {});
const string = (value: unknown): string => (typeof value === 'string' ? value : '');

/** Matrix repeats the message a reply answers above the reply's own text. */
function withoutFallback(body: string): string {
  if (!body.startsWith('> <') && !body.startsWith('> * <')) return body;
  const lines = body.split('\n');
  const start = lines.findIndex((line) => !line.startsWith('>'));
  return start < 0 ? body : lines.slice(start).join('\n').replace(/^\n/, '');
}

const FILES = new Set(['m.image', 'm.video', 'm.audio', 'm.file']);

/** What a message says, or undefined for an event that isn't one. */
export function sayingOf(type: string, content: Content): { text: string; file: boolean } | undefined {
  if (type === EventType.Sticker) return { text: '', file: true };
  if (type === 'm.poll.start' || type === 'org.matrix.msc3381.poll.start') {
    const poll = object(content['m.poll'] ?? content['org.matrix.msc3381.poll.start']);
    const words = (value: unknown): string => {
      const it = object(value);
      const text = it['m.text'] ?? it['org.matrix.msc1767.text'] ?? it.body;
      return Array.isArray(text) ? string(object(text[0]).body) : string(text);
    };
    const answers = Array.isArray(poll.answers) ? poll.answers.map(words).filter(Boolean) : [];
    return { text: [words(poll.question), ...answers.map((answer) => `- ${answer}`)].join('\n'), file: false };
  }
  if (type !== EventType.RoomMessage) return undefined;
  const body = withoutFallback(string(content.body));
  if (!FILES.has(string(content.msgtype))) return { text: content.msgtype === 'm.emote' ? `*${body}*` : body, file: false };
  // With a file name of its own, the body is what was written with the file.
  const name = string(content.filename);
  return { text: name && name !== body ? body : '', file: true };
}

type Said = MovedMessage & { ref?: MediaRef };

/** A room's events as the messages someone reads there: edits applied, deleted ones gone. */
export function messagesOf(events: MatrixEvent[], me: string, nameOf: (userId: string) => string, onlyEncrypted = false): { said: Said[]; undecryptable: number } {
  const said = new Map<string, Said & { sender: string }>();
  let undecryptable = 0;
  for (const event of events) {
    if (isRedacted(event) || (onlyEncrypted && !event.isEncrypted())) continue;
    if (event.isDecryptionFailure()) {
      undecryptable += 1;
      continue;
    }
    const content = event.getContent<Content>();
    const relation = object(content['m.relates_to']);
    const sender = event.getSender() ?? '';
    if (relation.rel_type === 'm.replace') {
      const before = said.get(string(relation.event_id));
      const now = sayingOf(event.getType(), object(content['m.new_content']));
      // Only its author changes a message.
      if (before?.sender === sender && now) before.text = now.text;
      continue;
    }
    const saying = sayingOf(event.getType(), content);
    if (!saying) continue;
    const answered = said.get(string(object(relation['m.in_reply_to']).event_id));
    const quote = answered && !relation.is_falling_back ? `> ${answered.by}: ${(answered.text || (answered.ref?.name ?? '')).split('\n').find((line) => line && !line.startsWith('>'))?.slice(0, 120) ?? ''}\n` : '';
    const ref = saying.file ? collectMedia({ ...content, info: { mimetype: object(content.info).mimetype } })[0] : undefined;
    if (!saying.text && !ref) continue;
    said.set(event.getId() ?? `${said.size}`, {
      at: event.getTs(),
      by: nameOf(sender),
      ...(sender === me && { me: true as const }),
      text: quote + saying.text,
      sender,
      ...(ref && { ref: { ...ref, name: string(content.filename) || ref.name } }),
    });
  }
  return { said: [...said.values()].map(({ sender: _, ...message }) => message), undecryptable };
}

/** Puts the file together. */
export function packMove(index: MoveIndex, files: Blob[]): Blob {
  const words = new TextEncoder().encode(JSON.stringify(index));
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, words.length);
  return new Blob([MAGIC, length, words, ...files], { type: 'application/octet-stream' });
}

export async function buildMove(mx: MatrixClient, { includeFiles, onProgress, signal }: MoveOptions): Promise<MoveResult> {
  const me = mx.getUserId();
  if (!me) throw new Error('Not signed in');
  const direct = directRoomIds(mx);
  const rooms = mx.getRooms().filter((room) => room.getMyMembership() === 'join' && !room.isSpaceRoom() && !readFeedMarker(room) && (direct.has(room.roomId) || room.hasEncryptionStateEvent()));
  const counts = { talks: 0, messages: 0, files: 0, filesFailed: 0, undecryptable: 0 };
  const talks: MovedTalk[] = [];
  const wanted: { ref: MediaRef; message: MovedMessage }[] = [];
  for (const [done, room] of rooms.entries()) {
    onProgress?.({ step: 'rooms', done, total: rooms.length });
    const nameOf = (userId: string) => room.getMember(userId)?.rawDisplayName || userId;
    const spaceId = findParentSpaceId(mx, room.roomId);
    // In a DM the server keeps even what isn't encrypted to itself; a channel's plain messages it brings over.
    const { said, undecryptable } = messagesOf(await readRoom(mx, room, signal), me, nameOf, !direct.has(room.roomId));
    counts.undecryptable += undecryptable;
    if (said.length === 0) continue;
    const messages = said.map(({ ref, ...message }) => {
      if (ref) wanted.push({ ref, message });
      return message;
    });
    const space = spaceId ? mx.getRoom(spaceId)?.name : undefined;
    const people = room.getMembers().filter((member) => member.userId !== me && ['join', 'invite', 'leave'].includes(member.membership ?? '')).map((member) => member.rawDisplayName || member.userId);
    talks.push({ room: room.roomId, name: space ? `${space}: ${room.name}` : room.name || room.roomId, dm: direct.has(room.roomId), people: people.slice(0, 100), messages });
    counts.messages += messages.length;
  }
  counts.talks = talks.length;

  const files: Blob[] = [];
  let from = 0;
  for (const [done, { ref, message }] of wanted.entries()) {
    signal?.throwIfAborted();
    onProgress?.({ step: 'files', done, total: wanted.length });
    const name = ref.name || 'file';
    try {
      if (!includeFiles) throw new Error('Left out');
      const bytes = await fetchMediaBytes(mx, ref);
      if (bytes.length === 0) throw new Error('Empty');
      message.files = [{ name, type: ref.mimetype ?? '', from, size: bytes.length }];
      // A Blob each: the browser may keep them on disk, where all of them together don't fit in memory.
      files.push(new Blob([bytes as BlobPart]));
      from += bytes.length;
      counts.files += 1;
    } catch (err) {
      if (signal?.aborted) throw err;
      message.lost = [name];
      if (includeFiles) counts.filesFailed += 1;
    }
  }
  const index: MoveIndex = { id: crypto.randomUUID(), from: me.slice(me.indexOf(':') + 1), at: Date.now(), talks };
  return { blob: packMove(index, files), fileName: `purrlor-messages-${me.slice(1, me.indexOf(':'))}-${new Date().toISOString().slice(0, 10)}.purrlor`, counts };
}
