// People of real servers without a browser: the API and the live connection, as an app uses them.
import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';

export const wait = (ms) => new Promise((done) => setTimeout(done, ms));
export const eventually = async (look, what, seconds = 30) => {
  let last;
  for (const until = Date.now() + seconds * 1000; Date.now() < until; await wait(100)) {
    try {
      const found = await look();
      if (found) return found;
    } catch (error) {
      last = error;
    }
  }
  assert.fail(`${typeof what === 'function' ? what() : what}${last ? `: ${last.message}` : ''}`);
};

/** The part of CBOR that frames are made of. */
export function encode(value) {
  const head = (major, n) => {
    if (n < 24) return Buffer.from([(major << 5) | n]);
    const size = n < 0x100 ? 1 : n < 0x10000 ? 2 : n < 0x100000000 ? 4 : 8;
    const out = Buffer.alloc(1 + size);
    out[0] = (major << 5) | (24 + Math.log2(size));
    if (size === 8) out.writeBigUInt64BE(BigInt(n), 1);
    else out.writeUIntBE(n, 1, size);
    return out;
  };
  if (value === null) return Buffer.from([0xf6]);
  if (typeof value === 'boolean') return Buffer.from([value ? 0xf5 : 0xf4]);
  if (typeof value === 'number') return value < 0 ? head(1, -1 - value) : head(0, value);
  if (typeof value === 'string') return Buffer.concat([head(3, Buffer.byteLength(value)), Buffer.from(value)]);
  if (Buffer.isBuffer(value)) return Buffer.concat([head(2, value.length), value]);
  if (Array.isArray(value)) return Buffer.concat([head(4, value.length), ...value.map(encode)]);
  const entries = Object.entries(value).filter(([, one]) => one !== undefined);
  return Buffer.concat([head(5, entries.length), ...entries.flatMap(([key, one]) => [encode(key), encode(one)])]);
}

export function decode(bytes) {
  let at = 0;
  const take = (count) => bytes.subarray(at, (at += count));
  const one = () => {
    const first = bytes[at++];
    const [major, low] = [first >> 5, first & 31];
    if (major === 7) {
      if (low === 20 || low === 21) return low === 21;
      if (low === 22 || low === 23) return null;
      if (low === 26) return take(4).readFloatBE();
      if (low === 27) return take(8).readDoubleBE();
      assert.fail(`CBOR ${first}`);
    }
    // Maps and lists of no set length, up to the byte that ends them.
    if (low === 31 && (major === 4 || major === 5)) {
      const all = [];
      while (bytes[at] !== 0xff) all.push(major === 4 ? one() : [one(), one()]);
      at++;
      return major === 4 ? all : Object.fromEntries(all);
    }
    assert(low < 28, `CBOR that isn't read here: ${first}`);
    const n = low < 24 ? low : low === 27 ? Number(take(8).readBigUInt64BE()) : take(1 << (low - 24)).readUIntBE(0, 1 << (low - 24));
    if (major === 0) return n;
    if (major === 1) return -1 - n;
    if (major === 2) return take(n);
    if (major === 3) return take(n).toString();
    if (major === 4) return Array.from({ length: n }, one);
    if (major === 5) return Object.fromEntries(Array.from({ length: n }, () => [one(), one()]));
    return one();
  };
  return one();
}

/** A version 7 UUID, as apps make them. */
export function id() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  return bytes.toString('hex').replace(/^(.{8})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4-');
}

/** What may pass, so the app tries again. */
const PASSING = ['home_offline', 'slow_down', 'lost'];

export async function person(server, name) {
  const answer = await fetch(`${server.origin}/api/v1/auth/sign-up`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name, password: 'correct horse battery', app: 'test' }) });
  assert(answer.ok, `signing up ${name}: ${answer.status}`);
  const token = (await answer.json()).session;
  let socket, session, next = 0;
  const waiting = new Map();
  const connect = async () => {
    if (socket?.readyState === WebSocket.OPEN) return true;
    const made = new WebSocket(`${server.origin.replace('http', 'ws')}/api/v1/live`);
    made.binaryType = 'arraybuffer';
    const welcomed = new Promise((done) => {
      made.onopen = () => made.send(encode({ t: 'hello', protocol: 1, app: 'test', token, logs: {} }));
      made.onmessage = (message) => {
        const frame = decode(Buffer.from(message.data));
        if (frame.t === 'welcome') {
          session = frame.session;
          done(true);
        }
        waiting.get(frame.id)?.(frame);
      };
      made.onclose = () => {
        done(false);
        if (socket === made) [...waiting.values()].forEach((answer) => answer({ t: 'error', code: 'lost' }));
      };
    });
    socket = made;
    return welcomed;
  };
  const request = async (frame) => {
    if (!(await connect())) return { t: 'error', code: 'lost' };
    const mine = ++next;
    let timer;
    const answer = await new Promise((done) => {
      waiting.set(mine, done);
      timer = setTimeout(() => done({ t: 'error', code: 'no answer in 30 s' }), 30_000);
      socket.send(encode({ ...frame, id: mine }));
    });
    clearTimeout(timer);
    waiting.delete(mine);
    return answer;
  };
  const me = {
    name,
    id: server.sql(`select id from accounts where name = '${name}'`),
    get session() {
      return session;
    },
    /** Does something once. */
    act: (action, data) => request({ t: 'do', action, data }),
    /** Does something until it is done, as an app does. */
    async do(action, data) {
      for (let tries = 0; tries < 600; tries++) {
        const answer = await me.act(action, data);
        if (answer.t === 'done') return answer;
        assert(PASSING.includes(answer.code), `${name}, ${action}: ${answer.code}`);
        await wait(100);
      }
      assert.fail(`${name}, ${action}: still can't be done`);
    },
    async get(get, data) {
      const answer = await request({ t: 'get', get, data });
      assert.equal(answer.t, 'got', `${name}, ${get}: ${answer.code}`);
      return answer;
    },
    close: () => socket?.close(),
    connect,
  };
  assert(await connect(), `${name} connects`);
  return me;
}

/** Each admin asks who the other is and approves. Both have to have heard of each other after. */
export async function approve(one, other) {
  for (const [server, next] of [[one, other], [other, one]]) {
    const said = server.run('peers', 'add', next.origin).toString();
    const print = said.match(/^ {4}([0-9a-f]{4}(?: [0-9a-f]{4}){7})$/m)?.[1];
    assert(print, said);
    assert(server.run('peers', 'add', next.origin, ...print.split(' ')).toString().includes('approved'));
  }
  await eventually(() => [one, other].every((server) => server.sql('select count(*) from peers where heard_at is not null') === '1'), 'they meet');
}

/** A Space or DM as a server has it, in what both have to agree on. */
export function space(server, id) {
  return server.sql(`select 'space', name, description, owner::text, public::text from spaces where id = '${id}'
    union all (select 'member', account::text, null, null, null from members where space = '${id}' order by 2)
    union all (select 'role', name, can::text, null, null from roles where space = '${id}' order by 2)
    union all (select 'channel', name, topic, id::text, null from channels where space = '${id}' order by 4)
    union all (select 'message ' || m.n, m.text, m.by, m.changed::text || ' ' || coalesce(encode(sha256(m.secret), 'hex'), ''), m.edited::text from messages m join channels c on c.id = m.channel where c.space = '${id}' and not m.deleted order by m.n)
    union all select 'log', last::text, null, null, null from logs where id = 's/${id}'`);
}

/** Waits until both have it the same, and gives it. */
export async function inStep(one, other, id, what) {
  let both;
  await eventually(() => {
    both = [space(one, id), space(other, id)];
    return both[0] === both[1] && both[0].includes('member');
  }, () => `${what}: not in step\n--- one\n${both?.[0]}\n--- other\n${both?.[1]}`);
  return both[0];
}
