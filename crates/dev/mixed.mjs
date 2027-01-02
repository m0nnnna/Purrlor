// The server of an older commit and the one built here, as two servers that know each other: both ways round, and
// then the older one upgraded where it stands while the other goes on.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server           (in crates/)
//   node crates/dev/mixed.mjs [git ref]
//
// The ref is the first commit with federation unless another is given. It is built once, in crates/target/mixed,
// which takes minutes; after that this takes under a minute.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, renameSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import { approve, eventually, id, inStep, person } from './client.mjs';
import { start } from './server.mjs';

const root = join(import.meta.dirname, '../..');
const built = join(root, 'crates/target/debug/purrlor-server');

/** The server of that commit, built if it hasn't been. */
function older(ref) {
  const commit = execFileSync('git', ['-C', root, 'rev-parse', '--verify', `${ref}^{commit}`], { encoding: 'utf8' }).trim().slice(0, 12);
  const folder = join(root, 'crates/target/mixed', commit);
  const program = join(folder, 'purrlor-server');
  if (!existsSync(program)) {
    console.log(`building the server of ${commit}, which takes a while`);
    const source = join(folder, 'source');
    rmSync(source, { recursive: true, force: true });
    mkdirSync(source, { recursive: true });
    execFileSync('tar', ['-x', '-C', source], { input: execFileSync('git', ['-C', root, 'archive', commit, 'crates'], { maxBuffer: 1 << 28 }) });
    execFileSync('cargo', ['build', '-p', 'purrlor-server'], { cwd: join(source, 'crates'), env: { ...process.env, CARGO_TARGET_DIR: join(folder, 'target') }, stdio: 'inherit' });
    renameSync(join(folder, 'target/debug/purrlor-server'), program);
  }
  return { commit, program };
}

const began = performance.now();
const step = (what) => console.log(`${((performance.now() - began) / 1000).toFixed(1)} s  ${what}`);
const old = older(process.argv[2] ?? 'f0f362e');

/** Everything a server holds that an upgrade must keep. */
const holds = (server) => [
  'accounts(id, name, server)', 'peers(domain, origin)', 'spaces(id, name, owner, home)', 'members(space, account)', 'joins(space, account)', 'channels(id, name)',
  'messages(id, n, changed, by, text, edited, deleted, secret)', 'posts(id, account, home, text, likes, comments)', 'comments(id, text)', 'post_likes(post, account)',
  'follows(account, person)', 'account_keys(account, identity)', 'devices(session, account)',
].map((table) => {
  const [name, columns] = table.slice(0, -1).split('(');
  return `${name}\n${server.sql(`select ${columns} from ${name} order by ${columns}`)}`;
}).join('\n');

/** The copies of public posts say what the posts say. */
const posts = (home, there, domain, count) => eventually(() => {
  const [is, has] = [home.sql("select id, text, likes, comments from posts where home is null and audience = 'public' order by id"), there.sql(`select id, text, likes, comments from posts where home = '${domain}' order by id`)];
  return is === has && is.split('\n').length === count;
}, `the posts of ${domain}`);

async function run(olderSide) {
  const domains = ['purr.test', 'meow.test'];
  const servers = await Promise.all(domains.map((domain, side) => start(domain.split('.')[0], { PURRLOR_DOMAIN: domain }, 'debug', side === olderSide ? old.program : built)));
  const [purr, meow] = servers;
  try {
    await approve(purr, meow);
    const mochi = await person(purr, 'mochi');
    const luna = await person(meow, 'luna');
    step(`${domains[olderSide]} is ${old.commit}, and they know each other`);

    // A Space on each, and each joins the other's.
    const spaces = [];
    for (const [owner, other, home] of [[mochi, luna, 0], [luna, mochi, 1]]) {
      const [space, channel] = [id(), id()];
      await owner.do('space.create', { space, name: `${owner.name}'s` });
      await owner.do('channel.create', { space, channel, name: 'general', kind: 'text', rules: [] });
      await owner.do('space.change', { space, public: true });
      await other.do('space.join', { space, server: domains[home] });
      spaces.push({ space, channel, owner, other, home });
    }
    const say = async (who, { space, channel }, text) => {
      const message = id();
      await who.do('message.send', { space, channel, message, text });
      return message;
    };
    const together = () => Promise.all(spaces.map(({ space }) => inStep(purr, meow, space, space)));
    for (const one of spaces) {
      const first = await say(one.owner, one, 'welcome');
      const second = await say(one.other, one, 'hello from next door');
      await one.other.do('message.edit', { space: one.space, channel: one.channel, message: second, text: 'hello from over there' });
      await one.owner.do('message.delete', { space: one.space, channel: one.channel, message: first });
      await say(one.other, one, `@${one.owner.name}:${domains[one.home]} look`);
    }
    await together();
    step('Spaces and chat, both ways');

    // Following, and posts with what others do to them.
    const post = async (who, text, side) => {
      const made = id();
      await who.do('post.create', { post: made, audience: 'public', text });
      return made;
    };
    await luna.do('follow.person', { account: mochi.id, following: true });
    await mochi.do('follow.person', { account: luna.id, following: true });
    const napping = await post(mochi, 'a nap in the sun');
    await post(luna, 'a box, mine now');
    await eventually(() => meow.sql(`select count(*) from posts where id = '${napping}'`) === '1', 'it comes to a follower');
    await luna.do('post.like', { post: napping, liked: true });
    await luna.do('comment.create', { post: napping, comment: id(), text: 'move over' });
    await posts(purr, meow, 'purr.test', 1);
    await posts(meow, purr, 'meow.test', 1);
    step('posts');

    // An encrypted DM: keys, the frames of one and messages the servers can't read.
    const bytes = (count) => randomBytes(count);
    const keys = [];
    for (const who of [mochi, luna]) {
      await who.connect();
      const own = { account: who.id, identity: bytes(32), archive: bytes(32), signed: bytes(64) };
      const device = { account: who.id, session: who.session, key: bytes(32), identity: own.identity, signed: bytes(64) };
      await who.do('keys.create', { keys: own });
      await who.do('keys.device', { device, packages: [bytes(10)], last: bytes(99) });
      keys.push({ who, own, device });
    }
    const [dm, channel] = [id(), id()];
    await eventually(async () => (await mochi.act('dm.start', { space: dm, channel, people: [luna.id] })).t === 'done', 'a DM');
    const home = await eventually(() => servers.find((server) => server.sql(`select count(*) from spaces where id = '${dm}' and home is null`) === '1'), 'the DM has a home');
    const there = home === purr ? meow : purr;
    await eventually(() => there.sql(`select count(*) from members where space = '${dm}'`) === '2', 'both are in it');
    for (const [{ who, device }, text] of [[keys[0], 'a secret'], [keys[1], 'and one back']]) {
      const secret = { body: Buffer.from(text), seals: keys.map(({ who: one, own }) => ({ account: one.id, to: own.archive, sealed: bytes(80) })), from: device, signed: bytes(64) };
      await who.do('message.send', { space: dm, channel, message: id(), text: '', secret });
    }
    await eventually(() => [purr, meow].every((server) => server.sql(`select count(*) from messages where channel = '${channel}' and secret is not null`) === '2'), 'the DM on both');
    step('a DM');

    // Each in turn is away. What was said can be read, and what is written waits.
    for (const [down, one] of [[1, spaces[0]], [0, spaces[1]]]) {
      await servers[down].down();
      await say(one.owner, one, 'while you were away');
      const [space, channel, message] = [one.space, one.channel, id()];
      await eventually(async () => (await one.owner.act('message.send', { space, channel, message: id(), text: 'still here' })).t === 'done', 'the home goes on');
      await servers[down].up();
      await one.other.do('message.send', { space, channel, message, text: 'back again' });
      await together();
      await servers[one.home].down();
      assert.equal((await one.other.act('message.send', { space, channel, message: id(), text: 'lost?' })).code, 'home_offline');
      const late = one.other.do('message.send', { space, channel, message: id(), text: 'it can wait' });
      await servers[one.home].up();
      await late;
      await together();
    }
    step('outages');

    // The older one is upgraded on its own database, while the other goes on.
    const [upgraded, other] = [servers[olderSide], servers[1 - olderSide]];
    const [away, here] = olderSide === 0 ? [spaces[0], spaces[1]] : [spaces[1], spaces[0]];
    await upgraded.down();
    const before = holds(upgraded);
    await say(here.owner, here, 'said while you were being upgraded');
    upgraded.swap(built);
    await upgraded.up();
    const after = holds(upgraded).split('\n');
    const lost = before.split('\n').filter((row) => !after.includes(row));
    assert.deepEqual(lost, [], 'nothing is lost in an upgrade');
    assert.equal(other.sql('select count(*) from peers where not removed'), '1');
    await say(away.other, away, 'and the upgraded one answers');
    await say(here.other, here, 'in both');
    await together();
    await mochi.do('post.edit', { post: napping, text: 'a longer nap' });
    await luna.do('post.like', { post: napping, liked: false });
    await posts(purr, meow, 'purr.test', 1);
    const { space, channel: room } = away;
    await away.other.do('space.leave', { space });
    await away.other.do('space.join', { space, server: domains[away.home] });
    await say(away.other, { space, channel: room }, 'left and came back');
    await together();
    step(`${domains[olderSide]} upgraded, and nothing lost`);
    [mochi, luna].forEach((who) => who.close());
  } finally {
    await Promise.all(servers.map((server) => server.drop()));
  }
}

await run(0);
await run(1);
console.log('passed');
