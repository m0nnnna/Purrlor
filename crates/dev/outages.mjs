// Two real servers that know each other, each killed outright in the middle of traffic, several times. Both come back
// and are in step, with everything that anyone was told was done, once.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/outages.mjs      (both in crates/)
//
// About half a minute.
import assert from 'node:assert/strict';
import { approve, eventually, id, inStep, person, wait } from './client.mjs';
import { start } from './server.mjs';

const began = performance.now();
const step = (what) => console.log(`${((performance.now() - began) / 1000).toFixed(1)} s  ${what}`);
const domains = ['purr.test', 'meow.test'];
const servers = await Promise.all(domains.map((domain) => start(domain.split('.')[0], { PURRLOR_DOMAIN: domain })));
const [purr, meow] = servers;
try {
  await approve(purr, meow);
  const people = [await person(purr, 'mochi'), await person(meow, 'luna'), await person(purr, 'tofu'), await person(meow, 'pepper')];
  const [mochi, luna] = people;
  const spaces = [];
  for (const [owner, home] of [[mochi, 0], [luna, 1]]) {
    const [space, channel] = [id(), id()];
    await owner.do('space.create', { space, name: `${owner.name}'s` });
    await owner.do('channel.create', { space, channel, name: 'general', kind: 'text', rules: [] });
    await owner.do('space.change', { space, public: true });
    for (const who of people.filter((one) => one !== owner)) await who.do('space.join', { space, server: people.indexOf(who) % 2 === home ? undefined : domains[home] });
    spaces.push({ space, channel });
  }
  step('two Spaces, everyone in both');

  // Everyone writes, without pause, and remembers what they were told.
  const done = [];
  let writing = true, retried = 0;
  const writers = people.map(async (who) => {
    for (let count = 0; writing; count++) {
      const { space, channel } = spaces[count % 2];
      const [message, text] = [id(), `${who.name} ${count}`];
      for (let tries = 0; ; tries++) {
        const answer = await who.act('message.send', { space, channel, message, text });
        if (answer.t === 'done') break;
        assert(['home_offline', 'slow_down', 'lost'].includes(answer.code) && tries < 600, `${text}: ${answer.code}`);
        retried++;
        await wait(50);
      }
      done.push(message);
      await wait(20);
    }
  });
  let failed;
  const watched = Promise.all(writers).catch((error) => (failed = error));

  for (const [round, down] of [0, 1, 0, 1, 0, 1].entries()) {
    await wait(700 + Math.random() * 800);
    await servers[down].down('SIGKILL');
    await wait(Math.random() * 1000);
    await servers[down].up();
    // Now and then both at once.
    if (round === 3) {
      await Promise.all(servers.map((server) => server.down('SIGKILL')));
      await Promise.all(servers.map((server) => server.up()));
    }
    if (failed) throw failed;
  }
  await wait(1000);
  writing = false;
  await watched;
  if (failed) throw failed;
  step(`${done.length} messages written through seven kills, ${retried} tries again`);
  assert(done.length > 50 && retried > 0, 'there was traffic, and it was hit');

  for (const { space } of spaces) await inStep(purr, meow, space, space);
  const stored = (server) => server.sql('select id from messages').split('\n');
  for (const server of servers) assert.deepEqual(stored(server).sort(), [...done].sort(), 'everything once, and nothing else');
  for (const server of servers) {
    assert.equal(server.sql("select count(*) from (select id from logs where id like 's/%') l where (select count(*) from events e where e.log = l.id) <> (select count(distinct n) from events e where e.log = l.id)"), '0');
  }
  await eventually(() => servers.every((server) => server.sql('select count(*) from outbox') === '0'), 'nothing waits');
  step('both are in step');
  people.forEach((who) => who.close());
  console.log('passed');
} finally {
  await Promise.all(servers.map((server) => server.drop()));
}
