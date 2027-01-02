import { EventType, Method, MatrixEvent, type IEvent, type MatrixClient, type Room } from 'matrix-js-sdk';
import { fetchSpaceChildren } from './autoJoin';
import { isBackgroundRoom } from './backgroundRooms';
import { readChannelType } from './channelType';
import { collectMedia, fetchMediaBytes, type MediaRef } from './dataExport';
import { readFeedMarker } from './feed';
import { isRedacted } from './ownEvents';
import { isPollEndEvent, isPollResponseEvent, parsePollEnd, parsePollResponse, parsePollStart } from './polls';
import { tallyPoll, type PollDefinition, type PollResponseInput } from './pollTally';
import { REACTION_SHORTCODE_FIELD } from './reactions';
import { findParentSpaceId } from './spaceChildren';
import { listSpacelessRooms } from './spacelessRooms';

/**
 * "Move my messages" (Account Settings → Your data): what this account can read and the new server
 * doesn't bring over itself (docs/importing.md), in one file for the new Purrlor. That is every
 * conversation in no Space, and what is encrypted, which only a browser with the keys can read.
 *
 * The file is MAGIC, the length of the index (4 bytes, big-endian), the index (MoveIndex as JSON,
 * UTF-8) and then the files, one after the other; MovedFile.from counts from the first of those.
 * The new app reads it in `crates/app/web/page.js` (`bring`).
 */

export const MAGIC = 'purrlor messages 1\n';

export type MovedFile = { name: string; type: string; from: number; size: number };
export type MovedMessage = { at: number; by: string; me?: true; text: string; files?: MovedFile[]; lost?: string[]; /** What people reacted with, and who. */ reacted?: [what: string, by: string[]][] };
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

type MovingRoom = { room: Room; /** One of the conversations under Direct Messages. */ dm: boolean; /** The server brings the rest. */ onlyEncrypted: boolean };

const isLink = (event: MatrixEvent | null | undefined): boolean => {
  const via = event?.getContent<{ via?: unknown }>().via;
  return Array.isArray(via) && via.length > 0;
};

/**
 * The rooms to read, and how much of each. The importer (crates/server/src/import) reads the channels
 * of the Spaces that someone of this server made, as far as they aren't encrypted. Everything else
 * is only brought from here, so what can't be told is read in full: twice is better than not at all.
 */
export async function roomsToMove(mx: MatrixClient): Promise<MovingRoom[]> {
  const me = mx.getUserId() ?? '';
  const home = me.slice(me.indexOf(':') + 1);
  const joined = mx.getRooms().filter((room) => room.getMyMembership() === 'join');
  const spaces = joined.filter((room) => room.isSpaceRoom());
  const ours = spaces.filter((space) => space.currentState.getStateEvents(EventType.RoomCreate, '')?.getSender()?.endsWith(`:${home}`));
  const asked = new Map<string, Promise<Set<string>>>();
  const channelsOf = (spaceId: string) => {
    const known = asked.get(spaceId) ?? fetchSpaceChildren(mx, spaceId).then((all) => new Set(all.map((entry) => entry.room_id)), () => new Set<string>());
    asked.set(spaceId, known);
    return known;
  };
  const isBrought = async ({ roomId, currentState }: Room): Promise<boolean> => {
    if (ours.some((space) => isLink(space.currentState.getStateEvents(EventType.SpaceChild, roomId)))) return true;
    // The room goes on naming a Space it was taken out of, so that alone says nothing. A Space this account
    // isn't in may still say what is in it; whose it is, only an ID with a server in it says.
    for (const parent of currentState.getStateEvents(EventType.SpaceParent) as MatrixEvent[]) {
      const spaceId = parent.getStateKey() ?? '';
      if (!spaceId.endsWith(`:${home}`) || spaces.some((space) => space.roomId === spaceId)) continue;
      if ((await channelsOf(spaceId)).has(roomId)) return true;
    }
    return false;
  };
  const conversations = new Set(listSpacelessRooms(mx));
  const moving: MovingRoom[] = [];
  for (const room of joined) {
    if (room.isSpaceRoom() || readFeedMarker(room) || readChannelType(room) === 'feed' || isBackgroundRoom(room)) continue;
    const brought = await isBrought(room);
    if (!brought || room.hasEncryptionStateEvent()) moving.push({ room, dm: !brought && conversations.has(room), onlyEncrypted: brought });
  }
  return moving;
}

/** Who is or was in a room besides `me`, and what they're called. The server doesn't list those who left; what they did in it still says. */
export function peopleOf(room: Room, events: MatrixEvent[], me: string): { nameOf: (userId: string) => string; people: string[] } {
  const was = new Map<string, string>();
  for (const event of events) {
    const { membership, displayname } = event.getType() === EventType.RoomMember ? event.getContent<Content>() : {};
    if (membership === 'join') was.set(event.getStateKey() ?? '', string(displayname));
  }
  const nameOf = (userId: string) => {
    const name = room.getMember(userId)?.rawDisplayName;
    return (name !== userId && name) || was.get(userId) || userId;
  };
  const here = room.getMembers().filter((member) => ['join', 'invite', 'leave'].includes(member.membership ?? '')).map((member) => member.userId);
  const ids = new Set([...here, ...[...was.keys()].filter((userId) => room.getMember(userId)?.membership !== 'ban')]);
  ids.delete(me);
  return { nameOf, people: [...ids].slice(0, 100).map(nameOf) };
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
  const polls = new Map<string, { definition: PollDefinition; responses: PollResponseInput[]; endTs?: number }>();
  let undecryptable = 0;
  for (const event of events) {
    // Reactions are never encrypted, also where what they are about is.
    if (event.getType() === EventType.Reaction && !isRedacted(event)) {
      const content = event.getContent<Content>();
      const { event_id: about, key } = object(content['m.relates_to']);
      const before = said.get(string(about));
      const shortcode = string(content[REACTION_SHORTCODE_FIELD]).replace(/^:|:$/g, '');
      const what = string(key).startsWith('mxc://') ? `:${shortcode || 'emote'}:` : string(key);
      const by = nameOf(event.getSender() ?? '');
      if (!before || !what) continue;
      const all = (before.reacted ??= []);
      const same = all.find(([other]) => other === what);
      if (!same) all.push([what, [by]]);
      else if (!same[1].includes(by)) same[1].push(by);
      continue;
    }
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
    if (isPollResponseEvent(event)) {
      const vote = parsePollResponse(event);
      if (vote) polls.get(vote.pollEventId)?.responses.push({ senderId: sender, ts: event.getTs(), answerIds: vote.answerIds });
      continue;
    }
    if (isPollEndEvent(event)) {
      const end = parsePollEnd(event)?.pollEventId ?? '';
      const poll = polls.get(end);
      // Anyone can send this. Who asked may end it; whether someone else was a moderator then isn't known any more.
      if (poll && said.get(end)?.sender === sender) poll.endTs ??= event.getTs();
      continue;
    }
    const saying = sayingOf(event.getType(), content);
    if (!saying) continue;
    // In a thread, what answers nothing in particular says what the thread is about.
    const answered = said.get(string(relation.is_falling_back || !relation['m.in_reply_to'] ? relation.rel_type === 'm.thread' && relation.event_id : object(relation['m.in_reply_to']).event_id));
    const quote = answered ? `> ${answered.by}: ${(answered.text || (answered.ref?.name ?? '')).split('\n').find((line) => line && !line.startsWith('>'))?.slice(0, 120) ?? ''}\n` : '';
    const ref = saying.file ? collectMedia({ ...content, info: { mimetype: object(content.info).mimetype } })[0] : undefined;
    if (!saying.text && !ref) continue;
    const definition = parsePollStart(event);
    if (definition) polls.set(event.getId() ?? '', { definition, responses: [] });
    said.set(event.getId() ?? `${said.size}`, {
      at: event.getTs(),
      by: nameOf(sender),
      ...(sender === me && { me: true as const }),
      text: quote + saying.text,
      sender,
      ...(ref && { ref: { ...ref, name: string(content.filename) || ref.name } }),
    });
  }
  for (const [id, poll] of polls) {
    const { counts, totalVotes } = tallyPoll(poll);
    const asked = said.get(id);
    if (asked && totalVotes > 0) asked.text = [poll.definition.question, ...poll.definition.answers.map((answer) => `- ${answer.text} (${counts[answer.id]})`)].join('\n');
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
  const rooms = await roomsToMove(mx);
  const counts = { talks: 0, messages: 0, files: 0, filesFailed: 0, undecryptable: 0 };
  const talks: MovedTalk[] = [];
  const wanted: { ref: MediaRef; message: MovedMessage }[] = [];
  for (const [done, { room, dm, onlyEncrypted }] of rooms.entries()) {
    onProgress?.({ step: 'rooms', done, total: rooms.length });
    // Most members aren't known until they're asked for. Without them it has IDs for names, which is no reason to stop.
    await room.loadMembersIfNeeded().catch(() => false);
    const spaceId = findParentSpaceId(mx, room.roomId);
    const events = await readRoom(mx, room, signal);
    const { nameOf, people } = peopleOf(room, events, me);
    const { said, undecryptable } = messagesOf(events, me, nameOf, onlyEncrypted);
    counts.undecryptable += undecryptable;
    if (said.length === 0) continue;
    const messages = said.map(({ ref, ...message }) => {
      if (ref) wanted.push({ ref, message });
      return message;
    });
    const space = spaceId ? mx.getRoom(spaceId)?.name : undefined;
    talks.push({ room: room.roomId, name: space ? `${space}: ${room.name}` : room.name || room.roomId, dm, people, messages });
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
