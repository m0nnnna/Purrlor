// Moving here from the Matrix server before this one: fills a real one with a bit of everything, brings it over
// twice, compares, and signs in with an old password.
//
//   docker compose -f crates/dev/compose.yml up -d --wait
//   cargo build -p purrlor-server && node dev/web.mjs --quick   (both in crates/)
//   node crates/dev/import.mjs                                  (needs Docker, ffmpeg, and apps/web's npm ci)
//
// About a minute. SHOTS=folder keeps pictures.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DOMAIN, PASSWORDS, drop, fill, log, registration, run, stop, volume } from './old.mjs';
import { chromium, freePort, start } from './server.mjs';

const name = `purrlor-old-${process.pid}`;
const token = randomBytes(24).toString('hex');
const folder = mkdtempSync(join(tmpdir(), 'purrlor-import-'));
const told = (step) => console.log(`${((Date.now() - began) / 1000).toFixed(1).padStart(6)} s  ${step}`);
const began = Date.now();
const same = (sql, wanted, what) => assert.deepEqual(server.sql(sql).split('\n'), wanted, what);
let server, browser;

/** What the importer says, and whether it is content. */
const bring = (...more) => {
  try {
    return { fine: true, said: server.run('import', people, kept, ...more).toString() };
  } catch (error) {
    return { fine: false, said: `${error.stdout}${error.stderr}` };
  }
};
let people, kept;

try {
  volume(name);
  let old = await run(name, name, await freePort(), [...Object.entries(PASSWORDS).map(([who, password]) => `users create-user ${who} ${password}`)]);
  // They are made one after the other once it runs.
  for (let tries = 0; (log(name).match(/Created user/gi) ?? []).length < Object.keys(PASSWORDS).length; tries++) {
    assert(tries < 50, `it makes everyone:\n${log(name).slice(-2000)}`);
    await new Promise((done) => setTimeout(done, 100));
  }
  const there = await fill(old);
  kept = there.kept;
  told('the old server is full');

  // As deploy/import.sh does: another one starts on its data, which knows who has an account and lets us look.
  stop(name);
  old = await run(name, name, await freePort(), ['users deactivate ghost', registration(token), 'users list-users --show-deactivated']);
  let names = [];
  for (let tries = 0; !names.length; tries++) {
    assert(tries < 50, `the old server says who is there:\n${log(name).slice(-2000)}`);
    await new Promise((done) => setTimeout(done, 100));
    const said = log(name);
    names = said.includes('local user account') ? [...new Set(said.slice(said.indexOf('local user account')).match(/^@\S+(?=\s*$)/gm) ?? [])] : [];
  }
  names = names.filter((who) => !/^@(conduit|purrlor-import):/.test(who));
  people = join(folder, 'people');
  writeFileSync(people, names.join('\n'));
  told(`${names.length} people: ${names.join(' ')}`);

  server = await start('import', { PURRLOR_DOMAIN: 'cats.test', PURRLOR_OLD_NAME: DOMAIN, PURRLOR_OLD_APP: 'on', PURRLOR_OLD_SERVER: old, PURRLOR_OLD_TOKEN: token, PURRLOR_WEB: join(import.meta.dirname, '../target/web') });
  assert.match(bring().said, /the server is running/, 'it leaves a running server alone');
  await server.down();
  // Someone signed up under a name from there. docs/importing.md has these two lines, under "If a name is taken".
  server.sql("insert into accounts (id, name, password) values (gen_random_uuid(), 'nova', 'x'); insert into server_audit (by, action, about) select null, 'account created', id from accounts where name = 'nova'");
  const clash = bring();
  assert(!clash.fine);
  assert.match(clash.said, new RegExp(`somebody made an account here with them: nova \\(is @nova:${DOMAIN} there\\)`), 'it says which name, and whose it is');
  server.sql("delete from server_audit where by = (select id from accounts where name = 'nova') or about = (select id from accounts where name = 'nova')");
  server.sql("delete from accounts where name = 'nova'");
  const first = bring();
  console.log(first.said);
  assert(first.fine, 'the numbers add up');
  told('imported');

  // ---- What is there ----
  same('select name from accounts where server is null order by name', ['felix_cat', 'ghost', 'luna', 'mochi', 'nova'], 'everyone has an account, and nobody else gets the name of who is gone');
  same(`select s.name, s.description, s.public, s.words, a.name from spaces s join accounts a on a.id = s.owner`, ['Cat Café|For cats and their people|t|{catnip}|mochi'], 'the Space');
  same('select m.width from spaces s join media m on m.hash = s.icon', ['323'], 'and its picture');
  same(`select c.name, c.kind, p.name, c.slowmode from channels c left join channels p on p.id = c.parent order by c.position`,
    ['announcements|text||0', 'Talk|category||0', 'Lounge|voice|Talk|0', 'general|text|Talk|5', 'Behind the scenes|category||0', 'staff|text|Behind the scenes|30', 'secret|text|Behind the scenes|0', 'hidden|text|Behind the scenes|0'], 'the channels, in order');
  same(`select a.name, m.nick, string_agg(r.name, ', ' order by r.name) from members m join accounts a on a.id = m.account left join member_roles h on h.account = a.id and h.space = m.space left join roles r on r.id = h.role group by 1, 2 order by 1`,
    ['felix_cat||Helper, In #secret, Moderator of #general', 'luna|Moon|In #hidden, In #secret, Moderator', 'mochi||Admin, In #hidden, In #secret'], 'who is there as what');
  same(`select can from roles where name in ('Helper') `, ['{message.pin,member.timeout,member.kick}'], 'what a level could do');
  const rules = server.sql(`select c.name, r.name, x.allow, x.deny from channel_rules x join channels c on c.id = x.channel join roles r on r.id = x.role order by 1, 2`).split('\n');
  assert(rules.includes('secret|Member|{}|{channel.see}') && rules.includes('secret|In #secret|{channel.see}|{}') && rules.includes('staff|Moderator|{channel.see}|{}') && rules.includes('announcements|Member|{}|{message.send}') && rules.includes('announcements|Moderator|{message.send}|{}'), rules.join('\n'));
  same(`select a.name, b.by, b.reason from bans b join accounts a on a.id = b.account`, [''], 'bans of people of other servers stay behind: they have other names now');
  const emote = server.sql('select media from emotes');
  same(`select name, used from emotes`, ['Wave-Hi|emote'], 'what emotes are for');
  same(`select name, by, used, hidden from server_emotes order by name`, ['moon|@mochi:cats.test|sticker|f', 'moon_2|@luna:cats.test|emote|f', 'rude|@luna:cats.test|emote|t'], 'emotes for everyone: who had a name first keeps it');
  same(`select name from accounts where not may_share`, ['felix_cat'], 'who may not share any');
  same(`select name from accounts where keeps_emotes order by name`, ['luna'], 'who looks after them');
  same(`select a.name, b.text, b.color, g.place from badge_given g join badges b on b.id = g.badge join accounts a on a.id = g.account order by place`, ['mochi|OG|#00aa00|1', 'mochi|STAR|#ffaa00|2'], 'badges, and none that someone made up');
  same(`select by, project, text, app, space, at, done_at, done_by, reason from bug_reports order by project`, ['@luna:cats.test|purrlor|It broke|mobile, 1.2.0|Cat Café|1793613600000|1793700000000|@mochi:cats.test|fixed', '@friend:other.example|ultimit|Too hard|||1793613600000|||'], 'bug reports');
  same(`select bug_projects from settings`, ['kittens, purrlor, ultimit'], 'and what they can be about');
  same(`select v.text, v.at < m.edited_at from message_versions v join messages m on m.id = v.message`, ['Thank you!|t'], 'what was said before it was edited');
  const texts = server.sql(`select m.by || ': ' || case when m.deleted then '(deleted)' else replace(left(m.text, 60), E'\\n', ' / ') end || case when m.edited then ' (edited)' else '' end || case when m.reply is null then '' else ' (reply)' end || case when m.thread is null then '' else ' (thread)' end || case when m.files is null then '' else ' (file)' end || case when m.pinned then ' (pinned)' else '' end from messages m join channels c on c.id = m.channel where c.name = 'general' order by m.n`).split('\n');
  assert.deepEqual(texts, [
    `@mochi:cats.test: Hello @luna <:Wave-Hi:${emote}> **welcome**`.slice(0, '@mochi:cats.test: '.length + 60) + ' (pinned)',
    '@luna:cats.test: Thank you so much! (edited) (reply)',
    '@felix_cat:cats.test: First in the thread (thread)',
    '@luna:cats.test: Second in the thread (reply) (thread)',
    '@luna:cats.test: (deleted)',
    '@felix_cat:cats.test: What was it? (thread)',
    '@mochi:cats.test:  (file)',
    '@mochi:cats.test: Look, a sunset (file)',
    '@mochi:cats.test:  (file)',
    '@mochi:cats.test:  (file)',
    '@mochi:cats.test: [old.png was lost]',
    '@luna:cats.test:  (file)',
    '@felix_cat:cats.test: /me yawns',
    '@mochi:cats.test: Everyone @everyone come here',
    `@mochi:cats.test: ${'A long story. '.repeat(10).slice(0, 60)}`,
    texts[15],
    '@mochi:cats.test: 🎬 Watch party: Film night',
    '~webhook:cats.test: Build 42 passed',
    '@luna:cats.test: **GitHub**: Trust me',
    '@mochi:cats.test: Nap?',
    `@luna:cats.test: ${`Shrug ¯\\\\_(ツ)_/¯ \\__init_\\_ <:Wave-Hi:${emote}> for the @Moderator`.slice(0, 60)}`,
  ]);
  same(`select right(text, 18) from messages where text like 'Shrug%'`, ['for the @Moderator'], 'a role is called by its name');
  assert.match(texts[15], /^@mochi:cats\.test: .*story/, 'the rest of the long one');
  same(`select count(*) from messages where position('waveC'::bytea in files) > 0 and position('audio/ogg'::bytea in files) > 0`, ['1'], 'a voice message is still one');
  same(`select c.name, count(*) from messages m join channels c on c.id = m.channel where c.name <> 'general' group by 1 order by 1`, ['Lounge|1', 'announcements|2', 'secret|1', 'staff|1'], 'the other channels');
  same(`select m.by, m.text from messages m join channels c on c.id = m.channel where c.name = 'Lounge'`, ['@ghost:cats.test|Can anybody hear me?'], 'what is said by someone whom the maker of the channel blocks');
  same(`select count(*) from messages where position('@ghost'::bytea in marks) > 0`, ['1'], 'and what they reacted to');
  same(`select p.text, p.audience, p.repost, p.original is not null, p.bare, p.likes, p.comments, p.reposts, coalesce(p.title, ''), p.views from posts p order by p.n`, [
    'Dear diary|only_me|f|f|f|0|0|0||0',
    'They move.|public|f|f|f|0|1|0|Many colours|41', 'They move.|signed_in|f|f|f|0|0|0|A secret|0',
    'My very first post|public|f|f|f|2|2|2||0', 'Be careful|public|f|f|f|0|0|0||0',
    '|public|t|t|t|0|0|0||0', 'Look at this|public|t|t|f|0|0|0||0', 'Only for the café|space|f|f|f|0|0|0||0', 'Come by the café|space|f|f|f|0|0|0||0',
    '|public|t|f|t|0|0|0||0',
    '# Rules', '', '1. Naps', '2. Tuna', '', '---', '', '- [x](https://purr.example/a_b_c)|public|f|f|f|0|0|0||0',
  ].join('\n').split('\n'), 'posts and videos');
  same(`select s.name, p.text from posts p join spaces s on s.id = p.space and s.open_posts where p.open`, ['Cat Café|Come by the café'], 'what people outside a Space saw, and nothing from before that');
  same(`select warning || ': ' || text from posts where nsfw union all select text from messages where position('spoiler'::bytea in files) > 0`, ['spiders: Be careful', 'Look, a sunset'], 'what was covered there is covered here');
  same(`select c.text, a.name, r.text from comments c join accounts a on a.id = c.account left join comments r on r.id = c.reply order by c.at`, ['So cute|luna|', 'Thanks @luna|mochi|So cute', 'Pretty|luna|'], 'comments');
  same(`select a.name, m.text, s.at from saved s join accounts a on a.id = s.account join messages m on m.id = s.message`, ['luna|Look, a sunset|1700000000000'], 'saved messages');
  same(`select n.text, n.by, s.news = n.at, (select string_agg(a.name, ',') from posts_seen p join accounts a on a.id = p.account where p.news = s.news) from space_news n join spaces s on s.id = n.space`, ['We have **moved**|@mochi:cats.test|t|luna'], 'the news');
  same(`select name from channels where nsfw and no_players`, ['general'], 'what is NSFW');
  same(`select c.name, m.width from channels c join media m on m.hash = c.icon`, ['general|324'], 'the picture of a channel');
  same(`select a.name, cardinality(o.spaces) from space_order o join accounts a on a.id = o.account`, ['luna|1'], 'the order of Spaces');
  same(`select c.title, c.going, c.interested, h.name, c.place, c.party, c.end_at - c.start_at from calendar c left join channels h on h.id = c.channel order by c.start_at`, ['Film night|1|1|Lounge||https://youtu.be/dQw4w9WgXcQ|7200000', 'Tea|0|0||The window||'], 'the calendar');
  same(`select a.name, a2.going from calendar_answers a2 join accounts a on a.id = a2.account order by 1`, ['felix_cat|f', 'luna|t'], 'who comes');
  same(`select a.name, h.likes, h.comments, h.words from hearing h join accounts a on a.id = h.account`, ['luna|f|t|{tuna*}'], 'keywords and switches');
  same(`select name from accounts where welcomed`, ['luna'], 'who has seen the welcome guide');
  same(`select name, previews from accounts where preview_dms or previews <> 'all'`, ['luna|cards'], 'how links show');
  same(`select a.name, f.dim, m.width from feed_pictures f join accounts a on a.id = f.account join media m on m.hash = f.hash`, ['luna|35|325'], 'the picture behind a feed');
  same(`select a.name, 'space', l.level from space_levels l join accounts a on a.id = l.account union all select a.name, c.name, l.level from channel_levels l join accounts a on a.id = l.account join channels c on c.id = l.channel order by 2, 1`, [
    'felix_cat|Lounge|nothing', 'mochi|Lounge|all', 'felix_cat|announcements|mentions', 'felix_cat|general|nothing', 'luna|general|nothing', 'felix_cat|space|all', 'luna|space|all', 'mochi|space|mentions',
  ], 'levels: each hears of each place what they heard before');
  same(`select a.name, p.text from post_mutes m join accounts a on a.id = m.account join posts p on p.id = m.post`, ['mochi|My very first post'], 'muted posts');
  same(`select a.name, m.text, r.at > 1790000000000 from reminders r join accounts a on a.id = r.account join messages m on m.id = r.message`, ['luna|Look, a sunset|t'], 'reminders');
  same(`select a.name, p.name from follows f join accounts a on a.id = f.account join accounts p on p.id = f.person order by 2, 1`, ['ghost|mochi', 'luna|mochi'], 'follows');
  same(`select a.name, s.state, s.text, s.typing, s.receipts from statuses s join accounts a on a.id = s.account order by 1`, [`felix_cat|online|${'z'.repeat(256)}||t`, 'luna|online|Chasing a moth||t', 'mochi|online||purring|t'], 'what one says of oneself, and does in place of typing');
  same(`select a.name, b.name from blocks k join accounts a on a.id = k.account join accounts b on b.id = k.blocked order by 1`, ['luna|nova', 'mochi|ghost'], 'blocks');
  same(`select r.reason, a.name, r.author_name, r.author = (select id from accounts where '@' || name || ':cats.test' = r.author_name), r.place, r.text, r.done_by, r.outcome, r.done_at > r.at, s.name from reports r join accounts a on a.id = r.by join spaces s on s.id = r.space where r.at = 1790000000000 order by 1`, [
    'Because of comment|mochi|@luna:cats.test|t|a comment · everyone|So cute|@mochi:cats.test|dismissed|t|Cat Café',
    'Because of open|felix_cat|@luna:cats.test|t|#general · Cat Café|Thank you so much!||||Cat Café',
    'Because of over|felix_cat|@luna:cats.test|t|#general · Cat Café|A typo|@luna:cats.test|deleted|t|Cat Café',
    'Because of post|luna|@mochi:cats.test|t|a post · everyone|||||Cat Café',
    'Found by the list of blocked words: Because of word|mochi|@luna:cats.test|t|#general · Cat Café|catnip!||||Cat Café',
  ], 'reports: open ones are open, and settled ones say who did what');
  same(`select a.name, r.author_name, r.place, r.text, r.reason, r.done_at is null from reports r join accounts a on a.id = r.by where r.brought order by r.at`, [
    `luna|@mochi:cats.test|#general · Cat Café|Hello @luna <:Wave-Hi:${emote}> **welcome**|Too \`loud\``, '- Report Reason: mine|t', "felix_cat||a message that isn't here: a DM, or one of another server||In a DM|t",
    'luna|@mochi:cats.test|a post · everyone|My very first post|A post|t',
  ], 'reports to the admins of the server');
  // They lead to what was reported: these are the IDs in what each is about.
  same(`select r.reason from reports r where not r.brought and (exists (select from messages m where position(m.id::text::bytea in r.about) > 0) or exists (select from comments c where position(c.id::text::bytea in r.about) > 0 and position(c.post::text::bytea in r.about) > 0) or exists (select from posts p where p.title = 'Many colours' and position(p.id::text::bytea in r.about) > 0)) order by 1`, ['Because of comment', 'Because of open', 'Because of post', 'Found by the list of blocked words: Because of word'], 'what they are about is here');
  const counted = (what, there, here, ...why) => {
    const lines = first.said.split('\n');
    const at = lines.findIndex((line) => line.startsWith(what.padEnd(26)));
    const end = lines.findIndex((line, index) => index > at && !/^ +-?\+?\d+  /.test(line));
    assert.deepEqual([lines[at]?.slice(what.length).trim().split(/ +/).slice(0, 2), lines.slice(at + 1, end).map((line) => line.trim())], [[`${there}`, `${here}`], why], what);
  };
  counted('DMs and groups', 3, 0, '-1  channels taken out of their Space: people bring them along themselves', '-2  people bring theirs along themselves');
  counted('reports', 8, 5, '-1  of people of other servers', '-1  put there by someone who is no moderator', '-1  there twice');
  counted('reports to the admins', 4, 3, '-1  there already, for the moderators of the Space or from the same person');
  counted('status texts', 2, 2);
  counted('texts cut short', 1, 0, '-1  status texts');
  counted('open invitations', 1, 1);
  same(`select a.name, b.name, x.said, s.name, i.uses from activity x join accounts a on a.id = x.account join accounts b on b.id = x.by join invites i on i.id = x.about and i.person = x.account join spaces s on s.id = i.space where x.what = 'invited'`, ['nova|mochi|Cat Café|Cat Café|1'], 'who was invited still is');
  counted('channels people left', 1, 1);
  counted('parts of pages', 1, 0, '-1  with nothing left in them, or of a kind there isn\'t here');
  counted('badges', 1, 0, '-1  with letters or a colour that one can\'t have here');
  counted('stories', 1, 0, '-1  that last a day');
  counted('streams', 1, 0, '-1  that were live when the backup was made: they can\'t go on here');
  counted('bug reports', 3, 2, '-1  half a line, which can\'t be read');
  counted('posts', 11, 9, '-1  reposts of what is gone or on another server', '-1  reposts of what was posted in a Space, outside of it and without a word of their own: here it stays in there');
  counted('page drafts', 1, 1);
  same(`select display, bio, color, avatar is not null, banner is not null, page is not null from profiles p join accounts a on a.id = p.account where a.name = 'mochi'`, ['Mochi the Cat|Naps a lot.|#ffb547|t|t|t'], 'the profile');
  same(`select name, public_page, public_hidden, page_shut from accounts where public_page or public_hidden or page_shut order by name`, ['felix_cat|t|f|t', 'luna|t|t|f', 'mochi|t|f|f'], 'whose page is public, who is hidden, and whose page an admin keeps from visitors');
  same(`select a.name, c.likes from comment_likes l join accounts a on a.id = l.account join comments c on c.id = l.comment`, ['felix_cat|1'], 'a like of a comment');
  same(`select a.name, c.text, c.reposts, p.bare from posts p join accounts a on a.id = p.account join comments c on c.id = p.of_comment and c.post = p.of_post`, ['luna|So cute|1|t'], 'a repost of a comment');
  same(`select p.text from profiles o join accounts a on a.id = o.account join posts p on p.id = o.pinned`, ['My very first post'], 'the post on top of a profile');
  same(`select count(*) from profiles p join accounts a on a.id = p.account where a.name like 'felix%' and avatar is not null`, ['0'], 'what was taken down stays away');
  assert.match(first.said, /taken down by an admin/);
  same(`select what, data #>> '{content,body}' from old_data order by what`, ['xyz.nekous.live_stream |', 'xyz.nekous.profile_page |'], 'the page as it was is kept');
  same(`select a.name, b.name, g.text from guestbook g join accounts a on a.id = g.account join accounts b on b.id = g.by`, ['mochi|luna|I was here'], 'the guestbook');
  same(`select p.brought, p.style is not null, (select count(*) from profile_media m where m.account = p.account), (select count(*) from profile_media m where m.account = p.account and m.members) from profiles p join accounts a on a.id = p.account where a.name = 'mochi'`, ['t|t|6|1'], 'how the page looks, and what it shows');
  same(`select (select count(*) from draft_media m where m.account = d.account), position('Not ready'::bytea in d.draft) > 0 from page_drafts d join accounts a on a.id = d.account where a.name = 'mochi'`, ['1|t'], 'the page they were still building');
  same(`select b.name, g.title from commission_agreed g join accounts a on a.id = g.account join accounts b on b.id = g.client where a.name = 'mochi'`, ['luna|Two cats'], 'a client who may be named');
  same(`select a.name, b.name from commission_waits w join accounts a on a.id = w.account join accounts b on b.id = w.artist`, ['luna|mochi'], 'who waits for an artist');
  same('select count(*) from accounts where server is not null', ['0'], 'nobody of another server');
  same(`select count(*) from old_files where keep`, ['6'], 'with its files');

  // ---- Once more ----
  const dump = () => server.sql(`select 'account', id, name from accounts union all select 'space', id, name from spaces union all select 'role', id, name from roles union all select 'channel', id, name from channels
    union all select 'emote', id, name from emotes union all select 'message ' || n || by, id, md5(text || coalesce(encode(marks, 'hex'), '') || coalesce(encode(files, 'hex'), '')) from messages union all select 'post ' || n, id, text from posts union all select 'comment ' || n, id, text from comments order by 1, 2`);
  const before = dump();
  // What happens by itself as people look around is no reason not to.
  server.sql(`update accounts set welcomed = true; update posts set views = views + 1; update reminders set rung = true;
    insert into sessions (id, account, token, app) select gen_random_uuid(), id, '\\x00', 'Test' from accounts where name = 'luna'`);
  const second = bring();
  assert(second.fine, second.said);
  assert.equal(second.said, first.said, 'the same numbers');
  assert.equal(dump(), before, 'and the same of everything');
  server.sql('delete from sessions');
  told('imported again, with the same result');

  // ---- After people did something ----
  const id = (name) => `(select id from accounts where name = '${name}')`;
  for (const [what, done, undone] of [
    ['comments', `update comments set text = text || '!'`, `update comments set text = left(text, -1)`],
    ['likes', `insert into comment_likes (comment, account, at) select id, ${id('nova')}, 1 from comments`, `delete from comment_likes where account = ${id('nova')}`],
    ['profiles and pages', `update profiles set bio = bio || '!'`, `update profiles set bio = left(bio, -1)`],
    ['profiles and pages', `update accounts set public_page = false where name = 'mochi'`, `update accounts set public_page = true where name = 'mochi'`],
    ['guestbooks', `insert into guestbook (id, account, by, text, at) select gen_random_uuid(), ${id('mochi')}, ${id('nova')}, 'Me too', 1`, `delete from guestbook where text = 'Me too'`],
    ['whom they follow', `insert into follows values (${id('nova')}, ${id('mochi')})`, `delete from follows where account = ${id('nova')}`],
    ['whom they no longer block', `delete from blocks where account = ${id('luna')}`, `insert into blocks values (${id('luna')}, ${id('nova')}, true)`],
    ['status texts', `update statuses set text = text || '!'`, `update statuses set text = left(text, -1)`],
    ['saved messages and reminders', `update reminders set at = at + 1`, `update reminders set at = at - 1`],
    ['what they chose in the settings', `update accounts set preview_dms = not preview_dms`, `update accounts set preview_dms = not preview_dms`],
    ['commissions', `insert into commission_waits (account, artist) values (${id('nova')}, ${id('mochi')})`, `delete from commission_waits where account = ${id('nova')}`],
    ['emotes for everyone and badges', `update server_emotes set hidden = not hidden`, `update server_emotes set hidden = not hidden`],
    ['reports', `update reports set outcome = 'hidden' where done_at is null`, `update reports set outcome = null where done_at is null`],
    ['what was written and changed in the Spaces that came along', `insert into space_audit (space, at, by, action, about, detail) select id, 1, '', 'space.words', '', '' from spaces`, `delete from space_audit`],
    ['posts', `update posts set text = text || '!' where title is not null`, `update posts set text = left(text, -1) where title is not null`],
  ]) {
    server.sql(done);
    const { fine, said } = bring();
    // It is a server that has taken the old one's place, where nothing makes it do it.
    assert(!fine && said.includes(`would take what they did since: ${what}. `), `${what}: ${said}`);
    server.sql(undone);
  }
  server.sql(`update profiles set bio = 'Written here'; insert into blocks (account, blocked) values (${id('mochi')}, ${id('luna')}); update accounts set public_page = false where name = 'mochi'; update reports set done_at = 1, done_by = '@luna:cats.test', outcome = 'hidden' where done_at is null`);
  assert.match(bring('again').said, /PURRLOR_OLD_APP is on/, 'not even when told to, once people live here');
  server.set({ PURRLOR_OLD_APP: 'off' });
  assert.match(bring().said, /say `again`/);
  const third = bring('again');
  assert(third.fine, third.said);
  assert.equal(dump(), before, 'everything is as it was there');
  same(`select bio from profiles p join accounts a on a.id = p.account where a.name = 'mochi'`, ['Naps a lot.'], 'what was done here is gone');
  same(`select count(*), count(done_at) from reports`, ['8|2'], 'and open reports are open again');
  const stays = () => {
    same(`select a.name, b.name from blocks k join accounts a on a.id = k.account join accounts b on b.id = k.blocked order by 1, 2`, ['luna|nova', 'mochi|ghost', 'mochi|luna'], 'but who was blocked here is blocked');
    same(`select a.name, p.name from follows f join accounts a on a.id = f.account join accounts p on p.id = f.person`, ['ghost|mochi'], 'and follows nobody who did that');
    same(`select name from accounts where public_page and not page_shut`, ['luna'], 'and a page that was switched off here is off');
  };
  stays();
  assert.match(third.said, /-1  ended by a block made here/);
  const fourth = bring();
  assert.equal(fourth.said, third.said, 'nobody did anything since');
  stays();
  server.sql(`delete from blocks where not brought; update accounts set public_page = true where name = 'mochi'`);
  const fifth = bring('again');
  assert.equal(fifth.said.slice(fifth.said.indexOf('accounts ')), first.said.slice(first.said.indexOf('accounts ')), 'without those it is all as the first time');
  same(`select name from accounts where public_page and not page_shut order by 1`, ['luna', 'mochi'], 'and a page that was switched on again is on');
  server.set({ PURRLOR_OLD_APP: 'on' });
  told('people did something, and that stops it, or stays where it has to');

  // ---- People come ----
  await server.up();
  const post = (path, body, cookie) => fetch(`${server.origin}/api/v1/auth/${path}`, { method: 'POST', headers: { 'content-type': 'application/json', origin: server.origin, ...(cookie && { cookie }) }, body: JSON.stringify(body) });
  const sessionOf = async (who) => (await (await fetch(`${old}/_matrix/client/v3/login`, { method: 'POST', body: JSON.stringify({ type: 'm.login.password', identifier: { type: 'm.id.user', user: who }, password: PASSWORDS[who] }) })).json()).access_token;
  browser = await chromium.launch();

  // Who is signed in to the old one needs no password here, until they have used it here.
  const felix = await sessionOf('felix=cat');
  assert.equal((await post('moved', { token: 'made-up', app: 'Test' })).status, 401, "nobody's session");
  assert.equal((await post('moved', { token, app: 'Test' })).status, 401, "the importer's own token is nobody's");
  const came = await post('moved', { token: felix, app: 'Test' });
  assert.equal(came.status, 200, 'their session there opens this');
  const cookie = came.headers.getSetCookie()[0].split(';')[0];
  const mine = async () => (await fetch(`${server.origin}/api/v1/auth/me`, { headers: { cookie } })).json();
  assert.deepEqual([(await mine()).name, (await mine()).was, (await mine()).confirmed], ['@felix_cat:cats.test', `@felix=cat:${DOMAIN}`, false], 'as themselves, but not as if they had given their password');
  assert.equal((await post('password', { password: 'a-brand-new-password' }, cookie)).status, 403, 'so it changes no password');
  assert.equal((await post('step-up', { password: 'wrong' }, cookie)).status, 401);
  assert.equal((await post('step-up', { password: PASSWORDS['felix=cat'] }, cookie)).status, 204, 'the one from there confirms them');
  assert.equal((await mine()).confirmed, true);
  assert.equal((await post('moved', { token: felix, app: 'Test' })).status, 401, 'from then on a session from there opens nothing');

  // In a browser that has the old app: signed in at once, and what it left there comes along by itself.
  // Who hasn't seen the welcome guide and is in no Space is shown it, which would be in the way here.
  server.sql('update accounts set welcomed = true');
  const luna = await (await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'dark' })).newPage();
  luna.setDefaultTimeout(15_000);
  await luna.goto(`${server.origin}/healthz`);
  await luna.evaluate((mine) => localStorage.setItem('nekous_access_token', mine), await sessionOf('luna'));
  await luna.goto(server.origin);
  await luna.getByText("You're signed in, as you were in the old Purrlor.").waitFor();
  await luna.getByRole('heading', { name: 'Bring your messages along' }).waitFor();
  assert.equal(await luna.getByRole('link', { name: 'Bring them over' }).getAttribute('href'), '/old/?move');
  if (process.env.SHOTS) await luna.screenshot({ path: join(process.env.SHOTS, 'import-came-along.png') });
  await luna.getByRole('button', { name: 'You and your settings' }).click();
  assert.equal(await luna.getByRole('link', { name: 'The old Purrlor' }).getAttribute('href'), '/old/');
  // As `handOver` in apps/web/src/app/oldVersion.ts does.
  const leave = (by, text) => luna.evaluate(async ([by, text]) => {
    const words = new TextEncoder().encode(JSON.stringify({ id: crypto.randomUUID(), from: 'purr.test', at: Date.now(), talks: [{ name: 'Mochi', dm: true, people: ['Mochi'], messages: [{ at: Date.now(), by: 'Mochi', text }] }] }));
    const size = new DataView(new ArrayBuffer(4));
    size.setUint32(0, words.length);
    const db = await new Promise((done) => {
      const asked = indexedDB.open('purrlor-move', 1);
      asked.onupgradeneeded = () => asked.result.createObjectStore('files');
      asked.onsuccess = () => done(asked.result);
    });
    const write = db.transaction('files', 'readwrite');
    write.objectStore('files').put({ blob: new Blob(['purrlor messages 1\n', size, words]), by }, 'moved');
    await new Promise((done) => (write.oncomplete = done));
    db.close();
  }, [by, text]);
  const left = () => luna.evaluate(async () => (await indexedDB.databases()).some((one) => one.name === 'purrlor-move'));
  await leave(`@luna:${DOMAIN}`, 'psst, under the sofa');
  await luna.goto(`${server.origin}/old-messages`);
  await luna.getByText('All your old messages are here.', { exact: true }).waitFor();
  await luna.locator('.channel.dm button', { hasText: 'Mochi' }).click();
  await luna.locator('.piece', { hasText: 'psst, under the sofa' }).waitFor();
  await luna.waitForFunction(async () => !(await indexedDB.databases()).some((one) => one.name === 'purrlor-move'));
  // Someone else's, in the same browser.
  await leave(`@mochi:${DOMAIN}`, 'not for luna');
  await luna.goto(server.origin);
  await luna.getByText(`@mochi:${DOMAIN} moved their messages in this browser. Are they yours?`).waitFor();
  assert.equal(await luna.getByRole('heading', { name: 'Bring your messages along' }).count(), 0, 'they have theirs');
  await luna.getByRole('button', { name: 'No, delete them' }).click();
  await luna.waitForFunction(async () => !(await indexedDB.databases()).some((one) => one.name === 'purrlor-move'));
  assert.equal(await left(), false);
  same("select a.name, count(*) from old_messages o join accounts a on a.id = o.account group by 1", ['luna|2'], 'the list and one piece');
  // Who signs out stays out.
  await luna.context().clearCookies();
  await luna.evaluate(async () => { for (const one of await indexedDB.databases()) indexedDB.deleteDatabase(one.name); });
  await luna.goto(server.origin);
  await luna.getByLabel('Password', { exact: true }).waitFor();
  await luna.context().close();
  told('who is signed in there is signed in here, and what they left in the browser comes along');

  // Signing in and looking around is nothing that an import takes away.
  await server.down();
  const looked = bring();
  assert(looked.fine, looked.said);
  await server.up();
  server.sql('update accounts set welcomed = true');
  told('and imported once more after that');

  const hook = (secret) => fetch(`${server.origin}/api/webhooks/${encodeURIComponent(there.general)}/w1/${secret}`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ content: 'Build 43 passed' }) });
  assert.equal((await hook('wrong')).status, 404);
  assert.equal((await hook('hook-secret')).status, 204, 'the address a webhook had goes on working');
  same("select c.name, w.name, m.text from messages m join channels c on c.id = m.channel join webhooks w on w.channel = c.id where m.text like 'Build 43%'", ['general|Builds|Build 43 passed'], 'and it writes where it did');

  const signIn = (who, password) => fetch(`${server.origin}/api/v1/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ name: who, password, app: 'Test' }) });
  assert.equal((await signIn('luna', 'wrong')).status, 401, 'a wrong password');
  assert.equal((await signIn('luna', PASSWORDS.luna)).status, 200, 'the old password, though it is short');
  assert.equal((await signIn('felix=cat', PASSWORDS['felix=cat'])).status, 200, 'by the name it was there');
  assert.equal((await signIn(`@mochi:${DOMAIN}`, PASSWORDS.mochi)).status, 200, 'or by the whole name');
  assert.equal((await signIn('ghost', PASSWORDS.ghost)).status, 401, 'an account that was closed stays closed');
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'dark' })).newPage();
  const wrong = [];
  page.on('pageerror', (error) => wrong.push(error.message));
  page.setDefaultTimeout(10_000);
  await page.goto(server.origin);
  await page.getByLabel('Name', { exact: true }).fill('mochi');
  await page.getByLabel('Password', { exact: true }).fill(PASSWORDS.mochi);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('navigation', { name: 'Spaces' }).getByRole('button', { name: 'Cat Café' }).click();
  await page.getByText('We have').waitFor();
  await page.getByText('general', { exact: true }).first().click();
  await page.getByRole('button', { name: 'I\'m 18 or older, continue' }).click();
  await page.locator('.line', { hasText: 'Nap?' }).getByText('2 people voted').waitFor();
  await page.mouse.move(680, 400);
  for (let tries = 0; tries < 40 && !(await page.locator('.line .text', { hasText: 'Hello @Moon' }).isVisible()); tries++) {
    await page.mouse.wheel(0, -400);
    await page.waitForTimeout(50);
  }
  await page.locator('.line .text', { hasText: 'Hello @Moon' }).waitFor();
  const shot = (what) => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `import-${what}.png`) });
  await page.waitForTimeout(500);
  await shot('chat');
  for (const [address, text] of [['/u/mochi', 'My very first post'], ['/watch', 'Many colours'], ['/everyone', 'My very first post']]) {
    await page.goto(server.origin + address);
    await page.getByText(text).first().waitFor();
    // An emote in the words of a page, which no list of emotes has.
    if (address === '/u/mochi') await page.locator('.themed .emote img[alt=":leaf:"]').first().waitFor();
    await page.waitForTimeout(500);
    await shot(address.slice(1).replace('/', '-'));
  }
  // What points at the old address leads here: an installed app looks at this, and people shared these.
  assert.match(await (await fetch(`${server.origin}/config.json`)).text(), /^\{.*"homeserver"/, 'the old apps open this server');
  // Also those to one thing on someone's page. What didn't come along leads to the page.
  const leads = async (address) => (await fetch(server.origin + address, { redirect: 'manual' })).headers.get('location');
  for (const [address, now] of [['/@mochi/music/m/1', /^\/u\/mochi\/music\/[0-9a-f]{16}$/], ['/@mochi/music/m', /^\/u\/mochi\/music-album\/[0-9a-f]{16}$/], ['/@mochi/art/x', /^\/u\/mochi\/art-album\/[0-9a-f]{16}$/], ['/@mochi/music/m/9', /^\/u\/mochi\/music-album\/[0-9a-f]{16}$/], [`/@mochi:${DOMAIN}/art/x/2`, /^\/u\/mochi\/art\/[0-9a-f]{16}$/],
    ['/@mochi/video/videovideovideo1', /^\/p\/[-0-9a-f]{36}$/], ['/@mochi/commissions/t', /^\/u\/mochi\/commissions\/Icon$/], ['/@mochi/art/gone', /^\/u\/mochi$/], ['/@mochi/live/0123456789abcdef', /^\/u\/mochi$/]]) assert.match(await leads(address), now, address);
  assert.notEqual(await leads('/@mochi/art/x/2'), await leads('/@mochi/art/x'), 'each picture');
  await page.goto(`${server.origin}/@mochi/music/m/1`);
  await page.locator('.tracks li[data-linked]', { hasText: 'Purr' }).waitFor();
  for (const [address, now, text] of [[`/@mochi:${DOMAIN}`, /\/u\/mochi$/, 'Mochi the Cat'], ['/@mochi', /\/u\/mochi$/, 'Mochi the Cat'], [`/@mochi/post/${there.post}`, /\/p\/[-0-9a-f]{36}$/, 'My very first post'], [`/?${new URLSearchParams({ invite: there.space, via: DOMAIN })}`, /\/invite\/[-0-9a-f]{36}$/, 'Cat Café']]) {
    await page.goto(server.origin + address);
    await page.waitForURL(now);
    await page.getByText(text).first().waitFor();
    await page.waitForTimeout(500);
    await shot(`from-${address.slice(1, 7).replace(/\W/g, '')}${now.source.length}`);
  }
  assert.deepEqual(wrong, []);
  told('someone from there signs in, and sees it all');

  // With the old server gone, those who came already don't miss it.
  stop(name);
  assert.equal((await signIn('luna', PASSWORDS.luna)).status, 200, 'known here now');
  assert.equal((await signIn('nova', PASSWORDS.nova)).status, 502, 'and it says so if it can\'t ask');
  await server.down();
  told('done');
} catch (error) {
  for (const page of browser?.contexts().flatMap((context) => context.pages()) ?? []) if (process.env.SHOTS) await page.screenshot({ path: join(process.env.SHOTS, 'import-failed.png') });
  throw error;
} finally {
  await browser?.close();
  await server?.drop();
  drop(name, name);
  execFileSync('rm', ['-rf', folder]);
}
