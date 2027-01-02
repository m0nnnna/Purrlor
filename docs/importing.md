# Moving from the Purrlor before this one

The rebuilt Purrlor (`crates/`) doesn't speak Matrix. `purrlor-server import` brings over what the old server holds, and
`crates/deploy/import.sh` does everything around it. The old server is only ever read, and out of a copy.

## Doing it

1. On the old server: `sudo purrlor backup`. It stops for a second or two and writes `backups/purrlor-….tar.gz`.
2. Set the new one up (`crates/deploy/setup.sh`), with the address people open as its name. That needn't be the old
   `MATRIX_SERVER_NAME`: `@mochi:matrix.purr.example` becomes `@mochi:purr.example`, everywhere it stands. The old name goes into
   `.env` as `PURRLOR_OLD_NAME`, for old links and for signing in the first time. **The first admin it asks for needs a name that nobody
   has on the old server**, yours neither: your account comes along by itself, and step 4 makes it an admin.
3. `./import.sh /path/to/purrlor-….tar.gz`. It says how much there was of everything, how much is here, and why the
   rest isn't. If the numbers don't add up, it says so and fails. At its end it takes over some settings of the old server
   and names the others that were set there.
4. `docker compose up -d`, and `docker compose exec purrlor purrlor-server admin <name>` for whoever ran the old one.

**It can be repeated** with a newer backup, for a trial and then for real. The same message, person or Space gets the
same ID every time, and what an earlier run brought is replaced. Files that are here already aren't fetched again. If
people have used the new server meanwhile, it stops and says what would be lost: what they wrote and changed in the Spaces that
came along, and of everyone who came along their posts with the comments and likes, profile, page and guestbook, follows, status text,
saved messages, reminders, choices in the settings, commissions, emotes for everyone, and what moderators did about reports.
`./import.sh <backup> again` does it all the same. These stay, whatever the backup says: passwords and second steps set here,
old messages people brought themselves, **whom they blocked here**, and that a page is **off** for people who aren't signed in if its
owner switched it off here. A block that came along and was undone here comes back. An account that was closed here stays closed, but
what it had on the old server is here again: close it there too. Signing in and looking around is no use in this sense.

**Never `again` after the switch.** From then on people write here only, and nothing brings back what it takes away. With
`PURRLOR_OLD_APP=on`, which [switching.md](switching.md) sets on that day, the importer refuses once anyone has done anything here.

Everything is written in one go. If it fails halfway, the server is as it was. **It fails whenever the old server refuses something** or
answers with what can't be read: only an answer that means "this was never set" is taken for nothing there, and only for what
may not be set (`May` in `crates/server/src/import/old.rs`). Files that it doesn't have any more are counted as lost. A file that something
shows, but that nobody asked for, makes the numbers not add up.

The order to do it in on a server that people use, and the way back: [switching.md](switching.md).

### If a name is taken

It stops if somebody made an account here with a name that belongs to someone of the old server, and says which: they must not get what is
somebody else's. Mostly that is the first admin of step 2. If that account has done nothing yet, take it away and import then; this fails,
and changes nothing, if it owns a Space (in `crates/deploy`, twice the name):

```
docker compose exec postgres psql -U postgres -1 -v ON_ERROR_STOP=1 \
  -c "delete from server_audit where by = (select id from accounts where name = 'mochi') or about = (select id from accounts where name = 'mochi')" \
  -c "delete from accounts where name = 'mochi'"
```

What an account has written in chats stays under its name, so for one that was really used that is no way out. Then people have used this
server already, and it can only be brought to an empty one.

## What people notice

- **They sign in with the name and password they had.** The first time, the new server asks the copy of the old one
  whether it is right, and then keeps it itself in its own way. So the copy (`old` in `compose.yml`) has to stay for as
  long as people may still come; 90 days is a good while. After that, take `PURRLOR_OLD_SERVER` and `old` in
  `COMPOSE_PROFILES` out of `.env`, and delete the volume. Whoever comes later needs a new password from an admin.
- **Links they shared** go on working: to their page, to a post, to one song, album, picture, video or kind of commission on their
  page, and to join a public Space (it has an invite for them,
  which its managers can delete). `crates/server/src/before.rs` knows them, and the importer notes in `old_links` what each thing is called here.
  If the thing itself didn't come along, and for live streams, which don't, the link leads to the person's page.
- Second steps don't come along. The new app offers one again.
- **Sessions** do in one case: if the old app had the same address, whoever is signed in there is signed in here the first time they come
  (`POST /api/v1/auth/moved`), until they have used their password here once.
- **DMs and encrypted messages** can't be brought over by any server. The old app has **Move my messages** in its
  settings, for which people need the old app and their keys. If it stays at `/old/` of the same address, that takes one button and no file, and has
  time for as long as it stays. See below.

## What comes along

| | |
|---|---|
| Accounts | name, display name, bio, colour, their own words for “typing”, picture, banner and page, with its look, song, music, galleries, lists of videos, friends, Spaces, guestbook and commissions with their prices, queue, who agreed to be named and who waits for them, and the draft of a page that they were still building. The owner is asked to look it over in the new editor. A name with characters that names can't have here gets others, which the importer lists; both work for signing in. Closed accounts keep their name, and nobody can sign in to them |
| Spaces | name, topic, picture, members with nicknames, bans, blocked words, emotes and stickers, the news and who has seen it, and the order each person had them in. Its owner is who made it, or else the highest there. What a public Space's feed showed to people who weren't in it, it goes on showing to people who are signed in, and who followed it follows it |
| Roles | the levels become Moderator and Admin and the Space's own roles, each allowed what its level was. Someone who was invited to a private channel and hadn't answered is let into it; whoever was invited to a Space still is, under Notifications |
| Channels | order, categories, topics, pictures, slowmode, NSFW, no players, who can see and write. Someone let into a private channel gets a role for it |
| Messages | with their date, author, edits and what they said before, replies, threads, reactions, pins, polls with votes, mentions, files and voice messages |
| Posts | with pictures, likes, content warnings, who is in them, comments and their likes, reposts, and who can see them; the one pinned to a profile; private posts; videos with their views, those only for people who are signed in too. What was written with a repost of a comment, or with one of a Space's post outside of it, comes without what it was about |
| Reports to a Space's moderators | open ones as open, and settled ones with who did what and when. Not those by people of other servers |
| Reports to the admins of the server | all as open ones, under Server admin, since the old one didn't note what came of them. Those that the Space's moderators have as well are there once, and whole channels and Spaces can't be reported here |
| The status text | beside one's name |
| Pages for people who aren't signed in | who switched theirs on, and whom an admin hid. A page that an admin kept off is off, but its owner can switch it on here |
| Who follows and blocks whom | among the people of this server |
| Webhooks | with their secrets, so what posts to one goes on doing so at the address it has, as long as the new server is at the old app's address |
| Saved messages | those of messages that came along: not of encrypted rooms |
| The picture behind the feeds | and how dim it is |
| How links show | with players, as cards or plain, and whether links in encrypted chats may be looked up |
| Whether someone has seen the welcome guide | |
| What to be told of | how much each person heard of each Space and channel, also where they never chose: then it was everything, or what another Matrix app had told the old server. Channels they left, which one can't do here, are silent. Keywords, the switches for likes and comments, and muted posts. The list of what was told before isn't brought |
| Reminders | the same as saved messages. Those whose time is past are told of once |
| Calendars | events, who goes and who is interested, and the messages that told of them |
| Emotes for the whole server | with who shared them and what an admin hid. Of two with one name, the later one gets a number |
| Badges | and who has them |
| Bug reports | with what was done about them, and what one can report bugs of (`BUG_PROJECTS`) |

**Email addresses stay behind**, and so does the mail server that sent codes: the old server only lists addresses while it has one. An admin can give
someone theirs with `purrlor user email <name> <address>`; nothing but the lists of people uses it.

**Texts look as they did.** The old app read its marks a little otherwise: none within others, no `\`, `__` was nothing, and code could
begin in the middle of a line. Where this one would show something else, the importer writes the text so that it doesn't
(`say.rs`). Headings, lists, quotes and lines across stay as they were written. A role that was mentioned as "@Moderators" is "@Moderator" here.

**Nothing of other servers comes along**: not their Spaces, nor their people, posts, comments and likes, nor who follows, blocks or
banned them. Their names are other ones once they have moved, so everyone finds each other anew, by themselves if both use the same relay
(`docs/server.md`). What they wrote in channels of Spaces here stays, under the name they had, or conversations would have holes.
**A ban of someone on another server has to be made again.** Pictures they sent come along if the old server had kept a copy, which it
only does of what someone here looked at lately; the importer counts the rest.

**What stays behind**, each counted in what the importer prints: encrypted messages and DMs, second
hearts from one person, reactions that are neither an emoji nor an emote, reposts of what is gone, and
stories, streams and replays, which last days at most, files an admin took down, votes that were changed or came too late, badges and parts of
pages that can't be like that here, people who were muted in a Space or channel by another Matrix app, and what was cut because it is longer than there is room for here ("texts cut short"). Also reposts without a word of their own that the new
Purrlor has no such thing for: of a comment, since only posts can be reposted, and of what was posted in a Space, outside of it, since
here that stays in there. **Channels that were taken out of their Space** are counted with the DMs: nobody saw them in the Space any more, and whoever is
still in one brings its messages along themselves.

**Not counted, and not brought**: which emotes one used last, which stories one has seen, whether one DM is louder than the others, and the token server's `audit.log`, which stays in the backup.

**Kept for later** in the table `old_data`: what people without an account
here wrote in guestbooks, every page as it was, and the one someone was changing and hadn't published, with their files. They are in
`from-before.json` of what each person can download of themselves.

The old server shows nobody what is said by people they block, so each room is read as someone in it who blocks nobody there, or else as several whose
views are put together (`World::readers`). If everyone in a room blocks the same person, that they said something can't be known.

Levels below zero (people muted in one channel) and accounts that ran the old server are named in the log or left to the
admin: nobody becomes an admin of the new server by themselves.

## Move my messages

On the old server, set `PURRLOR_MOVING=on` in its `.env` and run `sudo purrlor restart web`, or nobody sees the button (`docker compose restart` wouldn't read it). Then,
in the old app: Account Settings → Your data → **Move my messages**. It reads what the
person can open and the importer doesn't bring, others' messages too, and saves it in one file, with the pictures and files if they want. In the
new app: settings → Messages → **Open the file**. It is encrypted there and kept as that person's own copy, to read
under Old messages in the list of DMs. Nobody else gets anything from it, and it can't be written in.

**What is in it:** the messages as they read now, with their date, who wrote them, files, what each answers in one line, and since 2027-01-01 reactions with
who reacted, and how many voted for what in polls. What was written in a thread stands among the others, as an answer to what the thread is about. **What
isn't:** what a message said before it was edited, pins, who has read it, and the pictures of custom emotes, whose names stand there instead.

What it reads (`roomsToMove`): in full, whether encrypted or not, every room that no Space of this server has as its channel. Those are DMs, whoever
began them, groups, channels that were taken out of their Space, and the channels of other servers' Spaces. Of the channels that the importer brings,
only what is encrypted. Feeds, rooms for reports and the chats of streams are left out. **Some channels can come twice**, once in their Space
and once among someone's old messages: if the person is in the channel but not in its Space, the old app asks that Space what is in it, and
where it doesn't answer, as private ones don't, or its ID doesn't say which server it is of (room version 12), the channel is read in full
rather than lost.

**Without a file**, if the old one is at `/old/` of the new one's address (`docs/switching.md`): the same button, in the strip on top, leaves the
same bytes in the browser (IndexedDB `purrlor-move`, with whose they are) and goes to the new Purrlor, which brings them in and deletes
them there. If they are of someone else than who is signed in, it asks first. `handOver` in `apps/web/src/app/oldVersion.ts` and
`bringMoved` in `page.js` are the two ends.

The file itself isn't encrypted, which the old app says; it should be deleted afterwards. If bringing it stops
halfway, opening the same file again goes on from there.

**Doing it again** later, with a new file or without one, adds what is new and leaves one copy of each message: what was written or
could be unlocked since, files that were left out or lost before, and what a message says now if it was edited. What is gone from
the old one stays. Copies that an earlier version of this left beside each other become one when their conversation is brought again, and
not before. A conversation is known by its room (`room` in the index, since 2027-01-01), or else by its name or people together
with the moment its first message was sent; a message by the millisecond it was sent in, with what it says
or whether it is one's own (`old_merge` in `crates/core/src/old.rs`).

It is written by `apps/web/src/matrix/moveMessages.ts` and read by `bring` in `crates/app/web/page.js`: the line
`purrlor messages 1`, four bytes with the length of the index (big-endian), the index as JSON, and the files one after
the other. Whoever changes one has to change the other. `crates/dev/screens.mjs old` and `your-data.spec.ts` test them.

## What was kept in the browser

The old app kept some choices in the browser and not in the account. The new one is at the same address, so it reads them there, once, when
someone signs in, and only where nothing was chosen in the new one yet (`oldChoices` in `crates/app/web/page.js`):

- How messages sound: the sound, how loud, and when
- For calls: microphone and speakers, echo, noise and even loudness, how loud everyone is, the keys to talk, mute and deafen, whether a shared screen has the
  computer's sound, and how loud things are that people watch and listen to together
- The line of news along the bottom, effects and how close together things are, one's own CSS (offered under "Your own look", and not put on by itself)
- Shuffle and repeat of the music player, falling things on people's pages, whether the list of members is open, whether errors are told to the server
- Channels that were opened in spite of being marked NSFW, and categories that were folded
- Notifications, if they were on in that browser and it still allows them

**What starts fresh:** topics one had put away (the new app has no banner for them), which reminders of events were shown (they are the server's now), and how loud shared screens
were (that is for each person now). The volume of a person in a call was never kept there. The old desktop app and the old Android app each kept these things in
a window of their own, which the new ones can't read: in those, all of it starts fresh.

## By hand

```
PURRLOR_OLD_SERVER=http://127.0.0.1:8008 PURRLOR_OLD_TOKEN=… purrlor-server import people.txt [kept] [again]
```

`people.txt` has the full name of everyone with an account, one in a line. `kept` is a folder with what the token
server kept in its own: `watch-views.json`, `hidden-pages.txt`, `public-off.txt`, `blocked-media.txt`, `bug-reports.jsonl` and
`bug-projects.txt` (names with commas or spaces between them, as in `BUG_PROJECTS`), those that are there. The token is of an application service that
may act as anyone there; `import.sh` registers one on the copy and takes it away again. The server itself must be
stopped meanwhile.

`crates/dev/import.mjs` fills a real old server with some of everything, imports it twice, compares, and signs in, by password and as
someone who still is signed in over there. `crates/dev/switch.mjs` is the whole day of the switch, with both versions at one address.
