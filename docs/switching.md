# Switching a server to the rebuilt Purrlor

How a server that people use every day goes from today's Purrlor (`deploy/`, on Matrix) to the rebuilt one
(`crates/`). [importing.md](importing.md) says what comes along; this is the order to do things in, and the way back.
Nothing here happens by itself: no update of today's Purrlor switches anything.

**One name is enough now.** Today a server can have two: the one after the colon (`MATRIX_SERVER_NAME`, such as `matrix.purr.example`) and
the address people open (`purr.example`). Take the address as `PURRLOR_DOMAIN` of the new server: everyone becomes `@mochi:purr.example`,
and the old address isn't needed for anything once the copy of the old server is gone. It can't be changed later.

Other servers know nobody by the new names, so nothing of them comes along ([importing.md](importing.md)). Once both sides have switched
and use the same relay, they find each other by themselves.

## What it is like for people

- **The address answers all the while.** Reading goes on during the whole switch. Writing pauses from closing the old
  server until the new one has the address: a backup and an import, some minutes.
- **The old Purrlor stays**, at `/old/` of the same address, to read in. Where one would write it says so and leads to the latest version,
  and the new one has "The old Purrlor" in the menu on one's own icon. So one can go back and forth.
- **Whoever was signed in stays signed in**, once, in a browser that had the old one open. Their password is still asked for before
  anything that needs it.
- **Whoever has the old one open** during the switch gets a window that leads over, within five minutes or when they look at it again.
- **DMs and encrypted channels** still have to be brought by each person, since only their browser can read them. The new Purrlor offers
  it on its home page, and one button in the old one does it, without a file. **There is no date by which they have to**: it works for as
  long as the old one is there.

## Some weeks before

1. **Update today's Purrlor** and set `PURRLOR_MOVING=on` in its `.env`, then `sudo purrlor restart web`. Pages that are open on the day
   then notice the switch. Account Settings → Your data also has **Move my messages**, for whoever wants a file of them already.
2. **Tell people** the date. There is nothing they have to do before it.
3. **Set up the new server** under a name for trying it, `https://new.purr.example` as `PURRLOR_ORIGIN`, with the
   final name, `purr.example`, as `PURRLOR_DOMAIN`. No other server can find it until that name leads to it, so a relay only starts to
   work on the day. It can be the same machine if it has room: about twice what `backups/purrlor-….tar.gz`
   takes, unpacked. Then `PURRLOR_PORT` has to be another than 8080, which today's web container has, and its ports 7880 to 7882 and
   1935 may be taken by today's LiveKit (`PURRLOR_LIVEKIT_PORT` moves one of them; the others can't be shared while both have calls).

## Trying it twice

1. `sudo purrlor backup` on the old server, `./import.sh <backup>` on the new one, `docker compose up -d`.
2. **Compare.** The importer counts everything on both sides and fails if something isn't accounted for. Read the
   lines that start with a minus: each says why something stayed behind. Then look yourself: a channel far back, a
   private one, a post with pictures, a profile, a video, and sign in as someone with their old password.
3. **Read your Terms of Service.** `custom/terms.html` comes along with the backup, into `crates/deploy/custom/terms.html`. It was written about
   the old Purrlor, and some of it isn't so any more: private channels aren't end-to-end encrypted here, only DMs are. `crates/deploy/terms.html`, the sample, says what this one does. Once you
   have changed the terms here, no import touches them again; until then, each brings the old server's newest.
4. Do both again some days later, with a new backup (`./import.sh <backup>`, and with `again` after it if it says that people did
   something here: it takes that away). The first
   numbers have to be at least as large as last time, and it shows how long the real one will take.

Only go on when two of these were right. Note down how long the backup and the import took.

## The day

1. **Close the old server for writing**, so that nothing is said that the import misses. With nginx in front, as
   `deploy/setup.sh` sets it up: `crates/deploy/old/closing.conf` says where its two files go; then
   `nginx -t && systemctl reload nginx`. People can still read, sign in and move their messages, and get told why
   nothing can be written. **It stays closed from now on.**
2. `sudo purrlor backup`, `./import.sh <backup> again`: `again` takes away what was done here while trying it. The old server is away for a second or two while the copy is taken.
   **Compare** as before. If it isn't right, open the old server again (below) and find out why first.
3. Set `PURRLOR_ORIGIN` of the new server to the address people know and `PURRLOR_OLD_APP=on`, and `docker compose up -d`.
   **From here on never import `again`**: it would delete everything people do on the new server from now on. It refuses while that is on.
4. **Point the address at the new server**: in the proxy, everything of that name goes to the port of the new one,
   with `X-Forwarded-For` set, connections that stay open, no buffering and bodies of 9 MB. Take away the locations of
   today's Purrlor below it (`/api/livekit/`, `/api/push/`, `/api/public/`, `/@…`), and include `crates/deploy/old/beside.conf` in their
   place, which says how. The Matrix server's own address stays as it is.
5. Make yourself an admin: `docker compose exec purrlor purrlor-server admin <name>`.
6. Look: sign in, write something, call someone, open a link to someone's page that was shared before, open `/old/`, and read
   `/terms.html`: it has to be your own.
7. `purrlor-next relay` says which relay is used and, within minutes, that it answered. `purr.meowops.net` is one itself
   (`relay on`, which the installer does there), and has to switch first for the others to find each other.

`crates/dev/switch.mjs` does steps 1 to 4 on one machine, with someone who has the old one open and writes in an encrypted DM before.

**What goes on working by itself.** People sign in with the name and password they had. Links that were shared lead to
the same thing: `/@name`, `/@name/post/…`, and the join link of a public Space, which has become an invite that its
managers can delete. A link to a video, an album or a commission leads to the person's page. The desktop and Android
apps people have open the new Purrlor in their window, since they only show what the server serves; the new apps are
separate downloads until the release that replaces them.

**What people have to do again:** turn on notifications, in the browser and in the apps, and set up the second step.

## The way back

Until people write on the new server, going back loses nothing: point the address at the old one again, take the
`include` of `purrlor-closed.conf` out of its two server blocks, and reload nginx. Whoever had the new one open reloads the page. The old server was only ever read.
After that, what was written on the new one stays there and doesn't come back to the old one. So decide within the
first hours, not days. To try again later, set `PURRLOR_OLD_APP=off` and import `again`: what was written on the new one meanwhile is gone then.

## Afterwards

- **Keep the copy of the old server** (`old` in `compose.yml`) for 90 days, for first sign-ins.
- **Leave today's containers running** for as long: `web`, `matrix` and `token-server` are what `/old/` needs. LiveKit, Egress, Redis and
  the push gateway can be stopped once a day has gone well.
- When it is over, tell people some weeks ahead: with the old one go the messages that nobody brought along. Then take
  `PURRLOR_OLD_APP`, `PURRLOR_OLD_SERVER` and `old` out of `.env`, the `include` of `purrlor-beside.conf` out of the proxy, stop the old
  containers, and delete the old volumes and backups.
- **The new desktop and Android apps** (`desktop-v3…`, `android-v3…`) replace the installed ones by their updates. Release
  them only when the servers their users are on have switched: the new apps can't talk to today's Purrlor.
- **The terminal app** of today (`tui-v1…`) stops working with the switch. The new one is released by a tag `tui-v2…`, which can be
  pushed before: it is a file that people fetch themselves.
