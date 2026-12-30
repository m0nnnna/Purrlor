// Three real servers that find each other through a relay, as their admins do it: on the command line, with the
// servers running. No browser.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server      (in crates/)
//   node crates/dev/relays.mjs         (needs apps/web's npm ci, as server.mjs does)
//
// About half a minute.
import assert from 'node:assert/strict';
import { freePort, start } from './server.mjs';

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const eventually = async (look, what) => {
  for (let tries = 0; tries < 200; tries++) {
    if (await look()) return;
    await wait(100);
  }
  assert.fail(what);
};
const began = performance.now();
const step = (what) => console.log(`${((performance.now() - began) / 1000).toFixed(1)} s  ${what}`);

// A relay looks servers up by their names, so each has its address as its name.
const servers = await Promise.all(['hub', 'purr', 'meow'].map(async (what) => {
  const PORT = await freePort();
  return Object.assign(await start(what, { PORT, PURRLOR_DOMAIN: `localhost:${PORT}` }), { name: `localhost:${PORT}` });
}));
const [hub, purr, meow] = servers;
const relay = (server, ...args) => server.run('relay', ...args).toString();
/** It asks its relays now, and not in five minutes. */
const hurry = (server) => server.sql('update relays set next_at = now()');
const heard = (server, other) => server.sql(`select count(*) from peers where domain = '${other.name}' and heard_at is not null and not removed`) === '1';
const met = (one, other) => eventually(() => heard(one, other) && heard(other, one), `${one.name} and ${other.name} meet`);

try {
  assert.match(relay(purr), /^Nobody has chosen a relay/);
  assert.match(relay(purr, 'add', hub.name), /But for now: .* isn't a relay/);
  assert.match(relay(hub, 'on'), new RegExp(`relay add ${hub.name}`));
  hurry(purr);
  await met(hub, purr);
  assert.doesNotMatch(relay(meow, 'add', hub.name), /But for now/);
  await met(hub, meow);
  hurry(purr);
  await met(purr, meow);
  assert.match(relay(purr), new RegExp(`^uses ${hub.name}: answered 0 minutes ago\\n`));
  assert.match(relay(hub), new RegExp(`${meow.name} +listed`));
  assert.match(purr.run('peers').toString(), new RegExp(`through the relay ${hub.name}`));
  step('three servers know each other, and nobody approved anyone');

  await meow.down();
  await meow.up();
  await purr.down();
  await purr.up();
  await met(purr, meow);
  // The relay may be gone: that ends nothing.
  await hub.down('SIGKILL');
  hurry(purr);
  await eventually(() => /doesn't answer/.test(relay(purr)), 'it says that the relay is away');
  assert(heard(purr, meow));
  await hub.up();
  hurry(purr);
  await eventually(() => !/doesn't answer/.test(relay(purr)), 'and that it is back');
  step('restarts, and a relay that was away');

  assert.match(purr.run('peers', 'remove', meow.name).toString(), /no relay brings it back/);
  const gone = (server, other) => server.sql(`select count(*) from peers where domain = '${other.name}'`) === '0';
  await eventually(() => gone(purr, meow), 'it is removed');
  hurry(purr);
  await eventually(() => purr.sql('select count(*) from relays where next_at <= now()') === '0', 'the relay is asked');
  await wait(1000);
  assert(gone(purr, meow), 'and stays so');
  relay(hub, 'ban', meow.name);
  await eventually(() => gone(hub, meow), 'the relay parts with whom it bans');
  hurry(meow);
  await eventually(() => /banned there/.test(relay(meow)), 'who is banned is told');
  assert.throws(() => relay(hub, 'let', purr.name), 'it is in already');
  relay(meow, 'none');
  await eventually(() => meow.sql('select count(*) from relays') === '0', 'no relay');
  assert.match(relay(meow), /^This server uses no relay\./);
  step('what an admin decided counts, and a ban');
} finally {
  await Promise.all(servers.map((server) => server.drop()));
}
