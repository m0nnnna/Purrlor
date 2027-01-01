// A look around without an account: a made-up server inside the page. page.js fetches this file only when someone asks for
// it. The app talks to it as to a real one (docs/protocol.md), nothing leaves the browser, and a reload starts it afresh.
window.purrlorTour = (leave) => {
  const HOME = 'tour.purrlor';
  const MINUTE = 60_000;
  const began = Date.now();
  const ago = (minutes) => began - minutes * MINUTE;

  // --- CBOR, as much of it as frames use -------------------------------------------------------------------
  function encode(value) {
    const out = [];
    const head = (major, n) => {
      if (n < 24) out.push((major << 5) | n);
      else if (n < 0x100) out.push((major << 5) | 24, n);
      else if (n < 0x10000) out.push((major << 5) | 25, n >> 8, n & 255);
      else if (n < 0x100000000) out.push((major << 5) | 26, ...[24, 16, 8, 0].map((by) => (n >>> by) & 255));
      else out.push((major << 5) | 27, ...[56n, 48n, 40n, 32n, 24n, 16n, 8n, 0n].map((by) => Number((BigInt(n) >> by) & 255n)));
    };
    const put = (value) => {
      if (value === null) out.push(0xf6);
      else if (typeof value === 'boolean') out.push(value ? 0xf5 : 0xf4);
      else if (typeof value === 'number') value < 0 ? head(1, -1 - value) : head(0, value);
      else if (typeof value === 'string') {
        const bytes = new TextEncoder().encode(value);
        head(3, bytes.length);
        for (const byte of bytes) out.push(byte);
      } else if (Array.isArray(value)) {
        head(4, value.length);
        value.forEach(put);
      } else {
        const fields = Object.entries(value).filter(([, value]) => value !== undefined);
        head(5, fields.length);
        fields.forEach(([key, value]) => (put(key), put(value)));
      }
    };
    put(value);
    return new Uint8Array(out).buffer;
  }

  function decode(bytes) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    let at = 0;
    const size = (small) => {
      if (small < 24) return small;
      const long = 1 << (small - 24);
      at += long;
      return long === 8 ? Number(view.getBigUint64(at - 8)) : view[`getUint${long * 8}`](at - long);
    };
    const END = {};
    const next = () => {
      const first = bytes[at++];
      const [major, small] = [first >> 5, first & 31];
      if (first === 0xff) return END;
      if (major === 7) {
        if (small === 27) return (at += 8), view.getFloat64(at - 8);
        if (small === 26) return (at += 4), view.getFloat32(at - 4);
        if (small === 25) return (at += 2), 0;
        return small === 21 ? true : small === 20 ? false : null;
      }
      // Without a length, as serde writes what is flattened.
      const many = small === 31 ? Infinity : size(small);
      if (major === 0) return many;
      if (major === 1) return -1 - many;
      if (major === 2 || major === 3) {
        const part = bytes.subarray(at, (at += many));
        return major === 3 ? new TextDecoder().decode(part) : part;
      }
      if (major === 6) return next();
      const all = major === 4 ? [] : {};
      for (let i = 0; i < many; i++) {
        const one = next();
        if (one === END) break;
        if (major === 4) all.push(one);
        else all[one] = next();
      }
      return all;
    };
    return next();
  }

  // --- Who and what there is ---------------------------------------------------------------------------------
  let made = 0;
  /** An ID that sorts by time, like the app's own. */
  const id = (at = Date.now()) => {
    const time = Math.floor(at).toString(16).padStart(12, '0');
    const rest = (++made).toString(16).padStart(12, '0');
    return `${time.slice(0, 8)}-${time.slice(8)}-7000-8000-${rest}`;
  };
  const LONG = ago(60 * 24 * 90);
  const person = (name, display, bio, color) => ({ account: id(LONG), name: `@${name}:${HOME}`, display, bio, color, page: [], following: false });
  const [me, nibbles, pixel, mochi, luna] = [
    person('you', 'You', '', '#9fd8ff'),
    person('nibbles', 'Nibbles', 'I run the Cat Café. Ask me about snacks.', '#ff9f43'),
    person('pixel', 'Pixel', 'High scores and low light.', '#54e0a4'),
    person('mochi', 'Mochi', 'Mostly asleep.', '#c79bff'),
    person('luna', 'Luna', 'Night-time artist. Owls, moths and the odd moon.', '#8b9cff'),
  ];
  const people = [me, nibbles, pixel, mochi, luna];
  nibbles.following = pixel.following = true;
  const named = (name) => people.find((one) => one.name === name || one.name === `@${String(name).replace(/^@/, '').split(':')[0]}:${HOME}`);
  const of = (account) => people.find((one) => one.account === account);
  const face = ({ account, name, display }) => ({ account, name, display });
  // Pictures that come with the web app. The app asks for everything under /media, and this leads out of there.
  const picture = (name, width, height) => ({ media: `../tour/${name}`, name, type: 'image/webp', size: 20_000, width, height });
  const [owls, sill] = [picture('owls.webp', 960, 640), picture('windowsill.webp', 720, 720)];
  const files = { addresses: [owls, sill].map(({ media }) => ({ media, query: '' })), seconds: 86_400 };

  luna.page = [
    { block: 'text', data: { title: 'Hi, I’m Luna', side: 'left', text: 'I draw moths, owls and anything else that’s awake at 3am.\n\nCommissions are open: sketches and full colour.' } },
    { block: 'gallery', data: { title: 'Recent', side: 'right', albums: [{ title: '', about: '', pieces: [{ file: owls, title: 'Two owls and a moon' }, { file: sill, title: 'From the windowsill' }] }] } },
  ];

  const EVERYONE = ['channel.see', 'message.send', 'message.react', 'message.files', 'voice.join', 'voice.speak', 'voice.video', 'voice.screen', 'invite.create', 'post.create'];
  const spaces = new Map();
  /** A Space, with its log. Everyone's role has the Space's own ID. */
  function makeSpace({ name, description = '', owner, at = LONG, members, open = false }) {
    const space = { id: id(at), name, description, owner: owner.account, public: open };
    const there = {
      space, n: 1, channels: [], messages: new Map(), counts: {}, calls: [], events: [],
      roles: [{ id: space.id, name: 'everyone', color: '', position: 0, can: EVERYONE }],
      members: members.map((one) => ({ account: one.account, name: one.name, roles: [], timeout: 0 })),
      posts: { last: 0, seen: 0 },
    };
    spaces.set(space.id, there);
    return there;
  }
  function makeChannel(there, name, { kind = 'text', topic = '', parent } = {}) {
    const channel = { id: id(LONG), name, kind, parent, position: there.channels.length + 1, topic, slowmode: 0, rules: [] };
    there.channels.push(channel);
    there.messages.set(channel.id, []);
    there.counts[channel.id] = { unread: 0, read: 0, last: 0, mentions: 0 };
    return channel;
  }
  function write(there, channel, by, text, at, more = {}) {
    const n = ++there.n;
    const message = { id: more.id ?? id(at), n, changed: n, at, by: by.name, text, marks: {}, ...more };
    const called = [...text.matchAll(/@([a-z0-9_.-]+)/g)].map(([, name]) => named(name)?.name).filter(Boolean);
    if (called.length) message.mentions = { people: [...new Set(called)], roles: [], everyone: false };
    there.messages.get(channel.id).push(message);
    const counts = there.counts[channel.id];
    counts.last = n;
    if (by === me) Object.assign(counts, { read: n, unread: 0, mentions: 0 });
    else {
      counts.unread += 1;
      counts.mentions += called.includes(me.name) ? 1 : 0;
    }
    return message;
  }

  const cafe = makeSpace({ name: 'Cat Café', description: 'Warm laps, cold noses.', owner: me, members: [me, nibbles, pixel, mochi], open: true });
  const keepers = { id: id(LONG), name: 'Café keepers', color: '#ff9f43', position: 1, can: [...EVERYONE, 'message.delete', 'message.pin', 'event.manage', 'news.edit'] };
  cafe.roles.push(keepers);
  cafe.members[1].roles = [keepers.id];
  const words = makeChannel(cafe, 'Text channels', { kind: 'category' });
  const general = makeChannel(cafe, 'general', { topic: 'Markdown, code, spoilers, reactions and mentions: try them all here.', parent: words.id });
  const hello = makeChannel(cafe, 'introductions', { parent: words.id });
  const voices = makeChannel(cafe, 'Voice channels', { kind: 'category' });
  const lounge = makeChannel(cafe, 'Lounge', { kind: 'voice', parent: voices.id });
  makeChannel(cafe, 'AFK', { kind: 'voice', parent: voices.id });
  cafe.calls = [nibbles, mochi].map(({ account, name }) => ({ channel: lounge.id, account, name }));
  write(cafe, hello, nibbles, 'Welcome in! Say who you are and what you’d like to nap on.', ago(60 * 30));
  write(cafe, hello, mochi, 'mochi. a radiator.', ago(60 * 29));
  write(cafe, general, mochi, 'morning all ☀️', ago(190));
  const code = write(cafe, general, pixel, 'the feeder can be driven from a script now:\n```js\nif (bowl.isEmpty()) feeder.dispense({ grams: 40 });\n```', ago(150));
  code.marks = { reactions: [{ what: '🎉', by: [nibbles.name, mochi.name] }], replies: { count: 2, at: ago(141) } };
  write(cafe, general, mochi, 'does it do **seconds**?', ago(145), { thread: code.id });
  write(cafe, general, pixel, 'it does ~~not~~', ago(141), { thread: code.id });
  write(cafe, general, pixel, 'the ending of the film, if anyone wants it: ||the cat was fine all along||', ago(95));
  const night = write(cafe, general, nibbles, 'What are we watching on movie night?', ago(70));
  night.marks = { poll: { options: ['The one with the train', 'The one with the fish', 'A nap instead'], most: 1, votes: [[pixel.name], [nibbles.name], [mochi.name]] } };
  const ping = write(cafe, general, nibbles, '@you could you bring the good blanket? https://en.wikipedia.org/wiki/Blanket', ago(31));
  ping.marks = { reactions: [{ what: '❤️', by: [mochi.name] }], pinned: true };
  write(cafe, general, mochi, 'seconded. it is the only blanket.', ago(28), { reply: ping.id });
  for (const counts of Object.values(cafe.counts)) Object.assign(counts, { unread: 0, mentions: 0, read: counts.last });
  Object.assign(cafe.counts[general.id], { unread: 2, mentions: 1, read: night.n });
  const friday = { id: id(LONG), title: 'Movie night', text: 'Snacks at the counter, blankets on the sofa.', start: began + 2 * 24 * 60 * MINUTE, end: began + 2 * 24 * 60 * MINUTE + 150 * MINUTE, channel: lounge.id, by: nibbles.name, going: 2, interested: 1 };
  cafe.events.push(friday);

  const arcade = makeSpace({ name: 'Pixel Arcade', description: 'High scores and low light.', owner: pixel, members: [pixel, me, nibbles] });
  const gaming = makeChannel(arcade, 'gaming');
  write(arcade, gaming, pixel, 'bracket for saturday is up', ago(60 * 6));
  write(arcade, gaming, nibbles, 'i will be losing in round one as usual', ago(60 * 5));
  const owlery = makeSpace({ name: 'Night Owls', description: 'Late-night artists and insomniacs.', owner: luna, members: [luna], open: true });
  const sketches = makeChannel(owlery, 'sketches');
  write(owlery, sketches, luna, 'post what you drew tonight, finished or not', ago(60 * 9), { files: [sill] });
  let mine = [cafe.space.id, arcade.space.id];

  // --- Posts ---------------------------------------------------------------------------------------------------
  let posted = 0;
  const posts = [];
  function post(by, text, at, more = {}) {
    const one = { id: id(at), n: ++posted, at, by: face(by), audience: 'public', text, likes: 0, comments: 0, reposts: 0, said: [], ...more };
    posts.unshift(one);
    return one;
  }
  const say = (one, by, text, at, more = {}) => {
    const comment = { id: id(at), n: one.said.length + 1, at, by: face(by), text, likes: 0, ...more };
    one.said.push(comment);
    one.comments = one.said.length;
    return comment;
  };
  post(nibbles, 'anyone else up at 3am', ago(300), { likes: 2 });
  post(luna, 'Open sketch stream tonight if anyone wants company while they draw. #latenight', ago(190), { likes: 6 });
  const moon = post(luna, 'New piece: two owls and a moon. Painted most of it between 2 and 4am, as is tradition. #latenight #owls', ago(140), { files: [owls], likes: 14, reposts: 1 });
  say(moon, pixel, 'the left one is judging me', ago(120), { likes: 3 });
  const own = post(me, 'finally got the **voice channels** working', ago(45), { likes: 1 });
  const praise = say(own, nibbles, 'finally!! testing it tonight', ago(38));
  const quote = post(nibbles, 'look at these two', ago(20), { repost: true, original: moon });
  post(nibbles, 'movie night friday, bring snacks #movienight', ago(12), { likes: 4 });
  const activity = [
    { id: id(ago(40)), n: 1, at: ago(40), what: 'like', by: face(nibbles), post: own.id, text: own.text, seen: false },
    { id: id(ago(38)), n: 2, at: ago(38), what: 'comment', by: face(nibbles), post: own.id, about: praise.id, text: praise.text, seen: false },
    { id: id(ago(31)), n: 3, at: ago(31), what: 'called', by: face(nibbles), post: ping.id, about: ping.id, space: cafe.space.id, channel: general.id, text: ping.text, seen: false },
  ].reverse();

  /** As it goes over the wire: without what only this file needs. */
  const shown = ({ said, ...one }) => ({ ...one, by: face(of(one.by.account)), original: one.original && shown(one.original) });
  const spoken = ({ ...one }) => ({ ...one, by: face(of(one.by.account)) });

  // --- What someone asks for -------------------------------------------------------------------------------------
  /** Not something a made-up server can do. */
  class No extends Error {
    constructor(code = 'forbidden') {
      super(code);
      this.code = code;
    }
  }
  const need = (found, code = 'not_found') => {
    if (!found) throw new No(code);
    return found;
  };
  const feed = (got) => ({ got: 'feed', data: { posts: got.map(shown), more: false, at: posted, files } });
  const account = `a/${me.account}`;
  let noted = 1;

  const asks = {
    members: ({ space }) => ({ members: need(spaces.get(space)).members, more: false }),
    message: ({ space, channel, message }) => ({ got: 'messages', data: { messages: [find(space, channel, message)], more: false } }),
    pins: ({ space, channel }) => ({ got: 'messages', data: { messages: room(space, channel).filter((one) => one.marks.pinned), more: false } }),
    thread: ({ space, channel, message }) => ({ root: find(space, channel, message), messages: room(space, channel).filter((one) => one.thread === message), more: false }),
    threads: ({ space, channel }) => ({ got: 'messages', data: { messages: room(space, channel).filter((one) => one.marks.replies), more: false } }),
    search: ({ space, channel, text = '', author }) => {
      const hits = [...need(spaces.get(space)).messages].filter(([id]) => !channel || id === channel).flatMap(([channel, all]) => all.map((message) => ({ channel, message })));
      const right = ({ message }) => !message.deleted && message.text.toLowerCase().includes(text.toLowerCase()) && (!author || message.by === author);
      return { hits: hits.filter(right).sort((a, b) => b.message.at - a.message.at), more: false };
    },
    attending: ({ event }) => ({ going: event === friday.id ? [nibbles, mochi].concat(friday.mine === 'going' ? me : []).map(({ account: id, name }) => ({ id, name })) : [], interested: [] }),
    invites: () => ({ invites: [] }),
    bans: () => ({ bans: [] }),
    audit: () => ({ lines: [], more: false }),
    words: () => ({ words: [] }),
    webhooks: () => ({ webhooks: [] }),
    reports: () => ({ reports: [], more: false }),
    saved: () => ({ saved: [], more: false }),
    news: ({ space }) => ({ news: space === cafe.space.id ? { text: 'Welcome to the **Cat Café**! 🐾\n\nMovie night is this week: it is in the calendar, so say whether you are coming and we know how many snacks to get.\n\nNew here? Say hi in introductions.', at: ago(60 * 20), by: nibbles.name } : null }),
    spaces: ({ text = '' }) => ({ spaces: [...spaces.values()].filter(({ space }) => space.public && space.name.toLowerCase().includes(text.toLowerCase())).map(({ space, members }) => [space, members.length]), more: false }),
    invite: () => need(null),
    media: () => files,
    feed: ({ feed: which, before, files: pictures, videos }) => {
      const [kind, whose] = which.split(':');
      const fits = {
        home: (one) => one.by.account === me.account || of(one.by.account).following,
        everyone: (one) => ['public', 'signed_in'].includes(one.audience),
        person: (one) => one.by.account === whose,
        space: (one) => one.audience === which,
        liked: (one) => one.liked,
      }[kind];
      return feed(before || videos || !fits ? [] : posts.filter((one) => fits(one) && (!pictures || one.files)));
    },
    posts: ({ text }) => feed(posts.filter((one) => one.text.toLowerCase().includes(text.toLowerCase()))),
    videos: () => feed([]),
    tags: () => {
      const count = new Map();
      for (const one of posts) for (const [, tag] of one.text.matchAll(/#(\w+)/g)) count.set(tag, (count.get(tag) ?? 0) + 1);
      return { tags: [...count].sort((a, b) => b[1] - a[1]).map(([tag, posts]) => ({ tag, posts })) };
    },
    post: ({ post }) => {
      const one = at(post);
      return { post: shown(one), comments: one.said.map(spoken), more: false, files };
    },
    comments: () => ({ comments: [], more: false, files }),
    likes: () => ({ got: 'people', data: { people: [], files } }),
    profile: ({ name }) => {
      const one = need(named(name));
      return { profile: { person: face(one), bio: one.bio, color: one.color, page: one.page, following: one.following, followers: one === me ? 3 : 2, follows: people.filter((other) => one === me && other.following).length }, files };
    },
    guestbook: () => ({ signatures: [], more: false, files }),
    people: ({ accounts }) => ({ people: accounts.map(of).filter(Boolean).map(face), files }),
    faces: ({ names }) => ({ got: 'people', data: { people: names.map(named).filter(Boolean).map(face), files } }),
    find: ({ text }) => ({ got: 'found', data: { people: people.filter((one) => one !== me && `${one.name} ${one.display}`.toLowerCase().includes(text.toLowerCase().replace(/^@/, ''))).map(face) } }),
    follows: () => ({ people: people.filter((one) => one.following).map(face), spaces: [], files }),
    circle: () => ({ got: 'people', data: { people: people.filter((one) => one !== me).map(face), files } }),
    picked: () => feed([]),
    activity: () => ({ activity, more: false, files }),
    stories: () => ({ people: [], more: false, files }),
    streams: () => ({ live: [], ended: [], more: false, files }),
    directory: () => ({ mark: 'tour', given: [] }),
  };

  const room = (space, channel) => need(spaces.get(space)?.messages.get(channel));
  const find = (space, channel, message) => need(room(space, channel).find((one) => one.id === message));
  const at = (post) => need(posts.find((one) => one.id === post));

  // --- What someone does -------------------------------------------------------------------------------------------
  /** Tells the app something new in a Space, or for the person alone. */
  const happens = (space, kind, data, { by = me, channel, counted = true } = {}) => {
    const there = spaces.get(space);
    const n = there ? (counted ? ++there.n : there.n) : ++noted;
    const counts = channel && there ? { [channel]: there.counts[channel] } : undefined;
    send({ t: 'batch', log: there ? `s/${space}` : account, epoch: 1, from: n - 1, to: n, events: [{ n, at: Date.now(), by: by.name, in: channel, kind, data }], counts });
  };
  const changed = (space, channel, message, kind, data, by = me) => {
    happens(space, kind, data, { by, channel });
    message.changed = spaces.get(space).n;
  };
  const snapshot = ({ space, n, roles, members, channels, counts, calls, posts, events }) => send({
    t: 'snapshot', log: `s/${space.id}`, at: { epoch: 1, n },
    state: { of: 'space', space, roles, me: members.find((one) => one.account === me.account), channels, counts, emotes: [], calls, posts, events },
  });
  const sends = (there, channel, by, text, more) => {
    const message = write(there, { id: channel }, by, text, Date.now(), more);
    there.n -= 1;
    happens(there.space.id, 'message.new', message, { by, channel });
    if (more?.thread) {
      const root = find(there.space.id, channel, more.thread);
      root.marks.replies = { count: (root.marks.replies?.count ?? 0) + 1, at: message.at };
    }
    return message;
  };

  // Somebody is there, and answers once in a while.
  const replies = ['ooh, tell me more', 'noted. by which I mean I fell asleep on it', 'that deserves a snack', '**yes**', 'I asked the radiator. it agrees.'];
  let answered = 0;
  const answer = (there, channel, message) => {
    if (message.thread || answered >= replies.length) return;
    const by = of(there.members.find((one) => one.account !== me.account)?.account);
    if (!by) return;
    const text = replies[answered++];
    setTimeout(() => changed(there.space.id, channel, message, 'message.reacted', react(message, by, '❤️', true), by), 900);
    setTimeout(() => send({ t: 'typing', channel, name: by.name, on: true }), 1400);
    setTimeout(() => {
      send({ t: 'typing', channel, name: by.name, on: false });
      sends(there, channel, by, text);
    }, 3400);
  };
  const react = (message, by, what, on) => {
    const all = (message.marks.reactions ??= []);
    let one = all.find((one) => one.what === what);
    if (!one && on) all.push((one = { what, by: [] }));
    if (one) one.by = one.by.filter((name) => name !== by.name).concat(on ? by.name : []);
    message.marks.reactions = all.filter((one) => one.by.length);
    return { id: message.id, what, on };
  };

  const does = {
    'message.send': ({ space, channel, message, text, reply, thread, poll, files, secret }) => {
      if (files?.length || secret) throw new No();
      const there = need(spaces.get(space));
      const sent = sends(there, channel, me, text, { id: message, reply, thread, marks: poll ? { poll: { ...poll, votes: poll.options.map(() => []) } } : {} });
      answer(there, channel, sent);
    },
    'message.edit': ({ space, channel, message, text }) => {
      const one = find(space, channel, message);
      Object.assign(one, { text, edited: true, changed: spaces.get(space).n + 1 });
      changed(space, channel, one, 'message.edited', one);
    },
    'message.delete': ({ space, channel, message }) => {
      const one = find(space, channel, message);
      Object.assign(one, { text: '', files: undefined, deleted: true, marks: {} });
      changed(space, channel, one, 'message.deleted', { id: message, thread: one.thread });
    },
    'message.react': ({ space, channel, message, what, on }) => {
      const one = find(space, channel, message);
      changed(space, channel, one, 'message.reacted', react(one, me, what, on));
    },
    'message.pin': ({ space, channel, message, pinned }) => {
      const one = find(space, channel, message);
      one.marks.pinned = pinned;
      changed(space, channel, one, 'message.pinned', { id: message, pinned });
    },
    'poll.vote': ({ space, channel, message, options }) => {
      const one = find(space, channel, message);
      one.marks.poll.votes = one.marks.poll.votes.map((by, at) => by.filter((name) => name !== me.name).concat(options.includes(at) ? me.name : []));
      changed(space, channel, one, 'poll.voted', { id: message, options });
    },
    'poll.end': ({ space, channel, message }) => {
      const one = find(space, channel, message);
      one.marks.poll.ended = true;
      changed(space, channel, one, 'poll.ended', { id: message });
    },
    read: ({ space, channel, n }) => {
      const counts = need(spaces.get(space)?.counts[channel]);
      if (n <= counts.read) return;
      const unread = room(space, channel).filter((one) => one.n > n && one.by !== me.name && !one.thread);
      Object.assign(counts, { read: n, unread: unread.length, mentions: unread.filter((one) => one.mentions?.people.includes(me.name)).length });
      happens(null, 'read', { channel, n });
    },
    'news.seen': ({ space, at }) => happens(null, 'news.seen', { space, at }),
    'posts.seen': ({ space, n }) => happens(null, 'posts.seen', { space, n }),
    'activity.seen': ({ n }) => activity.forEach((one) => (one.seen ||= one.n <= n)),
    'event.answer': ({ space, event, coming }) => {
      const one = need(spaces.get(space)?.events.find((one) => one.id === event));
      if (one.mine) one[one.mine] -= 1;
      one.mine = coming ?? undefined;
      if (coming) one[coming] += 1;
      happens(space, 'event.answered', { event, account: me.account, coming, going: one.going, interested: one.interested });
    },
    'space.create': ({ space, name }) => {
      const there = makeSpace({ name, owner: me, members: [me], at: Date.now() });
      spaces.delete(there.space.id);
      there.space.id = there.roles[0].id = space;
      spaces.set(space, there);
      makeChannel(there, 'general');
      enter(space);
    },
    'space.join': ({ space }) => {
      const there = need(spaces.get(space));
      if (mine.includes(space)) return;
      there.members.push({ account: me.account, name: me.name, roles: [], timeout: 0 });
      enter(space);
    },
    'space.leave': ({ space }) => {
      mine = mine.filter((one) => one !== space);
      const there = need(spaces.get(space));
      there.members = there.members.filter((one) => one.account !== me.account);
      happens(null, 'space.gone', { space });
      send({ t: 'gone', log: `s/${space}` });
    },
    'space.change': ({ space, icon, ...change }) => {
      if (icon) throw new No();
      const there = need(spaces.get(space));
      for (const [what, now] of Object.entries(change)) if (now !== undefined && now !== null) there.space[what] = now;
      happens(space, 'space.changed', there.space);
    },
    'channel.create': ({ space, channel, name, kind, parent }) => {
      const there = need(spaces.get(space));
      const one = makeChannel(there, name, { kind, parent: parent ?? undefined });
      there.messages.delete(one.id);
      delete there.counts[one.id];
      one.id = channel;
      there.messages.set(channel, []);
      there.counts[channel] = { unread: 0, read: 0, last: 0, mentions: 0 };
      happens(space, 'channel.changed', one);
    },
    'channel.change': ({ space, channel, ...change }) => {
      const one = need(spaces.get(space)?.channels.find((one) => one.id === channel));
      for (const [what, now] of Object.entries(change)) if (now !== undefined && now !== null) one[what] = now;
      happens(space, 'channel.changed', one);
    },
    'channel.delete': ({ space, channel }) => {
      const there = need(spaces.get(space));
      there.channels = there.channels.filter((one) => one.id !== channel);
      happens(space, 'channel.deleted', { channel });
    },
    'post.create': ({ post: id, audience, text, files, repost, video }) => {
      if (files?.length || video) throw new No();
      const original = repost && at(repost);
      post(me, text, Date.now(), { id, audience, ...(original && { repost: true, original }) });
      if (original) Object.assign(original, { reposts: original.reposts + 1, reposted: id });
    },
    'post.edit': ({ post, text }) => void Object.assign(at(post), { text, edited: true }),
    'post.audience': ({ post, audience }) => void Object.assign(at(post), { audience }),
    'post.delete': ({ post }) => void posts.splice(posts.indexOf(at(post)), 1),
    'post.like': ({ post, liked }) => {
      const one = at(post);
      if (!!one.liked !== liked) Object.assign(one, { liked, likes: one.likes + (liked ? 1 : -1) });
    },
    'post.view': () => {},
    'comment.create': ({ post, comment, text, reply, files }) => {
      if (files?.length) throw new No();
      const one = at(post);
      const to = one.said.find((one) => one.id === reply);
      say(one, me, text, Date.now(), { id: comment, reply: to && { comment: to.id, by: to.by } });
    },
    'comment.edit': ({ post, comment, text }) => void Object.assign(need(at(post).said.find((one) => one.id === comment)), { text, edited: true }),
    'comment.delete': ({ post, comment }) => {
      const one = at(post);
      one.said = one.said.filter((one) => one.id !== comment);
      one.comments = one.said.length;
    },
    'comment.like': ({ post, comment, liked }) => {
      const one = need(at(post).said.find((one) => one.id === comment));
      if (!!one.liked !== liked) Object.assign(one, { liked, likes: one.likes + (liked ? 1 : -1) });
    },
    'follow.person': ({ account, following }) => void (need(of(account)).following = following),
    'profile.change': ({ display, bio, color, avatar, banner, page }) => {
      if (avatar || banner) throw new No();
      for (const [what, now] of Object.entries({ display, bio, color, page })) if (now !== undefined && now !== null) me[what] = now;
      send({ t: 'now', faces: [me.name] });
    },
    'status.set': ({ status }) => {
      Object.assign(standing, status);
      here(false);
    },
    'spaces.order': ({ spaces }) => happens(null, 'spaces.ordered', { spaces }),
    'notify.level': (level) => happens(null, 'notify.level', level),
    'nsfw.mine': (mark) => happens(null, 'nsfw.mine', mark),
    'person.block': ({ account: id, blocked }) => happens(null, 'person.blocked', { person: { id, name: need(of(id)).name }, blocked }),
  };
  function enter(space) {
    mine.push(space);
    happens(null, 'space.joined', { space });
    snapshot(spaces.get(space));
  }

  const standing = { state: 'online', text: '', typing: '', receipts: true };
  const here = (whole) => send({
    t: 'here', whole, me: whole ? standing : undefined,
    people: [{ name: me.name, state: standing.state, text: standing.text }].concat(whole ? [{ name: nibbles.name, state: 'online', text: 'Counting snacks' }, { name: pixel.name, state: 'online' }, { name: mochi.name, state: 'away', text: 'Napping' }] : []),
  });

  // --- The connection ------------------------------------------------------------------------------------------------
  let socket = null;
  const send = (frame) => socket?.hear(encode(frame));
  /** `wanted`: by the person, not by the app on its own. */
  const refuse = (error, wanted) => {
    if (!(error instanceof No)) console.error(error);
    if (wanted && error.code !== 'not_found') needs();
    return error instanceof No ? error.code : 'forbidden';
  };
  const frames = {
    hello: () => {
      send({ t: 'welcome', protocol: 1, session: id(), features: ['voice'], time: Date.now(), limits: { message: 8000 } });
      send({ t: 'snapshot', log: account, at: { epoch: 1, n: noted }, state: { of: 'account', account: { id: me.account, name: me.name }, spaces: mine, levels: [], security: [], blocked: [] } });
      mine.forEach((space) => snapshot(spaces.get(space)));
      here(true);
      send({ t: 'now', activity: activity.filter((one) => !one.seen).length });
    },
    ping: () => send({ t: 'pong' }),
    open: ({ id, space, channel }) => {
      const messages = room(space, channel).filter((one) => !one.thread);
      send({ t: 'opened', id, channel, at: spaces.get(space).n, joined: false, messages });
    },
    history: ({ id, channel }) => send({ t: 'history', id, channel, start: true, end: true, messages: [] }),
    get: ({ id, get, data }) => {
      const found = need(asks[get], 'forbidden')(data ?? {});
      send({ t: 'got', id, ...(found.got ? found : { got: get, data: found }) });
    },
    do: ({ id, action, data }) => {
      need(does[action], 'forbidden')(data ?? {});
      const there = spaces.get(data?.space);
      send({ t: 'done', id, log: there ? `s/${data.space}` : account, n: there ? there.n : noted });
    },
  };

  /** What the app takes for its connection to the server. */
  class Connection extends EventTarget {
    readyState = 0;
    binaryType = 'arraybuffer';
    constructor() {
      super();
      socket = this;
      setTimeout(() => {
        this.readyState = 1;
        this.dispatchEvent(new Event('open'));
      });
    }
    hear(data) {
      setTimeout(() => this.readyState === 1 && this.dispatchEvent(new MessageEvent('message', { data })));
    }
    /** One after the other: it may come as something that is only read later. */
    send(data) {
      this.#last = this.#last.then(async () => this.#take(decode(new Uint8Array(await new Response(data).arrayBuffer()))));
    }
    #last = Promise.resolve();
    #take(frame) {
      try {
        frames[frame.t]?.(frame);
      } catch (error) {
        send({ t: 'error', id: frame.id, code: refuse(error, frame.t === 'do' || ['voice', 'upload', 'stream.setup'].includes(frame.get)) });
      }
    }
    close() {
      this.readyState = 3;
      if (socket === this) socket = null;
      this.dispatchEvent(new CloseEvent('close', { wasClean: true, code: 1000 }));
    }
  }
  window.WebSocket = Connection;

  // --- Always in sight, so that nobody takes this for the real thing ---------------------------------------------------
  const bar = document.createElement('div');
  bar.className = 'tour';
  bar.setAttribute('role', 'status');
  const words_ = document.createElement('span');
  const SAID = 'A look around: all of it is made up, and nothing is kept.';
  words_.textContent = SAID;
  const out = document.createElement('button');
  out.type = 'button';
  out.textContent = 'Leave the tour';
  out.onclick = leave;
  bar.append(words_, out);
  document.body.prepend(bar);
  document.body.setAttribute('data-tour', '');
  let back;
  /** Something that only a real server can do. */
  function needs() {
    words_.textContent = 'That needs an account of your own.';
    bar.dataset.needs = '';
    clearTimeout(back);
    back = setTimeout(() => {
      words_.textContent = SAID;
      delete bar.dataset.needs;
    }, 5000);
  }

  return {
    call: async (method, path) => {
      if (path === 'auth/logout') return leave(), { status: 200, body: {} };
      if (path === 'auth/me') return { status: 200, body: { account: me.account, name: me.name, admin: false, welcomed: true, email: null } };
      return { status: 403, body: { code: refuse(new No(), method !== 'GET') } };
    },
  };
};
