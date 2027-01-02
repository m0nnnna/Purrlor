# The Purrlor protocol, version 1

What the rebuilt apps and servers say to each other: one protocol for apps and one for other
Purrlor servers, built from the same parts. It replaces Matrix. The plan is the Claude Docs doc
"Purrlor: the Rust rebuild"; this is task R3 of its milestone 0, and `purrlor-server` and
`purrlor-core` are built from it. Where the code and this page disagree, fix one of them in the same
change.

**What runs** (milestone 1, R7 to R13 and videos and stories from R15, 2026-12-29): signing in, second steps and devices; Space and account
logs, batches, snapshots, opening channels, history and badges; Spaces, channels, categories, roles,
channel rules, invites, timeouts, kicks, bans and the audit log; and sending, editing, deleting and reading
messages, with slowmode; uploads and media, custom emotes, link embeds and search; mentions, notifications and push; calls; and
encrypted DMs, posts and feeds, videos and stories. The types are in
`crates/protocol`. The rest of this page is still only a design.

## The rules everything follows from

1. **Every object has one home server, and its word is final.** Nothing is merged between servers.
2. **Changes are numbered.** An app says the last number it has and gets what it missed.
3. **Permissions are decided in one place**, the home server, by one function (`can`).
4. **The server does the counting and sorting**: unread counts, feeds, search, view counts.
5. **Sending twice is harmless.** The app makes the ID, so a retry can't make a second message.
6. **A problem in one log never resets another.** There is no "start over" for the whole app.

## Names and IDs

| Thing | Looks like | Made by |
|---|---|---|
| Server | `purr.example` (its domain) | its admin |
| Person | `@mochi:purr.example` | sign-up; never reused after deletion |
| Space, channel, message, post, video | a UUIDv7 | the app that creates it |
| Global reference | `purr.example/<id>` | home server + ID |
| Media | `purr.example/<BLAKE3 of the file>` | the server that took the upload |

The time inside a UUIDv7 comes from the app's clock, so it is **never** used for order or shown as
the time. Order is the log number, and the time shown is the home server's.

A create with an ID that already exists returns the existing object if the same person made it with
the same content, and `conflict` otherwise.

## Logs

A log is a list of changes to one thing, numbered 1, 2, 3 with no holes, kept by its home server.

| Log | Holds | Who follows it |
|---|---|---|
| Space | channels, roles, members, settings, and every channel's messages, edits, reactions and pins | its members |
| DM, which is a kind of Space | its people, encrypted messages | the people in it |
| Account | your Spaces and DMs, read markers, settings, notifications, devices, follows | your own devices |
| Public | one person's public profile, posts, videos, stories and streams | servers with followers of theirs |

An event:

```json
{ "n": 48213, "at": 1798531200123, "by": "@mochi:purr.example", "in": "<channel id>",
  "kind": "message.new", "data": { } }
```

`n` is the number, `at` the home server's time in milliseconds, `in` the channel (absent when it is
about the Space itself). An event is stored in the same database transaction as the change it
describes, so there is never one without the other. The transaction takes a lock on the log's row to
get its number, which puts one Space's writes in line and leaves other Spaces alone.

### Batches say what they cover

Not everyone sees every event. A person may not be allowed in a channel, or may simply not have it
open. So events travel in batches that name the range they cover:

```json
{ "t": "batch", "log": "s/<space id>", "epoch": 1, "from": 48201, "to": 48213, "events": [ ],
  "counts": { "<channel id>": { "unread": 7, "mentions": 1, "read": 48190, "last": 48212 } } }
```

- An app takes a batch only if `from` is the number after the last one it has. If it is higher,
  something was missed, and the app asks again from its own number. If `to` is one it already has, it
  drops the batch.
- Events the person may not see are **left out without a mark**. The range still covers them, so
  they don't look like a gap. This does tell a member that something happened somewhere they can't
  see, and nothing else about it. That is accepted.
- Messages in a channel the app hasn't opened are left out too, and show up in `counts`. Changes to
  the Space itself (channels, roles, members, settings) are always sent.

### Catching up

The server keeps events for 30 days. When an app reconnects it sends its number for each log, and for
each log it gets one of:

- **a batch** from there to now, if that is 1,000 events or fewer and none of them changed the Space's roles
  or channels, or this person's own roles;
- **a snapshot**: the Space as it is now (channels, roles, the person's own membership, counts), with
  the number it is true at. The app replaces that log's data and keeps the messages it has, which it
  joins up when a channel is opened.

Current state and messages live in their own tables, so dropping old events loses nothing. An empty
batch (`from` one more than `to`) says the app has missed nothing.

### Opening a channel

```json
{ "t": "open", "id": 12, "space": "<id>", "channel": "<id>", "have": 48190 }
```

`have` is the last number up to which the app holds this channel without holes (0 for none). The
answer holds everything in the channel after it, or, if that is over 200 events, the newest 50
messages and `"joined": false`: the app then shows those and pages back with `history` as the person
scrolls. After that, the channel's events come in batches until `close`. An app may have 20 channels
open at once. From its own store it can draw a channel before the answer arrives.

The answer (`opened`) holds messages as they are now, not events, and says with `at` up to which number
it is true. `pins` is how many are pinned in it, except in channels of other servers. Long ones are cut to fit a frame. Only the answer to the **last** `open` of a channel makes it
live: one closed and opened again in between has a stretch the server didn't send.

`history` takes a channel and `before`, `after` or `around` a number (`after` and `around` go before
`before`). The answer is up to 50 messages, oldest first, with `start` (nothing comes before these) and `end`
(nothing comes after). `around` gives the message with that number and about as many on each side. Edits and
deletions are already applied to what it returns, and so are reactions, pins and votes.

An app that opens a channel in the middle keeps those pages apart from its stored messages until the two
reach each other, and then stores them as one stretch.

### When permissions change

The server works out what a change to roles or channels means for each person, and sends them that instead
of the event itself. So nobody is told of a channel they can't see, or what it was renamed to since.

- **You can now see a channel:** `channel.changed`, with the channel as it is now, as for a new one.
- **You no longer can:** `channel.deleted`, as if it were. The app deletes what it stored of it.
- **A role is deleted:** `role.deleted`. The app also drops it from people and from channels' rules.
- **You leave or are removed:** `space.gone` in your account log. The app deletes the Space.

## The connection

One WebSocket, `wss://<server>/api/v1/live`, and HTTPS for files, sign-in and anything a signed-out
visitor may read. Frames are CBOR maps with text keys (the JSON here is for reading). The Rust types
in the shared crate are the definition. The public API for bots and web pages is the same shapes as
JSON.

```json
→ { "t": "hello", "protocol": 1, "app": "desktop 2.0.0", "features": [ ],
    "logs": { "a/<account id>": { "epoch": 1, "n": 9120 }, "s/<space id>": { "epoch": 1, "n": 48200 } } }
← { "t": "welcome", "protocol": 1, "session": "<id>", "features": [ ], "time": 1798531200123,
    "limits": { "message": 8000, "upload": 104857600 } }
← one batch or snapshot per log, the account's first
```

Before anyone signs in, `GET /api/v1/server` says whose server it is and what signing up takes: `{ "domain", "protocol", "sign_up",
"sign_up_code", "sign_up_email" }`. Without the last two a name and a password are enough.
`GET /api/v1/terms` gives its Terms of Service, `{ "html", "sample" }`: the page at `/terms.html` as it is in the file, and
whether nobody has written the server's own yet. An app shows what is inside `<main>` and must not trust any of it: ours
makes it anew from the elements it knows, with their words and links to `http`, `https` and `mailto`.

**Errors**: an app may tell its server what went wrong in it, signed in or not: `POST /api/v1/errors` `{ "message", "stack"?, "where"?, "version"? }`.
`where` is the kind of page, with no name or ID in it. The answer is always 204, also when it is more than is kept. `GET /api/v1/metrics` gives
the server's numbers in Prometheus's format to whoever has the token that `purrlor metrics prometheus` prints (`Authorization: Bearer`), and 404 to everyone else.

**Signing up** is `POST /api/v1/auth/sign-up` `{ "name", "password", "app", "code"?, "email"? }`. `code` is the one the admins give out, if they
want one (`signed_out` if it is wrong). Where an address has to be confirmed, the answer has no session but `{ "confirm": "<ticket>" }`, and a mail
with six digits is on its way; `POST /api/v1/auth/sign-up/confirm` `{ "confirm", "code", "app" }` makes the account. The ticket is good for 30 minutes,
five tries and one account. An address belongs to one account. Whoever asks for one that is taken gets the same answer, and the mail
says so to its owner. `home_offline` means that the mail couldn't be sent. Only the admins see addresses, and each person their own.

`GET /api/v1/auth/me` says among other things whether someone has seen the welcome guide (`welcomed`); `POST /api/v1/auth/welcomed` says that they have.

The session token goes in the first frame's `token` field, **not** in the address, where proxies log
it. Browsers use an `HttpOnly`, `Secure`, `SameSite=Strict` cookie instead, and the server checks the
`Origin` header.

**Requests** carry an `id` that the answer repeats:

```json
→ { "t": "do", "id": 31, "action": "message.send",
    "data": { "space": "<id>", "channel": "<id>", "message": "<uuid>", "text": "morning **all**", "reply": null } }
← { "t": "done", "id": 31, "log": "s/<space>", "n": 48214 }
← { "t": "error", "id": 31, "code": "forbidden" }
```

A sent message is drawn at once, greyed. It is confirmed by `done` or by its own event, whichever
comes first. Unsent ones wait in the app's store, in order per channel, and go out again after a
reconnect with the same ID. The server sends the events of what someone did before its `done`, so that
nothing looks undone in between.

`notify.level` and `security.seen` are actions too.

**Looking something up** that isn't kept on every device goes the same way: `{ "t": "get", "id": 32, "get":
"members", "data": { "space": "<id>" } }`, answered by `got`. There are `members` (500 a page), `invites`,
`invite` (which Space one leads to, before joining), `voice` (see [Voice](#voice)), `bans` and `audit` (100 a page, newest first). `media`,
`upload` (see [Media](#media)), `search` (see [Search](#search)), and `feed`, `post`, `comments`, `profile`, `people`,
`follows` and `activity` (see [Posts and feeds](#posts-and-feeds)) go this way too.

**Things that only matter now** are `now` frames: how many new posts there are in the feed on the screen and how much
happened to one's own, and later typing and who is online. They have
no number, aren't stored, and are lost if you are away. Who is **in** a voice channel is Space state
and is numbered, so nothing polls for it.

Pings go both ways every 25 seconds, and 60 seconds of silence closes the connection. A browser doesn't show
a page those pings, so an app that has heard nothing for 30 seconds may send `{ "t": "ping" }`, and gives the
server 10 seconds for its `pong`. An app
reconnects after 0.5 s, doubling to 30 s, with a random part so that a restarted server isn't hit by
everyone at once. A server closing for an update says so first (`going`, with how long to wait).

Any number of tabs and devices may be connected. The server queues nothing for them: it knows each
connection's number in each log and reads on from there, so a slow one gets fewer, larger batches. One
that can't take a frame in 30 seconds is dropped, and catches up from its numbers.

### Error codes

`bad_request`, `signed_out`, `step_up` (confirm it's you first), `needs_second` (the admin requires a
second step and you have none), `forbidden`, `not_found` (also for
things you may not know exist), `conflict`, `too_large`, `slow_down` (with `wait` in ms: ask again after that, on the same connection),
`home_offline`, `blocked_word` (with `word`: the Space doesn't allow it), `too_old` (update the app), `server_error` (with a reference for the logs).

## Messages

```json
{ "id": "<uuid>", "text": "look <:blep:9f…> at **this** @mochi:purr.example", "reply": "<id>",
  "mentions": { "people": ["@mochi:purr.example"], "roles": [], "everyone": false },
  "files": [{ "media": "purr.example/<hash>", "name": "cat.png", "type": "image/png",
              "size": 48211, "width": 800, "height": 600, "blur": "<blurhash>" }],
  "embeds": [], "edited": null }
```

- Text is Markdown source, up to 8,000 characters. The shared core parses it, so every app draws it
  the same. Raw HTML is text. It knows `**bold**`, `*italic*`, `~~struck~~`, `||spoiler||`, `` `code` ``, code
  blocks, `> quotes`, `- lists`, `[text](address)` and bare addresses, `http` and `https` only. A link whose
  text looks like another address shows its real one.
- The server works out `mentions` from the text (see [Mentions](#mentions)). It is left out when a message mentions nobody.
- `message.send` takes `files`: up to 10, each one the sender uploaded or can see already, and only with
  `message.files`. The server fills in type, size, shape and blur itself; a file's name and a video's width
  and height are the app's word, cut to length (names at 200 characters, sides at 16,384). A message with
  files may have no text.
- A **voice message** is a message with one file that has `voice { length, wave }`: its length in milliseconds, up to
  15 minutes, and how loud it is in up to 100 parts from 0 to 255. Both are the app's word. What is recorded in a
  browser begins like a video, so with `voice` the server calls its type `audio/…`. Without it an audio file is just that.
- A picture or a video with `spoiler` was **covered** by whoever sent it. Apps show a plate in its place and fetch nothing of it
  until someone presses to see it, which nobody is told. In a DM the mark is in the encrypted part. An older server drops it, and an
  older app shows the file. For a whole message there is [NSFW](#not-safe-for-work).
- **Forwarding** is an app sending the text and files again as a message of the person's own. Between a DM and a channel the app
  opens the files and sends them anew: encrypted for the DM, or not.
- `<:name:hash>` is a custom emote (see [Emotes](#emotes)). `<https://…>` is a link without an embed, and so
  is `[name](<https://…>)`. An app writes them like that when someone takes a preview out before sending.
- Files carry their size and shape, so a list never jumps when a picture loads.

Actions: `message.send`, `.edit`, `.delete`, `.unembed`, and those under
[What others do to a message](#what-others-do-to-a-message). A
deletion removes the text and files from the database, with the events that held them, and leaves a
marker. Edits keep the older texts
for moderators for 30 days (not built yet).

### What others do to a message

Reactions, a pin, votes and how much was answered are kept with the message, in `marks`, so a page of messages
has them all and nothing is asked for one by one:

```json
{ "reactions": [{ "what": "❤️", "by": ["@luna:purr.example"] }], "pinned": true,
  "replies": { "count": 4, "at": 1767052800000 },
  "poll": { "options": ["bed", "box"], "most": 1, "hidden": false, "ended": false, "votes": [["@luna:purr.example"], []] } }
```

Each is an event of the message's channel, and raises the message's `changed`. `Message::follow` in
`protocol/src/marks.rs` says what such an event makes of a message. The server, the core and a server with a copy
all use it, so they can't come to disagree. An event that isn't newer than the message changes nothing.

- **Reactions:** `message.react { message, what, on }`, with `message.react`. `what` is one emoji, or a custom emote of
  the Space as `:name:`. Someone's own can always be taken back. At most 20 different ones, and 1,000 reactions
  and votes together.
- **One message:** `get message { space, channel, message }` answers `messages` with that one, also an answer in a
  thread, for who can see it: what an app goes by when a report or a list points at something it doesn't hold.
- **What it said before:** an edited message's earlier texts are kept: the first and the newest 50 after it. `get versions { space,
  channel, message }` answers `versions { versions: [{ text, at }] }`, oldest first, the last being what it says now, for whoever
  can read the message. `at` is 0 when that isn't known. They go when the message is deleted. Of a DM the server knows none: an app
  has those that it saw itself.
- **What someone does:** a message that begins with `/me ` is one. It is drawn as the author's name and the rest. Everything else
  that people write with `/` is the app's own, and the server sees only what comes of it.
- **Pins:** `message.pin { message, pinned }`, with `message.pin`. 100 in a channel. `get pins { space, channel }` answers
  `messages`, newest first.
- **Saved messages:** `message.save { space, channel, message, saved }` puts a message on a list of one's own, or takes it off.
  It is the event `message.saved` of the account's log, and its snapshot has the IDs as `saved`. Nobody else is told. At
  most 1,000. `get saved { before? }` answers `saved { saved: [{ id, space, channel, at, message? }], more }`, last saved
  first. Without `message` it was deleted, the person can't see it any more, or it is in a Space of another server that
  this one has no copy of: then `get message` may have it. A DM's is encrypted as ever.
- **Reminders:** `reminder.set { message, space, channel, at }` has one reminded of a message at a time up to 400 days off, and sets
  that time anew if there is one. `reminder.drop { message }` takes it back. Both are of the account's log, whose snapshot has all of
  them as `reminders`, and nobody else is told. At most 200. At its time the server sends a notification (below) with the message's
  first words, if the person can still see it, and with no words for a DM. A reminder stays on the list until it is dropped. `get
  reminders {}` answers `saved` as above, soonest first, where `at` is when.
- **Threads:** a message sent with `thread` is an answer to that one, and isn't shown among the channel's. One level
  only. `get thread { space, channel, message, before? }` answers `thread { root, messages, more }`, a page of the newest
  before `before` with the oldest first, and `get threads { space, channel, before? }` the messages that have one,
  answered last first, where `before` is the last one's `replies.at`. An answer is an ordinary message in every other way: it
  counts as unread, mentions people and is searched. So an app marks a channel read up to its `last`, not to the
  last message it shows. A thread outlives the message it began with, but gets no new answers then.
- **Polls:** a message sent with `poll`; its text is the question. 2 to 20 options of up to 100 characters. `poll.vote {
  message, options }` with the numbers of what someone chooses, `most` at once, in place of what they chose before;
  with `message.react`. `poll.end { message }` by its author, or with `message.delete`. Everyone can see who voted for
  what. With `hidden`, an app shows no results before it has ended, though the server doesn't keep them back.
- In a **DM** all of this is there too, but for what it said before. Reactions, pins, votes and how much there is in a thread are
  what the server says: they aren't encrypted, and it could make them up. A server that takes threads and polls there says
  `dm-threads` among the `features` of its `welcome`; an older one answers them with `bad_request`, so apps don't offer them.
  - **Threads:** `thread` is said in the open, for the counts, and once more in the encrypted part, which is what readers go by. Only
    for an edited message without it there (an older app's) does the server's word count. Whoever was added to a group later gets
    from `get thread` and `get threads` only the answers written since; of a message from before, that it is there, who wrote it and when.
  - **Polls:** the question is the message's text, and `options`, `most` and `hidden` are in the encrypted part, as `poll`. Beside
    `secret` the server gets only that it is a poll: one of 20 empty options, `most` 20 (`Poll::sealed`), and takes no other. So
    it doesn't learn how many options there are, and can't check votes, which are numbers it reads. Readers do: what someone chose
    counts as nothing if it is more than `most` at once or an option that isn't there.
  - An app from before this shows an answer in a thread among the other messages, and a poll as its question.

### Not safe for work

A post (a video too), a comment and a message in a Space can be marked NSFW. Apps show a plate in its place, with
nothing of it in the page, until someone presses to see it. A video's title stays readable. A quote, a pin, a thread
or a search hit says "NSFW" instead of the text. Whoever wrote it sees it as it is, with the mark.

- **By its author:** `nsfw` in `message.send` and `post.create`, or `nsfw.mark { about, nsfw }` at any time, where `about` is
  as in a [report](#reports): `message`, `post` or `comment`.
- **With a warning:** `warning` in `post.create`, or `post.warning { post, text }`, is what the author warns of in their own words, one line of
  up to 200 characters. An app shows it on the plate. A post with one is always `nsfw` too, so that an app or a server that doesn't know
  of warnings covers it as well. Taking the words away (an empty `text`) leaves the mark, and taking the author's mark away takes the
  words along. Only posts have them.
- **By a moderator,** with the same action: who has `message.delete` in the Space, the server's admins for what is in no
  Space, and a post's author for the comments on it. It is noted in the audit log, `nsfw_forced` says so, and the
  author can't take it back. That goes also for what its author has marked already: then `nsfw_own` says that both have.
- **Taking it back:** `nsfw: false` from a moderator takes back the moderators' word first. What the author marked too
  stays marked, and is the author's to take back again. Of what only its author has marked a moderator takes back that.
- In a channel it is the event `message.nsfw { id, nsfw, forced, own }`, kept in the message's `marks`. Posts and comments
  have the same three fields, `nsfw`, `nsfw_forced` and `nsfw_own`. An older server doesn't say `own`, and takes
  back both at once.
- **For oneself:** `nsfw.mine { id, nsfw }` covers any of these for one person, on all their devices, and nobody else is
  told. It is an event of the account's log, and the snapshot has them all as `nsfw`. At most 5,000. This is the only one
  there is in a DM, where the server is told nothing about a message.
- A notification of something marked says so, or what its author warns of, instead of what it says. So does the card that
  other sites show for a link to it.

`post.hide { post, hidden }` is the step before deleting: a moderator, as above, takes someone else's post out of
everyone's sight. Only its author and those who could show it again still get it, with `hidden: true`. For all others it
is as if it weren't there: not in a feed, not by its link, not to people who aren't signed in, nor its files, and
not on other servers. The feed `hidden` lists what someone could show again. A message can't be hidden, since it is
already in the stores of people's devices: it can be marked or deleted.

An admin can also mark and hide a post of **another server** that is in no Space. That goes for their own server
only, stays when news of the post comes, and the other server isn't told.

### Words that can't be said

`space.words { words }`, with `space.manage`: up to 500 words or phrases. A message, a poll's options, a nickname, and
a post or comment in that Space that has one of them is refused with `blocked_word`, and the failure's `word` says
which. Capitals, accents and what stands between the words of a phrase don't matter, and only whole words count. Who may
delete messages may say them. `get words` answers those who may change them, and nobody else is told of the list.

### News

What everyone in a Space should know: one text of up to 10,000 characters. `news.write { space, text, tell? }`, with `news.edit`, changes it,
and without words takes it away. The Space's `news` is the time it was last written for everyone to see: with `tell`, or when
there was none before. So a small change leaves it as it is. `get news { space }` answers `news { news? }` with `{ text, at, by }`.

An app that opens a Space whose `news` is later than what the person has seen shows that first. Then it says so with `news.seen { space,
at }`, which is the event `news.seen` of the account's log and `news` among the `posts` of the Space's snapshot.

### Channels that are marked

`channel.change` also takes `nsfw`, for which an app asks whoever opens the channel first, once on each device, and `no_players`, with which
links show their picture there and nothing to play. Both are only for apps to go by: the server sends what is in such a
channel like any other.

`icon` there gives a channel a picture that was uploaded, and an empty one takes it away. It is in `Channel` as `icon`, and whoever
sees the channel may see it.

### Webhooks

An address at which something that isn't a person, such as GitHub or a monitor, writes into a channel:

```sh
curl -H 'Content-Type: application/json' -d '{"content": "Build 42 passed", "username": "GitHub"}' \
  https://purr.example/api/v1/webhooks/<webhook>/<secret>
```

It takes Discord's shape (`content`, and a `username` for this one message) or Slack's (`text`), so what posts to either works.
Nothing else of theirs is read. The answer is `204`, `400` for nothing to say, `413` for more than a message can hold,
`404` for a wrong address or secret alike, and `429` after 10 at once or 30 a minute.

- `webhook.create { space, channel, webhook, name, icon?, token }`, `webhook.change { …, name?, icon? }` and `webhook.delete`,
  with `channel.manage` there. The app draws the secret and sends only its SHA-256 as `token`, so nobody can read an address
  later, and the app shows it once. `get webhooks { space, channel }` answers those who may change them. A Space on another server has
  its webhooks there. Not in a DM: what comes in isn't encrypted.
- Its messages have `hook { id, name, icon? }`, and `by` is `~webhook:purr.example`, which can't be anyone's name. So nobody can edit
  them, and whoever may delete others' messages can delete them. Apps mark them, so that one named like a person isn't taken for one.
- They count as unread, and mention and ring nobody.
- A webhook of the old Purrlor goes on at the address it had: `/api/webhooks/<room>/<webhook>/<token>`.

### Reports

`report.create { report, about, reason, text }` tells those who look after a place of something in it: `about` is a
`message`, `post`, `comment`, `story`, `stream` or `person`. The server notes who wrote it, where, and what it says at that
moment, so an edit or a deletion doesn't take that away. In a DM the server can't read, so there `text` is what the
one who reports it says it was.

- What is in a Space goes to its members with `report.review`. The server's admins see all reports made here, and they are the
  only ones to see those about DMs, public posts, stories, streams and people.
- They get a notice (its `url` is `/s/<space>/reports` or `/reports`), with who and where but not what.
- `get reports { space?, done, before? }`, newest first. `report.close { space?, report, outcome }` with `deleted`,
  `removed`, `banned`, `nsfw`, `hidden` or `dismissed` notes what was done about it. Doing it is an action of its own.
- One person has one open report about the same thing.
- What is in a Space on another server is reported to that server. Anything else goes to one's own admins, because the
  other server may be what is complained about. Moderators on a third server find a report when they look, but get no notice.

### Embeds

After a message is stored, the server reads up to 3 of its links and adds what they show with a
`message.embeds` event, following [embeds.md](embeds.md)'s rules on what it may fetch and its kinds. The
message never waits for this. Links in code and spoilers, and ones written `<https://…>`, are left alone.

```json
{ "url": "https://…", "kind": "card", "site": "", "title": "", "description": "", "author": "", "handle": "",
  "color": "#rrggbb", "image": { "media": "purr.example/<hash>", "width": 600, "height": 315, "blur": "…" },
  "media": null, "player": { "provider": "youtube", "id": "…" }, "published": null, "sensitive": false }
```

- All text is plain text. Pictures, and linked video and sound files, are stored by the server, so a
  reader's app never contacts the linked site.
- A `player` is a provider from a fixed table and an ID. The app makes the frame's address from those alone
  (`player_address`), and loads it only when the person presses play. The page's `frame-src` lists exactly
  those sites.
- An edit reads the links again. `message.unembed { space, channel, message, url }`, for the sender only,
  removes one for good.
- A link is fetched once per message; nothing is cached. One that is being read when the server stops gets
  no embed until the message is edited.
- How much of it someone sees is their own choice, `previews.set { show, dms }` in their account's log, and in its state as
  `previews`: `show` is `all`, `cards` (a player is a picture that leads to the site) or `links` (nothing but the link).
- **In a DM** the server can't read the links. With `dms`, which is off at first, the writer's app asks its own server
  `get links.look { links }` (3 at most, `forbidden` without `dms`) before it sends the message, and waits up to 6 seconds for
  `{ "embeds" }`. Pictures are in it, as `data:` addresses of a JPEG, each of at most 40 KB and together of at most 56; the server
  keeps nothing of it. What plays and the writer's picture are left out, so a video is a card. The app puts them into what it
  encrypts, and leaves out pictures, the last first, if it is over 64 KB with them: a message takes no more. So that server learns
  the link, the linked site is asked by that server as for any embed, and nobody else learns anything. Whoever reads the message checks them
  (`carried` in `crates/protocol/src/media.rs`): only for links that are in the text, no address that would be asked for, and no
  picture of more than 1024 by 1024, which is read from the picture itself. A `message.embeds` about an encrypted message counts for nothing.
- **Before sending**, an app may show what the links will show, with the same question. For a message in a Space it says which
  (`get links.look { links, space }`): that needs no `dms`, only that the person is in that Space and that it isn't a DM, and nothing is needed for a post (`post: true`). An
  older server says `forbidden`, and then there is nothing to show. An app doesn't ask about an address that someone is still typing.

### Search

`get search { space, channel?, text, author?, files, links, before? }` answers `{ "hits": [{ "channel",
"message" }], "more" }`, newest first, 25 a page. The next page takes the last hit's `[at, id]` as `before`.

- Only channels the person can see **now** are looked in, by the same `can` as everything else. A named
  channel they can't see is `not_found`. Deleted messages and the older texts of edited ones are never found.
- A message matches if it holds **all** the words. From 3 letters up a word also matches the start of a
  longer one. No stemming, so it works alike for every language; in Chinese, Japanese, Thai, Lao, Burmese and
  Khmer each character counts as a word, and the characters of a word must be in a row.
- `author` is a full name. `files` keeps messages with files, `links` those with a link. There must be words,
  an author or a filter.
- Text of at most 200 characters and 8 words, a query that takes 3 seconds at most.

### Mentions

The server works these out when a message is stored or edited, from its words as the app draws them: never
inside code or a link, and not in the middle of a word, such as an email address.

| Written | Mentions |
|---|---|
| `@name`, or `@name:server` | that member |
| `@Role name` | everyone with that role; capitals don't matter |
| `@everyone`, `@everynyan`, `@room`, or the name of the Member role | everyone who can see the channel |

- Anyone who can write in a channel can mention a role. Everyone needs `mention.everyone` in that channel, and without it the words
  stay words.
- `@What someone is called` is written out by the app: it sends `@name` in its place, for a member by that name in the Space or on their
  profile (the longest that fits), unless an account or a role is called that, or two people are. So a message always says which account is meant, older servers
  understand it, and an app shows the mention with what they are called now.
- Only someone who can see the channel can be mentioned. Others aren't told, counted or listed.
- Where a role is called what a person is, the person is meant.
- A message mentions at most 25 people and 10 roles. No more than 100 `@` signs in a stretch of text are looked at.
- An edit works them out again and the counts follow, but **an edit never notifies**.
- **An answer is a mention of whoever it answers**, and a message with a word somebody listens for is one of them, for
  the counts and the notices below. Neither is in `mentions`: nobody else learns what someone listens for.

**Words someone listens for.** `hearing.set { hearing: { likes, comments, follows, words } }` keeps up to 30 words or
phrases of 50 characters, and whether likes (and reposts), comments (and answers to them) and new followers are told of;
all three are unless switched off. `get hearing` gives it back. A word counts whole, whatever its capitals, and `*` and
`?` stand for any letters and for one. One's home server looks for them, also in Spaces of other servers, and never in DMs.
- `mentions` holds full names, role IDs and whether everyone is meant. An app draws only those as chips.

**Behind one's feeds.** `feed.picture { picture?: { media, dim } }` keeps a picture that an app shows behind Following and
Everyone, and how much of its own background it lays over it, 0 to 90 percent. `get feed.picture` gives it back, on every
device. Nobody else is told of it or can fetch the file because of it. Everything else about how the app looks is kept on each
device, and the server never learns of it.

### Unread counts and notifications

The server keeps a marker per person per channel, moved by `read { channel, n }`. It only moves
forward, unless the person chooses "mark unread". Unread is the number of messages after it from other
people, and `mentions` those of them that mention the person (each shown up to 99+). The marker is in the
account log, so reading on one device clears the others. Nothing is stored per member for a mention of
everyone or of a role: a message says whom it is to, and counting looks at that.

**Levels.** Each Space and channel has a level: **all**, **mentions** or **nothing**. A channel follows its
Space unless it has its own. **Who has chosen nothing hears `all`**, in DMs as in Spaces of any size. `notify.level { space,
channel?, level? }` sets one, and no `level` takes the choice back: nothing is stored then, and an `all` somebody chose is stored as such. The account log carries it
(`notify.level`, and `levels` in its snapshot), so every device agrees. At `nothing` an app draws the channel
quietly and shows no count for it.

**One decision.** After a message is stored, and apart from sending it, the server decides once whom to
notify: members other than the sender who want it by their level and can see the channel.

1. A person with any app in use that shows this channel gets nothing.
2. With an app in use elsewhere, that app is told (a `notice` frame), and nothing is pushed.

   An app that lost its network counts as in use until the server notices, which can take a minute. So in both
   cases the server pings those connections, and if none answers within 5 seconds the message is pushed as in 3.
3. Otherwise every open app that can show notices is told, and a push waits 5 seconds. Before it is sent, the
   server checks again that the message is still there and unread, that the person can still see the channel and
   still wants to hear of it, and that nobody is using an app. An app that showed the notice says so
   (`shown`), and nothing is pushed to its session: never two notices for one message on one device.

A channel rings at most once in 30 seconds. What comes sooner is gathered into the next push ("3 new in …"),
and a notice says it is `quiet`: it takes the place of the last one without popping up again.

An app says how it is being used, after `welcome` and whenever that changes:

```json
→ { "t": "use", "active": true, "notices": true, "channel": "<id>" }
→ { "t": "shown", "message": "<id>" }
← { "t": "notice", "title": "mochi in #general · Cats", "body": "@luna are you there?",
    "url": "/s/<space>/<channel>", "tag": "<channel id>", "message": "<id>", "quiet": false }
```

`active` means its window is in front and someone touched it in the last 5 minutes; `here` (the desktop app) that someone
is at the computer, whichever window is in front, which says nothing about notices; `notices` that it can
show one; `channel` what is on its screen. A notice's text is plain text. `url` is a path on the app's own
screens, `tag` is the same for all of a channel's (a newer one takes its place), and a notice without
`message` isn't about a message. It calls people what an app would: in a Space told apart from everyone there, and in a DM or about a
post with the account behind it, `Luna Cat (@luna)`, since anyone may write one. What people are called in a Space is kept for a minute for
this, and so it may be old by that for a change on another server.

### The calendar

Each Space has one. Everyone in the Space sees all of it, also what is on in a channel they can't see: an app doesn't say then which
one. DMs have none.

```json
{ "id": "<id>", "title": "Film night", "text": "Bring a cushion", "start": 1798761600000, "end": 1798768800000, "channel": "<id>",
  "place": "", "party": { "url": "https://youtu.be/…", "listen": false }, "by": "@mochi:purr.example", "going": 2, "interested": 1,
  "mine": "going" }
```

- `event.create { space, event, plan, tell? }`, `event.change { space, event, plan }` and `event.delete { space, event }`, with
  `event.manage`. A plan is the first seven fields, of which `title` and `start` are needed. Without `end` it takes an hour. It is in
  a `channel` or at a `place`. With `party` something is played for everyone in a voice channel: a YouTube link, or one straight to a file.
- With `tell`, a channel, a message there says that it is planned: it rings nobody, and has the event's ID as `marks.event`. An app
  shows the event in its place, and its text once the event is gone.
- `event.answer { space, event, coming? }` says that one is `going` or `interested`, or neither. Anyone in the Space may. Leaving the
  Space takes it back. `get attending { space, event }` answers with the people of both, 500 at most.
- In the Space's log these are `event.changed` with the event as it is, `event.deleted`, and `event.answered { event, account, coming,
  going, interested }` with both numbers as they are then. `mine` is only in the snapshot, whose `events` has what is coming up and the
  last 20 that are over. An app goes by `event.answered` of its own person for it.
- **Those who go are told** 15 minutes before it begins, and for a party once more when it begins, in a notification. Whoever wasn't by 10 minutes
  after the start isn't any more. At another time it is told of anew. An app works it out too, from its copy.
- **Between servers** a Space's calendar goes along with its state, with what the peer's own people said of it. Others are only numbers there.

### Who is there

Whether people are there, who is writing and how far others have read is only of this moment. **It is in no log**: it is
gathered on the server and told once a second to the connections that asked for it, by `"here"` among the `features` of
their `hello`. An app keeps it apart from its copy and forgets it when the connection ends.

```json
← { "t": "here", "whole": true, "me": { "state": "online", "text": "", "typing": "", "receipts": true },
    "people": [ { "name": "@luna:purr.example", "state": "away", "text": "Napping" } ] }
→ { "t": "typing", "space": "<id>", "channel": "<id>", "on": true }
← { "t": "typing", "channel": "<id>", "name": "@luna:purr.example", "words": "purring", "on": true }
← { "t": "reads", "channel": "<id>", "whole": true, "reads": [ ["@luna:purr.example", 812] ] }
```

- **People:** everyone who shares a Space or a DM with someone is told when they come, go or change their words. The first
  `here` is `whole` and has everyone who isn't `offline`; later ones have those who changed. Someone is still there for 5 seconds
  after their last connection went, and is `away` by itself after 10 minutes in which no app of theirs was `active` or `here`,
  unless they are in a call. `here` is for an app that knows that someone is at the computer, whatever else they do there.
- **What one chooses:** `status.set { status }`, which the server keeps and tells to one's other devices as `me`. `state` is
  `online`, `away` or `offline`, which means invisible: one looks like someone who isn't there, without words, and others see
  neither one's writing nor one's reading. `text` has up to 256 characters. `typing` (up to 30) is what one does in place of
  "typing". With `receipts` off nobody sees how far one has read.
- **Writing:** an app says so when someone begins and every 4 seconds while they go on, and that it is over when it was sent or
  left. Only connections that have the channel open hear of it. An app takes someone who says no more for 7 seconds to have stopped.
- **Reading:** the marks of `read`, for a channel that is open: just before `opened` those of the 200 who have read the furthest,
  which in most Spaces is everyone, and then those that move. When so many read along that it would be more than 50,000 marks a second over
  everyone who has the channel open, each is told of as many as fit (10 at least), whoever waited longest first, and of the rest in the
  next seconds.
- **Between two of whom one has blocked the other**, none of this is told.
- **Between servers**, each tells the others how its own people are, in frames like these, and is believed about nobody else. While a
  server is away its people are `offline`. A mark that another server has heard before someone turned receipts off or became invisible
  stays there until it hears again how far they have read.

### Push

Web Push ([RFC 8030](https://www.rfc-editor.org/rfc/rfc8030), [8291](https://www.rfc-editor.org/rfc/rfc8291),
[8292](https://www.rfc-editor.org/rfc/rfc8292)), sent by the server itself to browsers and, through
UnifiedPush, to Android. A push holds a `notice` as JSON, encrypted for that device, so the push service
sees only its size and time. It may say who wrote, where, and the first 160 characters. A notice about a DM
says only who wrote.

| Address (`/api/v1/push/…`) | |
|---|---|
| `GET key` | `{ "key" }`, the server's VAPID public key (base64url), which a subscription is made for |
| `PUT subscription` | `{ "endpoint", "p256dh", "auth" }`, signed in; `204` |
| `DELETE subscription` | signed in, no body; removes this session's; `204` whether there was one or not |

- A subscription belongs to the session that made it, and a session has one. Signing out, ending the session
  from another device, or the session running out ends it. A person has at most 10; the oldest goes.
- The endpoint is at most 1,024 characters, `https`, on a normal port and a public address. The server
  connects under the same rules as for link previews: the address is checked as it is connected to, and
  redirects aren't followed. A LAN-only push server can't be used.
- Nobody can read a subscription back, and `DELETE` only removes the asking session's own. Registering an
  address removes what else holds it only if that has the same `auth` secret or is the same person's: a
  device that signs in again, perhaps as someone else, stops getting the old notices, and knowing an address
  alone removes nothing. No answer says whether an address was known.
- The VAPID `sub` is the server's own origin, never an email address. `aud` is the push service's origin.
- `TTL` is a day, `Urgency` high, and `Topic` a keyed hash of the person and the tag, so a push service
  keeps one waiting message per channel and learns no channel IDs.
- `404` or `410` removes the subscription. A `429`, a `5xx` or no answer is tried 3 times, further apart each
  time, within 10 seconds each. Other answers aren't tried again. What waits is bounded, and is lost if the
  server restarts.

**The Android app** uses UnifiedPush's `WEB_PUSH` form, which is this same encryption:

1. It fetches `push/key` and registers with the person's distributor, giving that as the VAPID key.
2. The distributor gives it an endpoint; its UnifiedPush library makes the P-256 key pair and 16-byte auth
   secret, and the app sends all three with `PUT push/subscription`, using the session it is signed in with.
3. On a new endpoint it sends it again. When the distributor unregisters it, or notifications are turned off
   or the person signs out, it sends `DELETE`.
4. A push decrypts to the `notice` JSON above, without the screens being started. One that doesn't decrypt is
   dropped. The app shows it under `tag`, and opens `url` when tapped.

The server sends no push for something read on another device. A phone's notification is taken away while the
app runs and hears of it over the connection, and otherwise stays until it is opened or swiped away.

### Links that open in the Android app

With `PURRLOR_ANDROID_PACKAGE` and `PURRLOR_ANDROID_CERT_SHA256` set (the app's package name, and the SHA-256
fingerprints of the keys it is signed with, separated by commas), the server answers
`GET /.well-known/assetlinks.json`, and Android opens the server's `https` links in the app. The published app
claims links of one server, the one it is built to suggest; another server's links open in the browser.

### Security notes

A change to how an account is signed in to (password, passkey, authenticator, recovery codes, a recovery
code used, or an admin removing the second step) goes in the account log as `security { what, session? }`,
and the snapshot holds the last 20 the person hasn't dismissed. Apps show them until `security.seen { n }`
says they were seen; the app whose `session` made the change shows nothing. The other devices are also
notified, including the ones that the change signs out.

### What people are called

Wherever someone is named in chats, an app shows the first of these that there is:

1. their **name in that Space**: `member.nick { space, account, nick }` gives a member one, up to 256 characters, or with an empty
   one takes it away. One's own needs nothing, someone else's `member.timeout` and a lower role. It is in the `member` events;
2. what they **like to be called** everywhere, the `display` of their profile;
3. their account's name, without the server if it is one's own.

**No log says what someone likes to be called.** It belongs to the person and not to each Space they are in, so a change is one
row on their server and not an event for every member of every Space. It reaches apps like this:

- `members` (the answer to `get members`) has `called` beside its members: `[["<account>", "Luna Cat"], …]`, those of the page who like
  to be called something. An app has them all from one request, also of thousands, and can look for people by it.
- `get faces { names }` has it for anyone by name, in `display`, with their picture.
- Who asked for a Space's members hears in `now { faces }` which of its people are called something else now, as do those who
  asked for these people with `get faces`. The app then asks `get faces` for them. A server remembers the Space for a
  connection, not its thousands of names.
- **Other servers** are told with the `person` news, of everyone who is in a Space with someone of theirs, and ask for
  the rest when an app shows them.
- **Apps keep** what those are called whom they have shown, and the names in each Space, so that it is the same
  at the next start, before the server has answered, and without a connection.

An older server has no `called`: then only those whom an app shows and asks for by `get faces` go by it. An older app goes on showing
account names.

**Nobody passes for someone else unnoticed.** Anyone can call themselves anything, so what someone calls themselves is only ever shown, and
everything that is done goes by the account: blocking, moderation, roles, who wrote a message, and whom a mention is for.

- Who is called what someone else in the Space is called too, or what another's account is called, is shown with their account's name behind it: `Mochi (@luna)`.
  Capitals, accents put together from parts, spaces and letters that can't be seen make no difference, and a name with an `@` in it always gets it. The app
  works that out from the members it has, in `purrlor_protocol::names`, which the server uses for its notices.
- Letters that turn the direction of a line or can't be seen are left out.
- The account's name is there when pointing at a name, on the member's card and the profile, and in the suggestions after an `@`.

**Cost.** An app works out what a Space's people are called once, when its members or someone's name change, and not for each message. A message looks
its writer up by name, and is drawn again only if that one is called something else now.

### Blocking a person

`person.block { account, blocked }` is between two people and the same on all of someone's devices (`person.blocked` in
the account log, and `blocked` in its snapshot). The other one isn't told. For the one who blocks:

- the other can't start a DM with them, add them to a group, follow them, or like or comment on what they post,
  and what they followed of each other ends;
- their posts, comments, stories, videos and streams are left out, and nothing they do notifies;
- in a Space both are in, their messages still come, because one's numbers must not have holes. The app draws them
  closed. The same goes for a DM they had: the app doesn't show it.

What the other can read doesn't change: a public post stays public.

## Permissions

A Space has an ordered list of roles, each a set of permissions. A person may hold several, and
everyone holds **Member**. A channel can allow or deny a permission for a role.

`can(person, action, channel)` runs in this order, and the first that answers wins:

1. The Space's owner can do everything.
2. Banned or not a member: no. (Reading a public Space is separate, below.)
3. Timed out: may read, nothing else.
4. `admin` on any of their roles: yes.
5. The channel's settings for their roles: any **allow** wins, else any **deny**.
6. Any of their roles has it: yes. Otherwise no.

A private channel is one where Member is denied `channel.see`. Without `channel.see` every other
permission in that channel is no.

| Group | Permissions |
|---|---|
| Everyone by default | `channel.see`, `message.send`, `message.react`, `message.files`, `voice.join`, `voice.speak`, `voice.video`, `voice.screen`, `invite.create`, `post.create` (in the Space, not per channel) |
| Moderating | `message.delete`, `message.pin`, `message.slowmode_exempt`, `mention.everyone`, `member.timeout`, `member.kick`, `member.ban`, `voice.mute`, `voice.move`, `report.review`, `news.edit`, `event.manage` |
| Running it | `channel.manage`, `role.manage`, `space.manage`, `emote.manage`, `audit.read`, `admin` |

Nobody can change, remove, time out or ban someone whose highest role is at or above their own, or
hand out a role at or above their own, or one with a permission they lack. The same goes for changing a
role and for a channel's rules, and nobody can hide a channel from themselves. Every action in the last
two groups is written to the Space's audit log. Details:

- Member's ID is the Space's own. A new role goes in at the bottom, just above Member.
- Only `channel.see`, `message.*`, `mention.everyone`, `voice.*` and `channel.manage` can be set per channel.
- A channel under a category doesn't follow its rules: the app copies them when it makes the channel.
- A timeout is up to 28 days, and leaving and coming back doesn't end it. Coming back does cost the roles.
- An invite can have a number of uses and an end. Those of someone who is kicked or banned go with them.
  `member.invite { space, invite, name }` is for one person, here or on another server: only they can use it, and they are told of
  it (`invited`, below [Posts and feeds](#posts-and-feeds)). `invite.drop { invite }`, from them, says that they came or don't want to.
  Inviting is limited like starting DMs, and not possible if one of the two has blocked the other.
  Without an invite only a public Space can be joined. `get spaces { text? }` finds those that one isn't in, with
  the most people first: 30 `spaces`, each with its number of members, and whether there are `more`.
  With `elsewhere` it asks the servers this one knows for theirs instead, which takes longer. They come with their `server`, which
  `space.join` needs, and the answer has `servers`, all that were up. Of each there are a few; with `server`, a whole page of that one.
  `skip` leaves out as many, for the next page of this server or of `server`. An older server gives the first page again.
- **The order of one's Spaces** is the person's own: `spaces.order { spaces }`, and the event `spaces.ordered` of the account's log, whose
  snapshot has it as `order`. Those that aren't in it come after the others, by name.
- The owner can't leave, and can hand the Space to another member or delete it.

The same function is in the shared core, so apps can hide buttons. That is only for looks, and the
home server always checks again. Slowmode, word filters and timeouts are enforced by the server.

A **public** Space can be read by anyone, signed in or not, in channels Member can see.

**Importing today's roles:** each level becomes a role with everything the levels below it had.

## Accounts and signing in

Passwords are stored with Argon2id. Sessions are random 256-bit tokens, stored hashed, one per device,
listed in Settings with a button to end each. They last 90 days from last use.

| Step | Address (`/api/v1/auth/…`) |
|---|---|
| Start: name and password, or a passkey | `POST login`, `POST passkey/start`, `POST passkey/finish` |
| Second step | `POST second` with an authenticator code, a passkey or a recovery code |
| From the Purrlor before this one | `POST moved` with the token of a session there. Only while nobody has used that account's password here |
| Confirm it's you again | `POST step-up`, or `POST step-up/passkey` first for a passkey |
| Desktop and Android | system browser, back to the app with a one-time code (OAuth 2.1's code flow with PKCE): `POST app/code` in the browser, `POST app/token` in the app |
| Your account | `GET me`, `POST password`, `GET sessions`, `DELETE sessions/{id}`, `PUT sessions/{id}` with the `name` one gives a device (60 characters, empty for what its app says it is), `POST logout` |
| One's own data | `POST data` for an address to download it from, `POST close` to end the account |
| Second steps | `POST passkeys/start` and `/finish`, `DELETE passkeys/{id}`, `POST authenticator/start` and `/finish`, `DELETE authenticator`, `POST recovery-codes` |
| Admin | `GET` and `PUT admin/settings`, `POST admin/accounts/{name}/remove-second-steps` |

**Coming from the old Purrlor.** Where it had the same address, a browser still has the session it kept there. The app sends
its token once, `POST moved` `{ token, app }`; the server asks the old one's copy whose it is (`whoami`) and starts a session for the
account that person has here. That session counts as not confirmed: whoever only has an old token can't change a password or a second
step. The old password confirms it, and is kept from then on, after which `moved` answers `signed_out`. Someone who has set a second
step here is asked for it as after a password. `POST brought` `{ things }` with names of the old server's rooms (`!abc:example`, or
`!abc:example category <its ID>`) answers what those are called here, in that order, whether they are here or not: for what the old app
kept in the browser about them. `GET me` says with `was` what one was called there, and `GET /api/v1/server` with `old_app` whether
the old one can be read in at `/old/`.

**How the apps get back from the browser.** The app makes a random verifier, keeps it, and opens
`/connect?challenge=…` (the base64url SHA-256 of the verifier) with `&port=N` from the desktop app or
`&app=android` from the Android app. Once the person says to let it in, the page asks `POST app/code` and sends
the code to `http://127.0.0.1:N/` or to `net.meowops.purrlor://signed-in`, and nowhere else: a link to the page
can't name another place. The app trades the code and its verifier at `POST app/token`.

A phone lets any app claim a link scheme of its own, so another app could receive the code. It is no use to it:
without the verifier there is no token, and the code works once and not for long. The Android app takes a code
only while it is waiting for one, and someone else's code fails against its verifier. What neither way can stop
is another program on the device starting a sign-in of its own and hoping the person presses "Let it in", which
is why the page says to go on only if they just started it themselves.

- `login` answers `{ "session": … }`, or `{ "second": ["totp", "passkey", "recovery"], "ticket": … }`.
  The ticket is good for five minutes and that sign-in only, and **no session exists until the second
  step is done**.
- A wrong name and a wrong password look the same and take as long.
- **Someone who came from the Matrix server before this one** (`docs/importing.md`) has no password here at first.
  `login` then asks that server, and keeps the password in its own way once it was right; `home_offline` means it
  can't be asked. The name they had there works too, if it had to change. Such a sign-in takes longer than a wrong name.
- A passkey that checked the person (PIN, fingerprint or face) counts as both steps. Ours always must.
  To use one as the second step, give `passkey/start` the ticket.
- Adding a passkey turns the second step on, like an authenticator does. Otherwise the password alone
  would still be the way in.
- Authenticator codes are six digits over 30 seconds, one step either side, and **each works once**.
- Turning on a second step gives ten recovery codes, shown once, stored hashed, each good once.
- Five wrong tries in a row on an account slow it down: 30 seconds, doubling to an hour, for the
  address trying it. The account itself isn't locked, or anyone could lock out anyone. Wrong **codes**
  do slow the whole account, wherever they come from: six digits could be guessed from enough addresses,
  and only someone who has the password gets that far. A passkey still works meanwhile.
- **Step-up:** changing the password, email, second steps or recovery key, and deleting the account,
  need a sign-in step from the last ten minutes, and the second one if there is one. So does an admin's server control.
- An admin can require a second step for everyone, or for moderators and admins. Those people get a
  session that can only set one up.
- An admin can remove someone's second steps when they have lost them. This ends all their sessions,
  tells them, and goes in the server's audit log. It does **not** give access to their DMs.
- **Running the server** (`/api/v1/admin/…`, JSON, for the app's admin pages): `GET overview`, `PATCH settings` (who can sign up,
  sizes, calls, streams), `people`, `servers`, `relays`, `relay` and `audit`. Looking takes an admin's session; changing takes the
  step-up above. Each change is a line in the audit log, takes effect at once and, where it changes what the app shows, the
  server lets the apps connect again to hear of it. An admin can't take their own rights or account away.
- From the app or the server's command line an admin can give a new password, remove second steps, and deactivate an account:
  the name is never free again, nobody can sign in to it, and its posts are no longer public or in the feeds of
  everyone. A running server does these within seconds. See [server.md](server.md).

### One's own data

Both of these need the step-up above.

`POST /api/v1/auth/data` `{ "files": true }` answers `{ "path": … }`: an address that gives a ZIP file once, within five
minutes, without a session, so that any browser can fetch it. In it are JSON files with the account and its profile, devices, follows and
blocks, the draft of its page, its posts and stories, its comments, one file for each channel it wrote in, what an import kept of it, and with
`files` everything it showed anywhere. **Only what the person wrote**, never what others did, and no DMs: the server can't read
them. The app puts those together itself from what its device can open.

`POST /api/v1/auth/close` `{ "posts": true }` closes the account as an admin does: nobody can sign in to it, nobody can have its name
again, its profile is emptied, and it leaves every Space and DM. With `posts`, its posts and stories are deleted first, also those on
other servers. Messages and comments stay. `conflict` for the server's only admin.

## DMs

DMs and group DMs are end-to-end encrypted. The server stores what it can't read. What the server sees of it
is in `crates/protocol/src/secret.rs`; `crates/core/src/secret.rs` and `keys.rs` make and read what is inside.

**A DM is a Space without a home for others:** it has `dm: { pair, people }`, one text channel, no roles and nobody
who runs it. So it is numbered, caught up with, counted and read like everything else. One between two people
exists once, can't be left and nobody can be added. Someone can take it off their own list, `dm.away { space, n }` in their
account's log and `away` in its state: `n` is its newest message, and an app lists it again once there is a newer one, by
either. Nobody else hears of that, and nothing is deleted. A group can be named, added to and left by anyone in it. To
start one, the people must have keys; otherwise the answer is `not_found`. Sharing a Space isn't needed: whoever knows
someone's name can write to them (`get profile { name }` says who that is, also on another server, and `get find` finds
people as a name is typed), but for people they blocked. There is no list of everyone, and starting DMs is limited to about one a minute after the first 20.

**What the server sees:** who is in the DM and what the group is called, who writes when, which message is
edited or deleted, which are in whose thread, which are polls and the numbers people vote for, reactions, pins, how big
messages are (padded to powers of two from 256 bytes) and how big files are. Not text, what is replied to, what a poll
asks and its options, names or kinds of files, whether one is covered, or the files.

### Keys

| Key | Whose | For |
|---|---|---|
| The account's secret, 32 random bytes | on each of the person's devices, never on the server in the open | makes the next two |
| Identity (Ed25519) | the account | says which devices are this person's, and vouches for the archive key |
| Archive key (X25519) | the account | opens the key of every message sent to this person |
| Device key (Ed25519) | one device, replaced every 60 days | signs its messages, and is its name in MLS groups |

- **The recovery key** is twelve words (BIP 39, 128 bits). It locks the secret, and the server keeps that
  (`backup`). A new one takes the old one's place.
- **A new device** gets the secret with the recovery key, or from another device: it asks with a key made for
  that (`keys.ask`), both show a code of ten characters made from it, and a person who sees the same one says yes
  (`keys.give`).
- **Starting over** makes a new secret for someone who has lost every device and the recovery key. What was
  written before stays unreadable. The people in their DMs are told that the key changed.
- **People can compare** eight groups of five digits made from both identities. An app remembers the identities it
  has seen, and says so in the DM when one is another. A new device isn't announced: the identity vouches for it.
- A new recovery key and starting over need step-up, and both leave a security notice, as does each device that
  got in.
- An app saves new keys before the server hears of them, so that a closed tab can't lose the only copy.

### A message

The text, the reply, the thread, a poll's options and what is said of files are one body, padded, under a key made for this message alone
(ChaCha20-Poly1305). That key travels twice:

1. **In an MLS message** (RFC 9420) to the devices in the DM's current group (`mls`).
2. **Sealed to each person's archive key** (HPKE, `seals`). The server insists on one for everyone in the DM, and
   gives a reader only their own. This is the archive.

The device signs all of it together with the message's ID, its place and whether it is an edit, so the server can't
write or change a message, move one, or pass one off as another person's. It can hold messages back, and of
several edits of one message it could show an earlier one.

**The archive is written by the sender**, not by each reader after reading. A new phone can then read everything
at once, a device that was away or fell out of step never shows "unable to decrypt", and nothing has to be uploaded
twice. The price: MLS's promise that a stolen key can't open old messages does not hold. **Someone with an account
and its recovery key, or with a device's copy of the secret, can read that person's old DMs, also after that device
was signed out.** Only starting over ends that, for what is written afterwards.

**Groups are only followed by the next, never changed.** Whoever writes after somebody joined, left, or got or lost
a device makes a new group for all of them (`starts`, with a welcome), and so does the first to write in a week.
The DM's log puts them in order: a second one with the same number gets `conflict`, and that app joins the first and
tries again. After three such tries, a message goes out with its seals alone.

**Files** are encrypted by the app (AES-256-GCM, a key for each, which is in the body), after it took out where and
with what a picture or film was made. The server gives them out as unnamed bytes, with no thumbnails.

### Asking for it

| | |
|---|---|
| `do dm.start`, `dm.add` | `{ space, channel, people }`, `{ space, people }`. Leaving and naming are a Space's |
| `do keys.create`, `keys.device` | the account's first keys; this device and its one-time key packages |
| `do keys.ask`, `keys.give`, `keys.got` | a new device asks for the secret, is given it, and has it |
| `get keys` | the account's public keys, the locked secret, packages left, and devices that ask |
| `get dm.keys` | everyone in a DM with their keys and devices, and with `claim` a package of each |
| `POST /api/v1/auth/keys/backup`, `/keys/start-over` | need step-up |

An app keeps 40 key packages on the server and adds more when fewer than 20 are left. News of keys comes as
`keys.changed` in the account's log.

### Messages from the old server

What someone brought from today's Purrlor with "Move my messages" (`docs/importing.md`) is their own copy, for
nobody else, and can only be read. It isn't in any DM's log: nobody can say that the others really wrote it.

| | |
|---|---|
| `do old.keep` | `{ id, sealed, files }`: one piece, at most 512 KB, at most 2,000 of them. The same `id` replaces it, and an empty `sealed` lets it go (`bad_request` from an older server) |
| `do old.drop` | deletes them all |
| `get old` | `{ id }` answers `{ sealed? }`, one's own only. `keys` says with `old` whether there is any |

Each piece is locked with a key made from the account's secret, the piece's ID and a salt, bound to the account
and the ID (`core/src/secret.rs`, `Whole::seal_own`). The piece with the account's own ID is the list of the others
(`OldShelf` in `core/src/old.rs`). The server sees how many there are, how big, and which files belong to them; those
are encrypted as in a DM and given to nobody else. Starting over takes them away with the keys they were locked with.

**Not built:** searching DMs (the server can't, and apps don't yet), and calls in DMs.
Messages an app has opened are in its own database as any others, so whoever can read a device's files can read them.

## Posts and feeds

Posts, comments, likes, follows and profiles live on their author's home server. A comment or like lives with
the post it is about. Posts aren't in a log and apps keep no copy of them: a feed is asked for a page at a time.

**Who sees a post** is a field, `audience`:

| Audience | Who |
|---|---|
| `public` | Everyone, also people who [aren't signed in](#signed-out) |
| `signed_in` | Everyone with an account, here or on a peer, and nobody else. This and `public` are in the feed of everyone |
| `followers` | Those who follow the author |
| `space:<id>` | Members of that Space, and everyone with an account if it is [open](#open-spaces). The author too only while they may |
| `only_me` | The author |

Anyone may follow anyone without asking, so `followers` keeps a post out of everyone's feed and is **not a
way to keep it from someone**. Comments, likes, files and what is told about a post go by the same rule, which
is written once (`seen!` in `server/src/posts.rs`). A post one can't see is `not_found`.

<a id="open-spaces"></a>**Open Spaces.** A Space that anyone may join can show its posts to people who aren't in it: `space.open { space, open }`, by whom
`space.manage` allows it, and `open` in `Space`. What is posted there while that is so has `open: { id, name }`, which
names the Space. Everyone with an account sees it, here and on peers: in the feed of everyone, in the Space's own, on profiles
and in searches. People who aren't signed in don't. Only members like and comment (`forbidden` for the others), and it may be reposted where one for
`signed_in` may. What was posted before stays for members: it was written for them. So does all of it, for good, when a
manager turns it off or the Space is no longer `public`. Whoever isn't in an open Space can follow it with `follow.space`.

**Doing things:**

- `post.create { post, audience, text, files, repost? }`. Up to 4 pictures and videos. `repost` is a post to
  show inside this one. Without text and files it is a *bare* repost: one per person and post, and reposting it
  reposts what it shows. A repost never reaches more people than its original could: a public post can be reposted
  to anyone, one for people who are signed in to any of them but not to everyone, a Space's only in that Space, and the others not at all. An original that is deleted or not visible is left out, and `repost` stays true.
- `post.edit { post, text }`, `post.unembed { post, url }`, `post.like { post, liked }`.
- `post.audience { post, audience }` keeps the likes and comments. Once someone else has commented it can only
  go to fewer people, since they wrote for those who were there.
- `post.delete { post }` takes its comments, files and bare reposts along. The author can, also when they have left the Space;
  in a Space whoever has `message.delete` (it is in the audit log); elsewhere an admin of the server, for a post
  they can see. A deleted ID is remembered for 30 days, so that one sent again late doesn't come back.
- `comment.like { post, comment, liked }`, by whom `post.like` would be allowed. `get likes { post, comment? }` says who likes a post or
  a comment of it, the latest 100 first, to anyone who can see the post, and is answered as `people`. A like of a comment is
  told to its author: `like` with the comment as `about`.
- `comment.create { post, comment, text, reply?, files }`, `comment.edit`, `comment.delete`: up to 2,000
  characters. A post's author may delete any comment on it.
- `comment.repost { post, of, comment, audience, text, files }` makes a post that shows a comment: `of` is the post that is on. It goes no
  further than a repost of that post would, and without text and files there is one per person and comment. The post has `repost` and
  `remark: { post, to, audience, open, comment }`, with who wrote the post that the comment is on as `to`. Everything else is as for any post:
  `post.delete` takes it back, and a comment has `reposts` and `reposted` as a post does. When the comment is deleted, bare reposts of it go too, and others
  have no `remark`. Apps older than this show such a post as one whose original is gone.
- The text of a post or a comment knows what that of a [message](#messages) does, and also `# Headings` of six sizes, `1. numbered lists`, which begin
  where the first number says, a line across (`---`, `***`, `___`), and these inside `> quotes`. Without the space it is words: `#tag`, `1.5 cats`.
  `parse_post` in the shared crate reads it. In previews the signs are left out.
- `follow.person { account, following }` and `follow.space { space, following, server? }`, of a Space one is in, or of an open one: `server` is where
  that is, if it is on another that this one has nothing of yet. Leaving a Space ends it. `get follows` names those one isn't in as `open`.
  `get circle { account, following?, after? }` gives who follows someone, or whom they follow, as `people`: by name, 100 at a
  time. Anyone with an account here may ask, without those who blocked them or whom they blocked. A profile has the numbers
  as `followers` and `follows`; for someone of another server both are asked of that server each time.
- **Who is in a picture.** A file of a post or a comment can have `people: [{ name, x, y }]`: up to 20 full names, each once, at
  ten-thousandths of its width and height. The server leaves out whoever isn't there, can't see the post or is blocked by
  or has blocked its author, tells the others (`tagged`), and takes it from nothing but pictures. It is set when the post or
  comment is written and not changed later. People who aren't signed in aren't shown it.

In a Space, posting takes `post.create`, commenting `message.send`, liking `message.react` and attaching
`message.files`. A timeout stops all of it there. DMs have no posts.

**Reading** is `get feed { feed, before?, files?, mine? }`, 20 at a time and newest first:

| Feed | What is in it |
|---|---|
| `home` | One's own, those of people one follows, and those of Spaces one follows |
| `everyone` | Those that are `public` or `signed_in`, and those of open Spaces |
| `hidden` | Those that were hidden and that this person could [show again](#not-safe-for-work) |
| `space:<id>` | That Space's. `mine` leaves only one's own; an older server sends everyone's, so an app goes by the author too |
| `person:<id>` | One person's. `files` leaves only those with pictures or videos |
| `liked` | What one likes oneself, by when it was posted. Nobody else can ask for it |

An answer holds the posts with their authors, counts, whether you liked or reposted them, their originals, and
`files`, the [addresses](#media) of every picture in it: **one request a page**. `get post { post }` gives one with
its newest 50 comments, and `get comments { post, before }` those before.

**Searching.** `get posts { text, before?, following? }` gives those that have every word in their text, their title or their author's names,
matched as in [message search](#search), among the public ones offered here and the others this person may see. If `text` is
one hashtag (`#cats`), it gives those that have it. A repost with words of its own is found by the text and title of the
post that it quotes too, each word in either of the two, as long as the person could find that post itself. With `following` it looks only among what is in
one's `home` feed; an older server looks through everything. `get tags` gives up to 6 `{ tag, posts }`: what most public posts of the
last 24 hours have. A hashtag is `#` and letters, digits or `_`, at most 64 with a letter among them, not within a word or a
link; capitals don't matter. The server finds them by itself in what is written, also in posts of other servers.

**Order.** Each post has a number `n`: the milliseconds when this server got it, or one more than the last if
that is taken. Taking a number waits for the post before it to be stored, so numbers turn up in order. `before`
is the last `n` of the page before, and pages neither repeat nor skip while people post.

**New ones.** An app says which feed is on its screen with `{ "t": "watch", "feed": "home", "after": <at> }`,
where `at` came with the page. The server tells it of newer posts by others with
`{ "t": "now", "feed": ["home", 3] }`, up to 100. The app shows "3 new posts" and **never moves the page by itself**.
A Space's log has `space.posts { last }` when someone posts there, and `posts.seen { space, n }` notes how far one has
looked, on all devices, so that a Space can show that it has new posts.

**What others did** (`like`, `repost`, `comment`, `reply`, `thread`, `mention`, `tagged`, `follow`, and `open`, [an artist one waits for](#pages)) is `get activity { before?, mentions? }`, 50 at a
time, and kept for 90 days. It is only there while it is so: an unlike or a deletion takes it away. Each thing is
told once, as what concerns the person most (a reply, then a mention, then `thread`, then a comment). `thread` is an answer in a thread of comments
that they wrote in: a comment, its answers and theirs. Up to 50 hear of it, those who wrote there last. With `quote`, `about` is a repost that has words
of its own, which are the `text`; with `remark` it is of a comment of theirs on the `post`. `mentions` gives only those where somebody speaks to them: `mention`, `reply`, `thread`,
`tagged`, and what is said in channels. An app tells of likes and reposts of one thing together, and of who followed on one day. `activity.seen { n }`
notes how far, and `{ "t": "now", "activity": 4 }` says how many are unseen, on connecting if there are any and when it changes.
Notices and pushes go by [the same decision](#unread-counts-and-notifications) as a message's: comments, replies
and mentions like a message, with the post's page as the address. Likes and reposts make no sound, are gathered for
twenty times as long, and hold up nothing else. An edit tells nobody. New followers make no sound either.

`invited` is an invite to a Space: `about` is the invite, `space` and `server` say where, and the text is the Space's name. It stays until it
is answered or withdrawn, also after 90 days.

Messages in channels are there too: one that mentions somebody by name (`called`), answers them (`answered`) or has a word they
listen for (`word`), with `space`, `channel`, and the message as `about`. One that mentions everyone or a role isn't.
Reading the channel is seeing them, and who can't see the channel any more doesn't see them either.

`post.mute { post, muted }` ends all of this about one post, for oneself: nothing is noted or told until it is taken back.
The home server of whoever mutes keeps it, and `muted` on a post says so to nobody else.

**Profiles.** `get profile { name }` gives anyone's to anyone with an account here: display name, bio, colour,
avatar, banner and a page of up to 40 blocks (`text`, `links`, `picture`, `gallery`), of which an app skips the
kinds it doesn't know. `post.pin { post, pinned }` puts one post of one's own on top, in place of any other: it is the profile's `pinned` for those who may see it, and has `pinned` wherever it shows. `profile.change` sets what it names and leaves the rest. Links are only `https:`. `get people { accounts }` gives the names and avatars of up to 100, and the `color` each chose (`#rrggbb`, or empty). So do `get faces`, `get find` and the `person` of a profile; whoever wrote a post, a comment and the like comes without a `color`. An app shows a name in it, unless a role in that Space has a colour.
`get faces { names }` gives the same by full name, and from then on the connection hears in `now { faces }` which of
them have another name, picture or colour (up to 5000 people; asked again after each connection). Of people of other servers
it gives what is known here, and asks their server behind it if that was last done over an hour ago. `get find { text, elsewhere? }` finds `people` by a part of
their name or of what they like to be called, the best first, to be asked with each letter typed: 20 of this server and those it knows, or
with `elsewhere` those that the servers it knows find among their own (10 of each, 50 in all, within 2.5 seconds, from two letters on).
`luna:other.ex` looks only on servers that begin so. Nobody finds someone they blocked, nor on their own server
someone who blocked them. Look up with `get profile` whoever
is picked from another server: only then are they known here. A notice about a post names people both ways, `Luna Cat (@luna)`:
there is no Space whose people they could be told apart from.

### Pages

A profile has a page: parts that someone put beside their posts (`page`), and how all of it looks (`style`, absent for the
app's own look). `crates/protocol/src/page.rs` has the types and limits, `crates/server/src/pages.rs` the rules.

- **The look is only ever names and numbers**: colours as `#rrggbb`, a background (one colour, two, or a picture), fonts,
  borders and effects from fixed lists, corners and how solid the parts are. Nobody writes styles or HTML. The server refuses
  what isn't within that, also from another server, and the app checks it again before drawing.
- **Parts** are text, links, a picture, a gallery of albums, a song, music, friends, Spaces, a guestbook, lists of videos, commissions and a divider,
  each on the left or the right. A part someone's app doesn't know is `Unknown`: it shows nothing, and can't be saved.
- `ProfileChange` with `page` replaces all parts, with `style` the look, and with `plain` goes back to the app's own. For
  files the server takes the `media` and says the rest itself, as in posts.
- **A song** is an `https` link. The server says which player it has, from the same list as for embeds, and nothing of the
  other site loads before someone presses play.
- **Friends** are up to eight. Others see only those who follow the owner back, and someone who isn't signed in only
  those whose own page they could open. The owner sees all of them, or saving would lose the rest.
- **Songs** can be anything that plays as sound, also a WebM or MP4 of sound alone: the server notes what begins like a video as `audio/…`.
- **Mature** pictures are covered until pressed, and aren't there at all for people who aren't signed in: neither in the page
  nor by their address.
- **The guestbook** is asked for by itself (`Query::Guestbook`, newest first, thirty at a time). `GuestbookSign` goes by its rules: only
  people the owner follows (`followed`), how long someone waits (`wait`), and words nobody can write (`words`, which only the owner is
  told). Neither can someone the owner blocked. The writer and the owner can take an entry out. For someone of another
  server it goes to the owner's, which decides.
- **Lists of videos** name videos of the owner's own. `get picked { account, posts }` gives up to 20 of them as a feed, those
  that there are and that this person may see; the order is the list's.
- **Commissions**, at most one part on a page: whether the owner takes any (`closed`, `waitlist`, `open`) with a note, what they offer
  (name, price in their own words, text, an example, how many places there are and are free), and what they are working on,
  each at one of the steps they named. No money goes through Purrlor. Whom something is for is told only to the owner and
  that person, until the person agrees to be named with `commission.agree { account, commission, title, agree }`. They agree to what it
  is called then: under another title nobody is named before they agree again. `commission.wait { account, on }` has someone told
  (`open`) when the owner takes commissions after not doing so; the profile's `waiting` says so to them alone. A request for one is a
  direct message, encrypted like any other. Someone who isn't signed in sees that these parts are there, and nothing in them.
- **Emotes on a page**: a link can have one before its name (`emote`, an emote's file), and a divider with the `stroke`
  `emotes` is a row of one (`emote`, which is there then and only then). An app that knows neither shows the link's name and a plain line.
  In its texts `<:name:hash>` is one too. Everyone who sees the page may see its picture if it was for its owner to use when they saved it.
- `brought` tells an owner, and only them, that their page came from the old Purrlor and wasn't saved here since.
- `hidden` tells an owner, and only them, that an admin has hidden their page. Everyone else is given an empty page without
  a look, without a word about why; what the owner gets is whole.
- **The draft** of a page is its owner's alone. `PUT /api/v1/auth/page-draft` keeps one, in place of the one before:

  ```json
  { "page": [{ "kind": "text", "side": "left", "title": "Welcome", "text": "Come in" }], "style": null, "at": 1798761600000 }
  ```

  `page` and `style` are those of a profile, and `at` is what the app says; the answer is the time at which the server got
  it, as a number. It can be half done: a link without an address, a gallery without pictures. Nothing in it is looked up or
  counted before it is saved as the page, but it has at most 256 KB (`too_large`), and only files that its owner may see are
  kept for it. `GET` answers the draft, with `files` for the addresses of what is in it, or `null`. `DELETE` throws it away. An app does so after
  `ProfileChange` with that page. A server without drafts answers `not_found`; the app then saves pages only as a whole.

## Signed out

Someone who isn't signed in can read public posts, and the page of whoever has switched it on. There is no live
connection: it is plain HTTP, answered in JSON and never cached (`no-store`), so that deleting, hiding and switching
off act at once. The app uses the same addresses signed in and out: `/everyone` (and `/feed`), `/p/<post>`,
`/u/<name>`, `/live/<stream>`.

| Asked | Answered |
|---|---|
| `GET /api/v1/public/feed?before=<n>&author=<name>` | `{ posts, more, worn, files }`, newest first. `author` needs their page to be on |
| `GET /api/v1/public/posts/<id>` | the same, with the one post |
| `GET /api/v1/public/profiles/<name>` | `{ profile, videos, mature, worn, files }`, of someone who has switched their page on |
| `GET /api/v1/public/streams?author=<name>` | `{ live, worn, files }`: who is live. `author` needs their page to be on |
| `GET /api/v1/public/streams/<id>` | one's page, as `get stream` gives it: how it stands, `watch` or `replay`, and the newest hundred lines of its chat |
| `GET /api/v1/public/online` | `{ "online": 12 }`: how many people of this server have the app open. Those who are invisible aren't counted, and nothing says who |

**What is shown.** A post whose audience is `public`, of someone who isn't deactivated or hidden by an admin.
Never anything for people who are signed in, of a Space, for followers or oneself, a story or a DM. A repost carries the original only if that is
shown too; otherwise all there is to see is that something was shared. Bare reposts of comments are left out. Likes, reposts and comments are numbers;
nobody is listed, and nothing says who was mentioned. Comments aren't shown. A video is a post, and plays on its page.

**Names** look as they do to everyone else, also of someone whose page is off: whoever wrote a post, streams or writes in a
stream's chat has their `color`, if they chose one, and `worn` has the [badges](#for-everyone) that those in the answer wear, as `[[name,
[badge]]]` in their order. It isn't there if nobody wears any, and nobody who isn't in the answer is in it.

**Live streams** are public, with their chat and replays, unless an admin has hidden the streamer: then there is nothing, also
for those who are watching. Lines of people an admin has hidden are left out. A visitor gets an address of their own to watch with,
which opens nothing for anyone else, and counts as a viewer. Visitors together get half of the room for viewers at most, so that they
don't keep out the people of the server. Nothing is told to them: an app asks for the page again every six seconds while it is live.

**Pages.** Off until their owner switches it on: `GET` and `PUT /api/v1/auth/public-page` `{ "on": true }`. `GET` also says with
`shut` that an admin keeps it from visitors whatever that is, by hiding the person or by keeping only their page (`off`, below). A page
is the name, picture, banner, colour, text and blocks of a profile, and the post on top of it (`pinned`) if that is shown by the
rule above: otherwise it is as if there were none. Nothing else says of a post that it is on top of a page. Someone who is off, hidden or deactivated is
answered exactly as a name nobody has (`not_found`), by one question to the database, so that the time taken says
nothing either. The posts of someone whose page is off are still public posts. Pictures marked as mature are left out, and `mature`
says how many. Lists of videos name only those anyone may see, twelve of each list at most, and these are in `videos`.

**Other servers.** A public post that a peer shared with this server is shown, like to anyone here. Its author's page
never is: whether they switched it on over there isn't known. An admin here can't know that their server has hidden
them, only hide them here.

**Files.** An answer names an address for each of its files: `/media/<server>/<hash>?post=<id>` for what a public
post shows (its pictures and videos, a video's thumbnail, link cards, the author's picture; not the files of its
comments), `?of=<name>` for what a page that is on shows, or `?stream=<id>` for a stream's picture and the faces in its chat. Each request asks again whether that post or page shows
that file, so the hash alone opens nothing, and neither does another post's address. Only pictures, sound and video,
and only files that are already on this server: a visitor makes nothing be fetched from another. They may be cached
for ten minutes.

**Link previews.** For `/p/<post>`, `/u/<name>`, `/live/<stream>` and a link to one thing on a page (below) the server puts OpenGraph and Twitter tags into the app's page:
title, text, address, picture, and the page's colour. Everything is escaped, and there are tags only, so the page's
security policy stays as it is. What isn't shown gets one and the same card, "Sign in to see this page".

**One thing on a page** has an address too: `/u/<name>/art/<key>` and `/u/<name>/music/<key>`, where the key is the first 16 letters of
the hash of the picture's or song's file, and `/u/<name>/commissions/<name of the offer>`. `/u/<name>/art-album/<key>` and `/u/<name>/music-album/<key>` are the whole album that has this file in it:
albums have no name that stays. Apps link to one by its first song, and by its first picture that isn't mature, since visitors don't get those. Apps open the page there. They hold when
the page is put in another order, and lead to the page alone once the thing is gone from it.

**Limits** are per address: see [Limits](#limits). Over them, the API answers `slow_down` and a link gets the page
without tags.

**Search engines** are told nothing, as before: there is no `robots.txt` or `noindex`.

## Videos, stories and streams

The server, the core and the apps have all of it.

### Videos

**A video is a post** with a `video` part, so its audience, comments, likes, reposts, mentions, activity,
notices, deletion, moderation and audit log are [a post's](#posts-and-feeds), by the same code.

- `post.create { post, audience, text, files, video? }`. `video` is `{ title, duration, thumbnail }`: a title of
  1 to 100 characters, the length in whole seconds (1 to 604,800) and an uploaded picture. There is exactly one
  file, an MP4 or WebM, the text is its description, and it can't be a repost. The length is what the app that
  uploaded it read; the server takes its word. `views` in what an app sends is ignored.
- One person can have 500.
- `post.edit { post, text, video? }`, by the author alone. `video` is `{ title?, thumbnail? }`; what is left out
  stays. Only a video takes it. Without it, as old apps send it, only the text changes.
- A post comes back with `video: { title, duration, thumbnail, views }`.

**Lists**, each paged like any feed (`before`, 20, one request with the addresses), newest first:

| Asked for | What is in it |
|---|---|
| `get feed { feed: "watch" }` | Public videos |
| `get feed { feed: "watch.following" }` | Videos of the people and Spaces one follows, and one's own, as `home` decides it |
| `get feed { feed: "person:<id>", videos: true }` | One person's |
| `get videos { text, before? }` | Public videos whose title or description has every word, or whose author's name or display name has it. Words match as in [message search](#search); no words is `bad_request` |

`watch` and `watch.following` can be watched for new ones like other feeds. One person's videos can't: a
`watch` of `person:<id>` counts all their posts, so apps don't ask for it there.

**Playing** is from [the signed addresses](#media) with ranges, like every file. An address lasts one to two
hours; the player asks for another when it has run out, and goes on where it was. There is no second kind.

**Views.** `post.view { post }` says that someone has started playing it, which apps send when it really plays,
not when a page opens. It counts once per person, video and day (UTC). Whoever can't see the video gets
`not_found` and counts nothing; a post that is no video is `bad_request`. The count is a number on the post.
To not count twice, the server keeps who watched which video **only for the day**: older rows are deleted by
the hourly tidying. Nobody is told who watched.

### Stories

One picture, one video, or only words, for a day. Everyone with an account here can see one.

- `story.create { story, text, file? }`: text of at most 200 characters, over the file or alone. Neither is
  `bad_request`. At most 30 at a time (`too_large`).
- `story.delete { story }`: the author, or an admin of the server (in the server's audit log).
- `story.seen { story }`: one's own marks, kept so that they hold on all devices and gone with the story.
  **Nobody is told who watched**, and there are no likes, replies or view counts.
- `get stories { home }` answers `{ "people": [{ "by", "stories" }], "more", "files" }`: one's own first, then
  those with something unseen, each newest first; a person's stories oldest first. With `home` only one's own and
  those of followed people. At most 100 people and as much as fits one frame; `more` says some are left out. A
  story has `{ id, at, text, file?, seen, seconds }`, where `seconds` is how long it still has, since an app's
  clock may be off.

A story lives **24 hours from when the server got it**. After that no list shows it, no address of its file
works and nothing can be marked on it, whether or not it has been cleared away yet: the rule is written once
(`live!` in `server/src/stories.rs`). The hourly tidying deletes it, and its file if nothing else uses it. A
deleted or ended ID is remembered like a post's, so that one sent again late doesn't come back.

**Offline.** A story waits in the app's outbox like a post. One that has waited 24 hours is not sent: the app
shows that it wasn't added, since it would pass as new.

### Live streams

A server that has them says `streams` among the `features` of its `welcome`. Everyone with an account can
stream, and anyone can watch, also without one ("Signed out", above). MediaMTX carries the streams beside `purrlor-server`.

**Going live** is when OBS starts, not something an app asks for. `get stream.setup` gives what goes into OBS:
`address` (`rtmp://purr.example/live`) as the server and `key` as the stream key. OBS can send WebRTC instead
(WHIP): to `whip` on this server, with `bearer` as its token. So does an app that streams from a browser: it posts
its offer there, and patches or deletes the `Location` that comes back. Use H.264 where the browser has it, since
other formats don't play everywhere. A whole picture every two seconds (OBS's keyframe interval) is best. A stream
is live a few seconds after it starts to come.

| Action | |
|---|---|
| `stream.set { stream?, title?, cover? }` | Title (100 characters, may be empty) and picture of the next stream and of the one that is live. With `stream`, of that one alone, which may be over. An app that streams itself and whose person chose no picture (`cover` in `stream.setup`) gives the stream one of itself after three seconds and then every minute |
| `stream.key { key }` | A new stream key, by an ID the app makes. The old one stops working at once, also for a stream that is live |
| `stream.end { stream }` | The streamer, or an admin of the server. OBS is cut off, and the key rests for an hour, since OBS tries again by itself |
| `stream.ready {}` | The key works again, ten seconds after the last stream at the soonest. Not if an admin ended it |
| `stream.delete { stream }` | With its replay and chat, once it has ended. `conflict` while it is live and for the moment until its replay is made |

If nothing goes live, `problem` in `stream.setup` says why for ten minutes: `full` (as many are live as the server
takes, two as it comes), `resting`, `too_fast` (more than `bitrate` for twenty seconds, which ends it), `format`,
or `offline` (MediaMTX can't be reached). A stream whose connection breaks is `away`, and goes on if it is back
within two minutes. It ends after twelve hours.

**Watching.** `get streams { by?, before? }` gives who is live and, in pages of 20, what is over and has a replay.
`get stream { stream }` gives everything for one's page: how it stands, its chat, and either `watch` or `replay`.

- `watch` is a playlist of low-latency HLS, as a path on this server. It stands for this person, works for a day
  and needs no cookie, so any player can open it. The delay is about two and a half seconds. `503` means that the
  server has no room for another viewer (`full` says so beforehand): try again now and then. `404` while the
  streamer is away or once it is over: the news says which. After `away`, start the player again.
- `replay` is a list of MP4 files with ranges, in order. There is more than one if the connection broke. Add
  `?name=` to save one. Replays go after three days with their chat (`seconds` says when), or earlier, oldest first,
  when there is no room for them.

Viewers get streams through this server, never from MediaMTX. They count while their player asks for more, each
person once and the streamer not at all. Whoever is watching is never put out for somebody else.

**News.** `{ "t": "watch_stream", "stream": "<id>", "after": <at> }` says which stream is on the screen, and is
forgotten with the connection; without `stream` it is none. `at` is the chat's newest number the app has. Then
`{ "t": "stream", … }` comes at once and whenever something changes: new and changed `lines` up to number `at`,
`now` and `title` when those changed, and `gone` once it is deleted. With `hole` there were more than 200 lines, and
these are only the newest 100: forget the others, and ask for them if they are wanted.

**Chat.** Lines are up to 500 characters, in order of `n`; `changed` is the number of a line's newest change.

| Action | |
|---|---|
| `stream.say { stream, line, text }` | While it is live. Apps send a line now or not at all: it isn't kept for later like a message. Sending the same `line` again is safe |
| `stream.unsay { stream, line }` | One's own, or anyone's for the streamer and the admins of the server |
| `stream.mute { stream, account, minutes? }` | The same people. It holds in all of the streamer's chats, for good without `minutes`, and deletes what they wrote in this one |
| `stream.unmute { streamer, account }` | `get stream.muted {}` lists the people one has muted |

`get stream.lines { stream, before }` gives a hundred older ones. The chat stays with the replay. What admins do to
others' streams is noted in the server's own list.

**What isn't there:** telling followers that someone went live, streams for a Space or for followers only, and a
picture of a stream unless the streamer sets one.

## Voice

A channel of the kind `voice` has a call, and messages like any other. A server that has calls says `voice`
among the `features` of its `welcome`.

**Getting in.** `get voice { space, channel }` is answered by `{ "address", "token" }`: where the Space's own
LiveKit is, and a token for one room and one account, good for ten minutes. The server makes it after `can`,
with `voice.join`, and it says what they may send: `voice.speak` the microphone, `voice.video` a camera and
`voice.screen` a screen with its sound. The room is the channel's ID, and the name in it the account's. Someone
from another server connects to the Space's own LiveKit too. An account is in one call at a time: joining
another, or the same from another device, ends the first.

**Who is in** comes as `voice.joined { channel, account, name }` and `voice.left { channel, account }` in the
Space's log, only to those who can see the channel, and as `calls` in its snapshot. LiveKit's webhook
(`POST /api/v1/voice/news`, signed by it) only tells the server where to look. The server then asks LiveKit who
is there, and looks at everything once a minute besides, so lost or late news leaves nothing wrong for long. An
app that is being closed says so with `POST /api/v1/voice/leave { "channel" }`: LiveKit alone would wait
a while for it to come back.

**Muted and deafened** is what someone's app says of itself: `voice.state { space, channel, muted, deaf, screen }` while they are in that call
(otherwise `not_found`), again when it changes and after each time they join. Whoever sees who is in hears of it as
another `voice.joined` with `muted`, `deaf` and `screen` (they share one), which are left out when they aren't so, and all are among the `calls` of the snapshot.
An older server doesn't know the action, and an app shows nothing then.

**Losing it.** Whoever may not be in the call any more is taken out: kicked, banned, timed out, signed out of
the app they are in it with, or without `channel.see` or `voice.join`. Losing one of the other three takes away
what it lets them send, at once.

**Moderating.** `voice.mute { space, account, muted }` keeps a member from speaking in all the Space's calls,
and `muted` is part of the member. Leaving and coming back doesn't end it. Taking it back doesn't turn their
microphone on: they do that. `voice.move { space, account, channel? }` sends the person's apps a frame
`{ "t": "move", "space", "channel" }`, and the one that is in the call goes on in that channel; without
`channel` it takes them out. They have to be allowed into the channel themselves. Both go in the audit log, and
neither works on someone at or above one's own role.

**Playing something together.** Apps in a call tell each other what everyone watches or listens to, as LiveKit data with the
topic `purrlor.together`: JSON, either `"ask"` or `{ "now": { step, by, play? } }` with
`play: { link, listen, playing, at }`. The server isn't asked and keeps nothing; it lets those send data who have `voice.speak`
and aren't muted. Each app plays the link itself, and `at` is where it is, in seconds, when the message is sent: whoever
gets it counts on from there, so no clocks are compared. A change has a `step` one higher than the one before; of two with the same
step the higher `by` counts, so everyone ends with the same. Without `play` it was stopped. Whoever has something on tells each
person who joins, and `ask` is for someone who was away for a moment. A link is a YouTube video, or a file of any site over `https`, which an
app fetches only after its person agreed to that site. An app refuses anything else.

Calls are encrypted between each device and LiveKit, and not beyond it: the server's owner could listen in.

## Media

**Uploading.** First `get upload { upload: <new id>, size }`, which answers with a signed query, good for an
hour for that account, upload and size. Then `POST /api/v1/media?upload=&size=&at=&width=&height=&<query>`
with the bytes from `at` on, at most 8 MB a request. The query alone signs it in (so the desktop app can
send from its own page), and a signed request is taken from any origin. The answer is `{ "have": n }` while
there is more to send, also when `at` isn't where the server is, and the file's `{ "media", "type", "size",
"width", "height", "blur" }` at the end. `width` and `height` are only used for video. An account may upload 1 GB
at once (or two of the largest videos, if that is more) and then about 1 GB an hour, a file counting as 2 MB at
the least. A file may be up to the upload limit; an MP4 or WebM up to the video limit, but what is over the
upload limit can only be the file of a video post (elsewhere `too_large`). The server tells apps both on
connecting (`limits.upload`, `limits.video`). It has at most 10 unfinished
uploads, and a request that sends nothing for 30 seconds is ended.

The server decides the type from the content. It removes metadata from JPEG, PNG, GIF and WebP pictures
(keeping colour profiles and which way up), without compressing them again, so animations keep playing, and
makes a thumbnail and a blurhash. It refuses pictures over 25 MB, 40 million pixels or 16,384 a side,
animations over 2,000 frames or 600 million pixels in all, damaged ones, and HEIC, AVIF and TIFF, whose
metadata it can't remove. In MP4 and QuickTime files it blanks the parts that say where and with what they
were made; a track that a camera adds for that, as some action cameras do for GPS, stays. Two pictures are
decoded at a time. Anything it doesn't know, SVG and HTML among
them, is `application/octet-stream`.

A file is stored once, under its BLAKE3 hash, however many upload it, and the answer is the same whether
the server had it already.

**Fetching.** `get media { media: [up to 100] }` answers `{ "addresses": [{ "media", "query" }], "seconds" }`
for those the person may see now, and nothing for the rest. A person may see a file that they uploaded
within the last day, that is an emote of a Space they're in, that is in a message (or its embed) in a
channel they can see, that is in a post they can see or its comments (a video's thumbnail among them), that is in a story that still lives, or that is on a profile. `GET /media/<server>/<hash>?<query>[&size=thumb&name=]` serves it, with ranges. An
address works for one to two hours, and the server checks on **every** request that its account may still
see the file. What a signed-out visitor may open is under [Signed out](#signed-out).

Files are served with `nosniff` and a policy that allows no scripts. Only pictures, sound and video open in
the page; the rest is a download. Files in [DMs](#dms) are encrypted by the app first and have
no thumbnails. Answers may be read by any page (`Access-Control-Allow-Origin: *`): the address is what lets someone in,
and the desktop app's page is another site.

**Keeping.** A file is deleted when nothing refers to it: no message, embed, emote, post, comment, story or profile, and no upload from
the last day. Deleting a message deletes its files at once, if nothing else uses them.

### A Space's picture

`space.change` with `icon` gives a Space a picture that was uploaded, and an empty one takes it away. It is in `Space` as `icon`. Whoever has
an account may see it, as with a profile's: lists of Spaces to join and invites show it.

## Emotes

A Space has up to 200 custom emotes, each with an ID, a name (1 to 100 letters, digits, `_`, `+` and `-`; capitals make another name; unique in the
Space) and a picture of at most 512 KB. With `emote.manage`: `emote.add { space, emote, name, media, used? }`,
`emote.rename { space, emote, name, used? }` and `emote.delete { space, emote }`. They are Space state like roles
(`emote.changed`, `emote.deleted`, and in snapshots), and each change is in the audit log.

In a message an emote is `<:name:hash>`. It is drawn if the Space has an emote with that file, whatever it
is now called, and otherwise as `:name:`. A message of nothing but up to 27 emotes draws them larger.

`used` is `emote`, `sticker` or `both`, and `emote` when it is left out. A sticker isn't offered among the emotes but by itself. It is
sent as a message of nothing but `<:name:hash>`, and drawn large. An app that doesn't know of stickers draws it as an emote.

## For everyone

What a server has for everyone is in no log. `get directory { known }` answers with `mark`, the `directory` if `mark` isn't the one
that is `known`, what the one who asks was `given`, and whether they may `share` emotes. An app keeps the directory and asks again
every ten minutes, and when it meets an emote it doesn't know. The directory has:

- `emotes`, each with whose it is (`by`). Anyone can use them everywhere, as `<:name:hash>`, and react with them. `emote.share { emote, name,
  media, used }` adds one to those of the whole server and `emote.unshare { emote }` takes out one's own. A name is there once. One
  that an admin hid is in no directory, its file is shown to nobody for it, and its owner can neither take it out nor share that
  picture again (`forbidden`). An admin can also stop someone from sharing, and let others look after the emotes (`keeps` in
  the answer): those do that too, except to admins and each other, hide and show single
  ones, and take out all of one person's, also of another server's, whose are hidden here.
- `badges` (`id`, `text` of up to 4 letters, digits or `!?*+$#&`, `color`) and `worn`: who wears which, in their order. Only the admins make
  and give them. `badges.wear { badges }` puts one's own in order; those left out aren't worn.
- `projects`: what bugs can be reported of.

Of two emotes with one name the Space's is meant, then the server's own, then those of other servers.

`bug.report { report, space?, project, text, app }` tells the admins of a bug: of the server whose Space it is, or else of one's own.
They get a notice. It is in no channel. `app` is what the app says of itself. A project that isn't one is `not_found`.

Servers ask each other for theirs the same way (`PeerAsk::Directory`), at most every ten minutes, and only when someone here asks. Of
another server only its own people, badges and emotes are believed. Admins can hide an emote of another server here.

## Between servers

Each Space, DM, post and account belongs to the server where it was made, and that server has the final word.
Others keep a copy and follow its log. The copy lies in the same tables, so reading it is no different and
never waits for another server. Frames are CBOR, as with apps, and `protocol/src/peers.rs` has them as types.

### Knowing each other

`GET https://<server>/.well-known/purrlor` (JSON):

```json
{ "server": "purr.example", "protocols": [1], "origin": "https://purr.example",
  "key": "<Ed25519, base64>", "calls": "wss://calls.purr.example", "relay": true }
```

Two servers become peers through a relay (below), or because an admin approves each, **on both sides**, on the command line: `purrlor-server peers add <address>`
shows its fingerprint (the first 16 bytes of the key's SHA-256, in groups of four hex digits), and the same
with the fingerprint behind it approves it. The key is then **pinned**: another one counts only once an admin
approves it again. Nothing is taken from, or sent to, a server that isn't a peer. The key is made from the
server's secret, so a server that keeps its secret keeps its key.

Every request is signed as in RFC 9421, over `@method`, `@target-uri` and `content-digest` (SHA-256), in this
form and no other:

```
content-digest: sha-256=:<base64>:
signature-input: purrlor=("@method" "@target-uri" "content-digest");created=<seconds>;nonce="<hex>";keyid="<server>"
signature: purrlor=:<base64>:
```

What is signed is, with one line break between lines and none at the end:

```
"@method": POST
"@target-uri": https://purr.example/api/v1/peer/ask
"content-digest": sha-256=:…:
"@signature-params": ("@method" "@target-uri" "content-digest");created=…;nonce="…";keyid="other.example"
```

More than five minutes off, a nonce seen before, or a time from before the server last started is refused
(`forbidden`). Addresses are `https`, unless the server itself is tried out on `http`. Other servers may have
private addresses, if an admin chose them.

### Relays

A relay is a server with a list of servers that want to know each other. Each server can use any number of them, or
none, and each can be one. It is only ever asked for names: nothing people write goes through it.

A server that uses a relay asks it every five minutes, at the address in the relay's own `/.well-known/purrlor`
(where `relay` is true), with `POST /api/v1/relay`, JSON, signed as above:

```json
{ "listed": true }
```

```json
{ "waiting": false, "nodes": ["purr.example", "other.example"], "blocked": ["bad.example"] }
```

- **The relay believes nobody.** It fetches `https://<keyid>/.well-known/purrlor`, and lists the server only if that names
  itself so and its key signed the request. `forbidden` is for those that fail this, and for banned ones; `not_found`
  says that this is no relay. `listed: false` takes a server off the list. If the relay's admin lets servers in by hand,
  a new one gets `waiting` and no list.
- **Nor does anyone believe the relay.** Whoever hears a new name asks `https://<name>/.well-known/purrlor` who that is, and pins
  the key it finds. So a relay can't put itself, or another, in a server's place, and one that was a peer
  before can't be replaced: another key counts only once an admin approves it.
- Both sides hear of each other from the list, so both take the other as a peer, with everyone's public posts shared.
- **What an admin decides counts for more.** One they removed stays away whatever a list says, and one they approved
  stays whatever a relay bans. `peers everyone <server> off` lasts too.
- **A name that isn't on the list any more ends nothing**, nor does leaving a relay, or a relay that is gone: peers go on
  as they are. Only a name in `blocked` ends a peer, with everything copied from it, and only on servers that have it
  from this very relay.
- The relay leaves out servers it hasn't heard from in 14 days. It lists 2000 at most, and a server takes 500 peers from relays at most.

Nobody chose a peer that came through a relay, so it gets less than others: it is only reached at public addresses (looked
up and checked for every connection), posts, stories and people it tells of are taken up to 3000 at once and then one in two seconds, and
new people of it who come here up to 1000 at once and then one in five seconds.

### Following

Each side opens a WebSocket to the other, `/api/v1/peer/live`, and sends one frame, `hello { protocol,
everyone, calls?, spaces: { <space>: { epoch, n } }, news: { epoch, n }, knows? }`: how far it is in each Space it
has a copy of, and in the list of changes to other things. From then on only the other side sends.

- `welcome { protocol, time, everyone, calls? }`. A follower that says a version of the protocol that isn't spoken gets
  this, with the one that is, and nothing else. A server told a version it doesn't speak waits a minute before it tries
  again.
- `knows` names things that were added later. `signed_in`: it keeps posts with that audience from people who aren't signed in.
  A follower that doesn't say so never gets such a post, and if it had the post from when more people could see it, it gets
  `post_gone`. So the post isn't on that server at all. `thread`: it can be told that `thread` happened, and hears `reply` otherwise.
- A post of an [open Space](#open-spaces) goes to a server with nobody in that Space as one for `signed_in`, with `open` to name the
  Space, and with everything that this asks of the server. Only posts of the Space's own server's people do: for those of others
  it can't speak there. It goes to peers that share everyone's posts, and to those with someone who follows the author or the Space.
- **Spaces and DMs its people are in**, with the numbers of their log:
  `whole { space, at, state }` and then `members { space, members, more }` begin a copy, and
  `batch { space, epoch, from, to, events, state? }` goes on with it. `state` is the Space with its roles, and those of its channels,
  emotes and calls that **at least one of the peer's people can see**. A peer never hears of the others, nor that something
  is left out: a batch only says how far it goes. `state` comes with a batch when who can see what may have changed,
  and is what counts for roles and channels. Each server runs the same `can` over the copy to decide which of its
  people get what. `gone { space }`: none of its people are in there any more, and the copy goes.
- **Changes to other things**: `news { at, news: […] }`, with `post`, `post_gone`, `story`, `story_gone`, `person`
  (name, display name, avatar) and `keys` (for DMs), each as it is now. A peer gets the posts and stories of
  people that its own follow, posts in Spaces its people are in, posts it was shown before, and those of everyone
  if **both** admins turned that on (`peers everyone <server> on`), which also puts them in the Everyone feed and in WATCH.
  A new peer begins with those of the last 30 days, 500 at most. Reading a person's profile or feed asks their server for more and keeps
  it. Copies nobody has a use for go after 14 days.

A copy has the messages of the last days at first. Older ones are fetched when someone looks for them, a page at a time,
and kept.

A Space's server can't put people of another one into it: they only count as members there if they asked to be
(or if it is a DM without anybody they blocked, as for people of one server; a server that came through a relay can
start only so many).

### Acting

What someone does to a thing that lives elsewhere is passed on by their server, in the body of
`POST /api/v1/peer/ask`, and is answered with a frame like an app gets (`done`, `got`, `history` or `error`):

```json
{ "ask": "do", "as": { "id": "…", "name": "@luna:other.example" }, "session": "…",
  "action": "message.send", "data": { }, "known": [ ] }
```

`known` has the files in it, which the home server fetches from there. The app hears `done` once the change has
come back in the copy, so what it did is there when it looks (after ten seconds without the copy it hears `done` all
the same). The other requests are `get` (a query, for one
person), `before { space, channel, before }`, `keys { accounts, claim }`, `find { text }` (its own people whose name
has this in it, without saying who looks; a server that doesn't know it answers `bad_request`),
`spaces { text }` (its public Spaces, likewise), `comment { post, comment }` (one that everyone with an account may see, with the post it is on, to
show it in a post here: from then on that server hears `comment { … }` when it changes and `comment_gone { id }` once it isn't for everyone any more), `faces { names }` (how to show up to 100 of its own people, answered like `find`) and `tell`:

- `happened { id, account, what, by, at, post, about?, quote?, remark?, text }`: someone commented on, answered, liked, reposted or
  mentioned one of yours. The `id` counts once, however often it is told.
- `open { account, by, at }`: an artist one of yours waits for takes commissions again.
- `invited { account, invite, space, name, by, at }`: someone invites one of yours to a Space of the server that tells. `uninvited { account,
  invite }`: that is off, because it was withdrawn, or declined by the one it was for.
- `move { account, space, channel }`: a moderator moves someone in a call.

`tell` waits in a queue, one for each server, for up to 7 days. The others don't: they answer `home_offline`.

The home server checks that the name in `as` ends with the asking server's, and then treats them like anyone else.
**A server can speak for its own people and nobody else's.** Its admin can therefore act as, and read what is visible to, anyone with
an account there. That is true of any such system. A relay's servers are strangers in this sense: what they can do is what anyone
who signs up here could, and an admin who doesn't want that uses no relay, or one that lets servers in by hand.

- **What it says of itself:** a Space that lives elsewhere has the name of its server as `server`, wherever a Space is described.
- **Joining:** an invite to a Space elsewhere is `/invite/<id>@<server>`, and `space.join` and `get invite` take `server`.
- **DMs** between two servers live on the one of the person with the smaller ID, groups on the one of who began it.
  Their keys go from server to server, and are checked by the apps as always.
- **Files:** `GET /api/v1/peer/media/<hash>[?as=<account>]`, for a file that person may see, or one that was lent with
  something someone did. Up to 20 MB are fetched whole when someone first looks and kept, and larger ones are passed on while they
  come. The hash is checked, and what kind of file it is decided again. An app only ever talks to its own server.
- **Calls** go to the LiveKit of the Space's server. A server's page may only connect to the ones its peers named.

### When a server is away

- **Its Spaces and DMs** can be read from the copy, back to where it goes. Acting answers `home_offline`: the app keeps
  what was written and sends it when it works again. Calls there don't work.
- **Its people's posts** stay in the feeds. Liking and commenting wait in the app like messages.
- When it is back, each side goes on from its numbers, or begins a copy again if it is too far behind. If a server was put
  back from a backup, its numbers go back too: `purrlor-server restored` raises the `epoch` of every log, and a follower that sees a
  new one begins again.

A **deletion** reaches every server with a copy, and a Purrlor server carries it out. A modified one could ignore it, and
the app doesn't promise otherwise. **Removing a peer** (`peers remove <server>`) ends the connection, takes its people out of Spaces here,
and deletes what was copied from it.

### What isn't there

- Moving a Space or an account to another server.
- Live streams of peers. Reposts of something elsewhere, a post or a comment, aren't counted there.
- Starting a group DM needs every server of the people in it to answer.
- Someone could be in two calls at once, on two servers.
- A message deleted before a server first heard of it leaves nothing there, not even that it was deleted.
- A picture nobody on a server has looked at isn't there while its home is away.
- **A Space's server is trusted with that Space.** It could write something there under the name of someone from elsewhere. Outside its
  own Spaces it can't, and it can't in DMs, which apps check themselves.

## Changing the protocol

- **Additions don't change the number.** New fields and new kinds of event can come at any time. An
  app ignores fields it doesn't know. It keeps events it doesn't know, unshown, so an update can show
  them.
- **Optional things** are names in `features`, used only if both sides list them.
- **Anything else** raises `protocol`. A server speaks its own version and the one before it, for apps
  and for peers, so servers needn't update on the same day.
- The shared crate keeps an example of each frame and event of every version still spoken, and a test
  reads them all.

## Limits

| What | Default |
|---|---|
| Frame | 1 MB |
| Live connections of one person | 100 |
| Questions waiting for other servers | 108 on one connection |
| Actions | 10 a second per person, bursts of 30 |
| Messages | 5 in 5 seconds per person per channel |
| Saying that one writes | 2 a second per person, bursts of 20 |
| Read marks | the 200 furthest when a channel is opened, then 50,000 a second for everyone in it together |
| Opening channels and fetching history | 10 a second per person, bursts of 50 |
| Channels in a Space, roles in a Space | 500, 100 |
| An upload | 100 MB (`PURRLOR_UPLOAD_LIMIT`, in MB) |
| The file of a video post | 500 MB (`PURRLOR_VIDEO_LIMIT`, in MB) |
| Uploaded by one person | 1 GB at once (or twice the largest file), then about 1 GB an hour |
| Videos of one person | 500 |
| Stories | 10 per person, then 3 a minute; 30 at a time, 200 characters |
| Files in a message, embeds of a message | 10, 3 |
| Custom emotes in a Space, size of one | 200, 512 KB |
| Emotes for everyone | 50 per person, 1,000 on a server, 512 KB each |
| Badges | 200 on a server, 5 per person |
| Bug reports | 2,000 characters; as many as reports |
| A Space's news | 10,000 characters |
| Events coming up in a Space; characters of a title, of what it is about, of a place | 200; 200, 4,000, 500 |
| Reminders of one person | 200 |
| Webhooks of a channel, characters in a webhook's name | 10, 80 |
| Messages of a webhook | 10, then 30 a minute |
| Searches | 1 a second per person, bursts of 10 |
| People and roles one message mentions | 25, 10 |
| Push subscriptions of one person, of one session | 10, 1 |
| Registering a push subscription | 1 in 5 seconds per person, bursts of 20 |
| Pushes being sent | 32 at once on the server, 1 per person |
| Pushes waiting | 20,000 on the server, 50 per person, 100 messages gathered into one; more are dropped |
| Posts | 10 per person, then 3 a minute |
| Comments | 10 per person, then 30 a minute |
| Files in a post or comment, characters in a comment | 4, 2,000 |
| People one person follows | 2,000 |
| Things one person covers for themselves, posts they mute | 5,000, 5,000 |
| Words one person listens for, characters in one | 30, 50 |
| A profile's page | 40 blocks, 40 pictures, 480 links, 200 albums with 200 pictures, 20 records with 100 songs, 8000 characters in a text, 256 KB in all; 4000 videos in 20 lists; 12 offers, 40 commissions in 8 steps |
| People in one picture | 20 |
| Links read for embeds | 30 at once per person, then 1 in 2 seconds; 8 at once on the server, 2 per person |
| People in a group DM | 25 |
| Starting DMs and adding to them | 20 per person, then 1 in 50 seconds |
| An encrypted message | 128 KB |
| A frame between servers | 4 MB |
| Things people do on other servers | as many as here, counted on both |
| Copied for a new peer | 500 posts of the last 30 days |
| Failed sign-ins per address | 20 in 15 minutes |
| Pages and posts asked signed out, per address | 2 a second, bursts of 60 |
| Files asked signed out, per address | 10 a second, bursts of 200 |

An admin can change these.

## Decided here

- **Roles stack** and can be set per channel. Today a person has one level.
- **Events are kept for 30 days**, so an app away longer gets snapshots.
- **An archive for old DMs**, written by the sender, which gives up MLS's protection of old messages to never lose history.
- **MLS groups are replaced and not changed**, which costs a larger message now and then and leaves no state to repair.
- **DM files have no server thumbnails**, because the server can't see them.
- **A file is opened by a signed address, or by what shows it to everyone**, and either is checked on each request.
- **No disk quota per person** yet, only the rate at which they can upload.
- **A Space is at `all`** until someone chooses otherwise, as in the Purrlor before.
- **Pushes say who, where and a short preview**, since only the device can read them.
- **Anyone can follow anyone** who hasn't blocked them. Approving followers is in no task yet.
- **Comments have no link previews**, and don't appear by themselves while a post is open.
- **Signed out, one sees only what was chosen for everyone**: public posts, and pages that were switched on.
- **A video is a post**, so that there is one way to say who may see it, comment on it and take it down.
- **Search on WATCH finds public videos only**, like the list it sits over.
- **Who watched what is kept for one day**, the least that counting a person once a day needs.
- **A story that waited a day is not sent.** It would arrive as new.
- **Both admins approve a peer**, on the command line, and compare a fingerprint first.
- **Everyone's public posts go to a peer only if both want that.** Otherwise it gets those of people its own follow.
- **An app only talks to its own server**, which fetches files from others, so nobody elsewhere learns an address.
- **A push that is waiting is lost on a restart.** The message is still unread when the app is next opened.
