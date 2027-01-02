# Security of the new Purrlor

What the Rust server and app protect, what they don't, and what was looked at (R24, 2026-12-30). The rules themselves
are in [protocol.md](protocol.md). **Nobody outside the project has reviewed this yet.** Whoever does can start here.

## Who is trusted with what

| Who | Can | Can't |
|---|---|---|
| Someone without an account | See what is served to everybody, try to sign in | See anything of a Space, a DM or a profile through the app's own interface |
| Someone with one | What their roles in each Space allow, and everyone's public posts | Learn that a channel they can't see exists, or do anything as someone else |
| Moderators | What their role says, on people and roles below their own | Read DMs. They do see what is reported to them, with a few words of it and its author, also from a channel hidden from them |
| The server and its admins | Read channels, posts and files; see who writes to whom in DMs, when, roughly how much, which messages are in a thread or a poll, group names, reactions, pins, and the number of the option someone votes for | Read what DMs say, or what a poll there asks and its options |
| Another server, approved or through a relay | Read what its people may see here, and speak for its own people and its own Spaces | Change or speak for anything here, or for a third server |
| A relay | Name servers to those that use it, and part them from those they have from it. It sees which servers use it | Pass one server off as another, see or change anything people write, or bring back a server that an admin here removed |
| Whoever has the account **and** the recovery key | Read all old DMs. That is what the archive is for | |

A Space is looked after by its own server. Whoever joins one on another server trusts that server with what they do
there, including what it says that they reacted to or voted for.

## How it is done, in short

- **Signing in:** Argon2id passwords, passkeys, authenticator codes that work once, recovery codes. Wrong guesses cost a
  wait per account and per address. A browser has a `__Host-`, `HttpOnly`, `SameSite=Strict` cookie, and requests from
  other sites are refused by their `Origin`. Apps sign in through the system's browser (PKCE). Tokens are stored as hashes.
- **Sensitive changes** ask for the second step again, and tell all the person's devices.
- **Admins** can run the server from the app: everything there needs a sign-in from the last ten minutes and is in the audit log with
  who did it and why. Whoever takes over an admin's account can do all of it, so give admins a second step (Server admin,
  Features). Approving another server makes this one ask an address that the admin typed, also one inside its own network;
  only whether it is a Purrlor server is told.
- **Permissions:** one function, `can` in `crates/protocol/src/can.rs`, decides on the server and in the app.
- **DMs:** MLS between devices; each message has its own key, sealed to every member. Files are encrypted before they
  are sent. An account vouches for its devices, and people can compare numbers.
- **Outside addresses** (link previews, push services): only the public internet, checked after the name is looked up
  and after each redirect (`guard.rs`), also on the way to a proxy (`outgoing.rs`), which is told the address that was checked. With
  `PURRLOR_PROXY_NAMES=on` it looks the name up again itself: `docs/server.md` says what that leaves open.
- **Files** come from the app's own address with `nosniff` and a policy that runs nothing. Only fixed kinds of pictures, videos
  and sound are shown in a page. Where and with what a picture was taken is removed from it.
- **The page** runs only its own scripts, and loads frames of seven players, when someone presses play. In a call, a YouTube video that
  someone there starts plays for everyone, so YouTube sees the addresses of those in the call. A file from any other site is fetched
  only by who agreed to that site. For those, the page's policy allows sound and video from any `https` address.
- **Names aren't secret:** whoever is signed in can find people by a part of their name, here and on the servers this one knows,
  and so can those servers. People are shown by what they like to be called, and who could pass for someone else by it is shown with
  the account's name behind it (`crates/protocol/src/names.rs`); everything that is done goes by the account. Only names, what people like to be called and nothing else are told, at a limited rate.
- **Between servers:** each request is signed with method, address, contents, time and a number that works once. An admin compares
  fingerprints before approving one; one that a relay names is asked for its key over the https of its own name, and keeps it from then on.
  Those are only reached at public addresses, and get less room for posts and people. `crates/server/tests/hostile.rs` is a server that lies,
  and `tests/relays.rs` has relays that do.

## What the review of R24 changed

Nothing serious was found. These were small, are fixed, and each has a test:

- Where an approved server says its calls are goes into the policy of our pages. An address with `;` or `*` in it could
  have broken the web app for everybody here, or let the page connect anywhere.
- Questions from other servers were read whole, up to 4 MB, before it was checked who asks.
- A Space's blocked words weren't looked for when a comment was edited or a post moved into the Space.
- One account could have any number of live connections, and any number of questions waiting for other servers.
- An admin stayed one in connections that were open when that was taken away, and no command took it away.
- The bundled SQLite had a known hole (CVE-2026-119375) in reading damaged files. Only the app writes those it reads.

`cargo audit` (in `crates/`) has no holes left. It warns of libraries that nobody looks after any more, all of them through
others (Dioxus, OpenMLS and the like).

## Known limits

- **An open relay lets anyone's server in**, and with automatic joining that is the usual case. Its people count as strangers, like anyone
  who signs up here where that is open. Someone who takes over a server's domain and is asked for the first time is taken for it.
- **Links in DMs.** Who turns previews on for them lets their own server look those links up, so it learns of them. That is off at first.
- **DMs.** The server can keep a message back, or hand out an older version of an edited one; it can't write one. Reactions,
  pins, votes and the count of answers in a thread are what the server says they are: it could make them up or leave some out. Whoever
  made a poll could write other options with an edit after people voted, as the votes are only numbers; the app doesn't offer that. A report about a DM holds what the reporter says was written, which nobody can check.
- **Devices.** What was opened is stored unencrypted on the device, like all other messages. Someone who copied a device's
  keys can go on reading the DMs it could read, also after it is signed out.
- **"Followers"** isn't private: anyone can follow anyone.
- **A file's address** works for whoever has it, for one to two hours, as long as the person it was made for may see the file. A Space that names the hash of a file that is
  here lets its members here see it: whoever knows the 256-bit hash has seen the file already.
- **Streams over RTMP** aren't encrypted between the streamer and the server, so somebody in between could read the stream key.
- **The .deb's update** is checked and then installed by root from the person's own folder. Another program of the same person
  could swap it in between; that program could as well change anything else of theirs.
- **Whoever comes from the Matrix server** is recognised by an answer that takes longer at their first sign-in, so one can find
  out that a name was used there.
