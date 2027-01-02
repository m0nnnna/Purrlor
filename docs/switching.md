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
  server until the new one has the address: a backup and an import, some minutes. What is sent meanwhile stays at "Not sent".
- **The old Purrlor stays**, at `/old/` of the same address, to read in. Where one would write it says so and leads to the latest version,
  and the new one has "The old Purrlor" in the menu on one's own icon. So one can go back and forth.
- **Whoever was signed in stays signed in**, once, in a browser that had the old one open. Their password is still asked for before
  anything that needs it.
- **Whoever has the old one open** during the switch gets a window that leads over, within five minutes or when they look at it again.
- **DMs and encrypted channels** still have to be brought by each person, since only their browser can read them. The new Purrlor offers
  it on its home page, and one button in the old one does it, without a file. **There is no date by which they have to**: it works for as
  long as the old one is there.

## All of it in one day, on one machine, with nginx on another

The new Purrlor runs beside today's until the switch and after it. Three machines are named here:

- **the server**: where today's Purrlor runs, in `/opt/purrlor`. The new one gets `/opt/purrlor-next` there, and the command `purrlor-next`.
- **nginx**: what stands in front, with the certificates. If it is on the server itself, do its steps there.
- **the builder**: any faster machine with Docker and a checkout, which builds the new server's image.

The names are examples: people open `purr.example`, the Matrix server is `matrix.purr.example`, the new one is tried at `new.purr.example`, and
its calls are at `calls-purr.example`. What is said to be there after each step has to be there before the next one.

### 1. Before anything else

- **Two DNS records**, for `new.purr.example` and `calls-purr.example`, to where `purr.example` leads, and **a certificate** on nginx that covers both.
- **The router** forwards these to the server, beside today's 7881 and 7882: **7981/tcp and 7982/udp** (calls), **1936/tcp** (OBS) and **8190/udp**
  (streams from a browser). If today's has a relay for calls (`turn:` in its `deploy/livekit.yaml`), the new one gets one too: **3479/udp**. If it sends one of them to another machine, such as a test server, choose another: step 3 says how. Each
  has the same number on both sides.
- **Room** on the server: about five times what today's Purrlor holds, and 3 GB. Step 3 measures it, and stops if it isn't there.
- **Who you are on today's Purrlor**: that name becomes the admin.

### 2. Today's Purrlor gets its last version

It brings the page that is left at `/old/`, the notice for pages that are open on the day, and a backup that stops Matrix for a second or two only.

1. Merge the rebuild into `master`, **with a merge commit** ([releases.md](releases.md)). GitHub builds the images in about half an hour. Nothing else is released by
   it: no desktop, Android or terminal app, and no server changes by itself.
2. On GitHub, make the package `purrlor-server` public, once: [releases.md](releases.md) says where. Until then no server can download it, which this way doesn't need, but
   later updates do.
3. On the server:

```sh
cd /opt/purrlor
sudo purrlor backup
echo PURRLOR_MOVING=on | sudo tee -a .env
sudo purrlor update
```

**There now:** `curl -s https://purr.example/config.json` has `"moving":"on"`, `https://purr.example/old/` opens, and people notice nothing. If `moving` is empty:
`sudo purrlor restart web`. A page that was open since before this won't see the notice on the day, and needs a reload then.

**Tell people** when it closes, for how long (step 5 measures it), and that a message that stays at "Not sent" has to be written again afterwards.

### 3. The new one, beside it

On the builder, from the merged `master`, into a folder that the server can read:

```sh
git checkout master && git pull
crates/deploy/push.sh /mnt/deploy/purrlor-rust
```

On the server. **A clone of its own**, never the folder of today's Purrlor, whose updates would move the other one:

```sh
sudo git clone https://github.com/m0nnnna/purrlor /opt/purrlor-next
sudo SETUP_IMAGES=/mnt/deploy/purrlor-rust bash /opt/purrlor-next/crates/deploy/setup.sh
```

It finds today's Purrlor and takes ports of its own. It asks whether an old Purrlor will be brought over (**yes**), the server's name (**`purr.example`**, which
can't be changed later), the address to try it at (`new.purr.example`), HTTPS (**front**), the address nginx reaches this machine at (it suggests today's), calls and
their name, the public address, a relay for calls (it suggests what today's has; `none` for its name unless you want what [server.md](server.md), "Strict networks", says), a relay between servers, and nightly backups (**no** for now). It makes **no account**: one with a name that somebody has on today's would be in the way of theirs, and
then nothing can be brought over. If a port is given away on the router, put `SETUP_RTC_TCP=17981`, `SETUP_RTC_UDP=`, `SETUP_RTMP_PORT=`, `SETUP_WEBRTC_PORT=` or `SETUP_TURN_UDP=` before `bash`; it can be run again with them.

Without the folder, leave `SETUP_IMAGES` out and answer `edge`: then the image comes from GitHub, if it is built and public. Nothing is ever built
on a machine that today's Purrlor runs on unless one says so.

**There now:** `sudo purrlor-next status` says `ok` twice, and `sudo purrlor status` says the same of today's as before.

### 4. nginx learns of it

`setup.sh` made a folder with all that nginx needs until the end. Copy it from the server to nginx's machine, and there:

```sh
scp -r root@<the server>:/opt/purrlor-next/crates/deploy/switch /root/switch
cd /root/switch
sh nginx.sh prepare /etc/nginx/conf.d/purrlor.conf purr.example matrix.purr.example
```

The first file is the one that has today's Purrlor in it (on Alpine often `/etc/nginx/http.d/purrlor.conf`). Both names have to be in that one file: if they are in two, put those together first, and see that nginx still takes it. If the token server has a name of its own, give it as a fourth. This changes nothing:
it shows what closing will change, and which certificates are missing. If yours are elsewhere, as one that is for all the names:

```sh
sed -i 's#/etc/letsencrypt/live/[^/]*/#/etc/letsencrypt/live/purr.example/#' new.conf trial.conf
sh nginx.sh trial
```

Each step is checked with `nginx -t` first, and if nginx won't take it, everything is put back. A warning about a "conflicting server name" on port 80 is harmless.

**There now:** `sudo purrlor-next doctor` on the server says "Everything answers.", and `https://new.purr.example` shows the new sign-in page. Calls are only proven by a call, in step 5.

### 5. Trying it

On the server. Note how long both take: that is how long writing will pause.

```sh
time sudo purrlor backup                                   # says which file
time sudo purrlor-next import /opt/purrlor/backups/purrlor-20270101-120000.tar.gz
sudo purrlor-next user admin mochi --reason "runs the server"
```

People can go on writing on today's: it is only read, and a **copy** of it is started for the import, which nobody else can reach. `PURRLOR_OLD_SERVER` in
the new one's `.env` stays that copy for good, and **must never be today's own server**: the importer gives itself a key there that opens everyone's account, and
everyone who signs in on the new one for the first time is signed in there too.

**Look:**

- The importer counts everything on both sides and fails if something isn't accounted for. Read the lines that start with a minus: each says why something stayed behind.
- Sign in at `https://new.purr.example` with your name and your old password. Look at a channel far back, a private one, a post with pictures, a profile and a video.
  **Call someone** who isn't in your network, and share a picture.
- Read `https://new.purr.example/terms.html`. Your `custom/terms.html` comes along into `/opt/purrlor-next/crates/deploy/custom/`. It was written about the old Purrlor, and some of it
  isn't so any more: private channels aren't end-to-end encrypted here, only DMs are. `crates/deploy/terms.html`, the sample, says what this one does. Once you have changed it, no import touches it again.
- Under "Settings" the importer says which settings came along, and which you have to make yourself.

> **Stop here unless all of it is right.** Nobody has noticed anything yet, and it can stay like this for days or weeks: everything that is tried on the new one is replaced by the last import.

### 6. Closing today's

On nginx's machine:

```sh
sh nginx.sh closed
```

People can still read, sign in and move their messages. What they send stays at "Not sent". Webhooks are told to come back in five minutes (503 with `Retry-After`): many do, and by then the new one takes
them at the same address. Calls and streams that are on go on until someone leaves, and no new ones start.

**There now**, from anywhere:

```sh
curl -s -o /dev/null -w '%{http_code}\n' -X PUT -d '{}' https://matrix.purr.example/_matrix/client/v3/rooms/x/send/m.room.message/1     # 403
curl -s -o /dev/null -w '%{http_code}\n' -X POST -d '{}' https://purr.example/api/webhooks/x/x/x                                        # 503
curl -s -o /dev/null -w '%{http_code}\n' https://purr.example/                                                                           # 200
```

**It stays closed from now on**, unless you go back.

### 7. Everything again

On the server:

```sh
sudo purrlor backup
sudo purrlor-next import /opt/purrlor/backups/<that file> again
```

`again` is needed if somebody wrote on the new one while it was tried, and harmless otherwise. **There now:** every number is at least as large as in step 5, the import says "Done.", and what was said
last on today's is there at `https://new.purr.example`. If not, open today's again (`sh nginx.sh trial`) and find out why first: nothing is lost.

### 8. The switch

On the server, then on nginx's machine, right after each other:

```sh
sudo purrlor-next switch        # it is at https://purr.example from now on, and shows the way to /old/
```
```sh
sh nginx.sh switched            # and the address leads to it
```

**There now:** `sudo purrlor-next doctor` says "Everything answers.". Then look yourself, at `https://purr.example`: sign in, write something, call someone, open a link to someone's page that was shared before, and open
`/old/`. From the moment people write on the new one, **never import again**: it would replace what they wrote. `purrlor-next import` refuses it from now on.

### 9. The same evening

```sh
sudo purrlor-next backup                            # the one that has the copy of the old server in it: keep it, also elsewhere
sudo purrlor-next backup schedule daily             # every night, without that copy, which never changes
sudo purrlor-next backup copy-to me@host:/path      # if today's had that
sudo purrlor-next alerts https://…                  # if today's had that
sudo purrlor-next relay                             # which relay is used, and within minutes, that it answered
sudo purrlor-next update --edge                     # follow every change, once the package is public
sudo purrlor backup schedule off                    # today's doesn't change any more
```

Whether anyone can make an account is under Server admin in the app, and off until you change it. `purr.meowops.net` is a relay itself, and has to switch first for the others to find each other.

`crates/dev/switch.mjs` does all of this on one machine, with these scripts, a webhook and a message that come while it is closed, someone who has the old one open and writes in an encrypted DM before, and the way back.

### With more time

The same steps, with days between them. What one day doesn't give: a second trial import some days after the first, which shows how things grow and how long the real one will take; pages that people leave open get the version that
notices the switch (step 2) by themselves; and there is time to hear from a few others who tried the new one. Nothing is lost for it in one day: messages in DMs can be brought later, for as long as `/old/` is there.

### On two machines

If the new one gets a machine of its own, everything is the same but for this:

- Step 3, on the new machine: `setup.sh` can't find today's Purrlor, so say **yes** when it asks whether one will be brought over, and give the address at which nginx reaches today's machine when it asks for that
  (`SETUP_OLD=yes SETUP_OLD_AT=192.0.2.10`). That is `BIND_ADDR` in today's `.env`, and can't be `127.0.0.1`.
- Steps 5 and 7: copy the backup over first (`scp`), and import it from there. The old server's image has to be as new as today's or newer, which it is unless you set `OLD_IMAGE`.
- The ports are the usual ones (7881, 7882, 1935, 8189), and one router can send each only to one machine. While today's has calls, take others: `SETUP_RTC_TCP=7981 SETUP_RTC_UDP=7982`, and `SETUP_TURN=yes SETUP_TURN_UDP=3479` if today's has a relay for calls, which `setup.sh` can't see here.
- Only nginx's machine should reach the ports that it sends to, on both.

**What goes on working by itself.** People sign in with the name and password they had. Links that were shared lead to
the same thing: `/@name`, `/@name/post/…`, and the join link of a public Space, which has become an invite that its
managers can delete. A link to a video, an album, a song or a kind of commission leads to that, and to the person's page if it didn't come along. The desktop and Android
apps people have open the new Purrlor in their window, since they only show what the server serves; the new apps are
separate downloads until the release that replaces them.

What was chosen in one browser only comes along too, the first time the new one is opened in it: docs/importing.md, "What was kept in the browser". Notifications
go on in a browser that had them, if its person is signed in there.

**What people have to do again:** turn on notifications in the apps, and set up the second step.

## The way back

Until people write on the new server, going back loses nothing, since today's was only ever read. On nginx's machine, then on the server:

```sh
sh nginx.sh trial               # purr.example is today's again, as it was, and can be written in
```
```sh
sudo purrlor-next switch back   # the new one is at new.purr.example again
```

`sh nginx.sh today` takes the new one away from nginx altogether. Whoever had the new one open reloads the page. People whom the new one signed in by themselves are still signed in on the old one.

After people wrote on the new one, what they wrote stays there and doesn't come back to the old one. So decide within the first hours, not days. To try again another day, begin at step 5.

## Afterwards

- **Keep the copy of the old server** (`old` in `compose.yml`) for 90 days, for first sign-ins.
- **Leave today's containers running** for as long: `web`, `matrix` and `token-server` are what `/old/` needs. LiveKit, Egress, Redis and
  the push gateway can be stopped once a day has gone well.
- **Leave the ports and the name as they are.** The new one goes on at ports of its own (8180 and so on) and as `purrlor-next`. Nobody sees that: people come through nginx, and apps are told the ports for calls. Changing them means a
  restart and the router once more, for nothing.
- When it is over, tell people some weeks ahead: with the old one go the messages that nobody brought along. Then take
  `PURRLOR_OLD_APP`, `PURRLOR_OLD_SERVER` and `old` (in `COMPOSE_PROFILES`) out of the new one's `.env`, `sudo purrlor-next start`, the `include` of `purrlor-beside.conf` out of nginx and the blocks of `matrix.purr.example` too, and remove today's Purrlor:
  `cd /opt/purrlor && sudo docker compose -f deploy/docker-compose.yml --env-file .env --profile matrix down`, with `--volumes` once you are sure, which deletes all it held. For the short command from then on:
  `sudo ln -sfn /opt/purrlor-next/crates/deploy/purrlor /usr/local/bin/purrlor`. The router's 7881, 7882, 7885, 3478 and 5349 aren't needed any more.
- **The new desktop and Android apps** (`desktop-v3…`, `android-v3…`) replace the installed ones by their updates. Release
  them only when the servers their users are on have switched: the new apps can't talk to today's Purrlor.
- **The terminal app** of today (`tui-v1…`) stops working with the switch. The new one is released by a tag `tui-v2…`, which can be
  pushed before: it is a file that people fetch themselves.
