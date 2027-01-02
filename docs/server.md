# Running a server of the rebuild

For the Matrix Purrlor, see [deployment.md](deployment.md). This one is one program, PostgreSQL, and LiveKit and
MediaMTX if you want calls and live streams. The two can run on the same machine.

## Install

You need a Linux machine and a domain name that points at it. The server is downloaded ready to run, for x86-64 and
ARM. Only where it has to be built on the machine itself does that need about 4 GB of memory and swap together. Clone the
repository and run:

```sh
sudo bash crates/deploy/setup.sh
```

It installs Docker if it has to, asks for the server's name, who does HTTPS, and whether you want calls and streams,
makes the secrets, gets the server, starts it, makes your admin account and offers a nightly backup. It is safe to run again.

- **Which Purrlor** it follows: the releases (`stable`), or every change as soon as it is made (`edge`). You can change
  that later. From a clone of another branch than `master` nothing is asked, and that branch is built on the machine.
- **The name** is what comes after people's names (`@luna:purr.example`), and can't be changed. Take the address
  people open, also when you move in from the Matrix Purrlor: they are renamed to it.
- **HTTPS here** means Caddy gets certificates and renews them (ports 80 and 443). **In front** means your own proxy
  does: the installer writes `crates/deploy/nginx.conf` for it, and says what any other proxy has to do.
- **A proxy on another machine** of your network: give the installer this machine's private address, and copy that file over. That port
  has no HTTPS and believes the proxy about who is asking, so only the proxy should reach it.
- **Behind a router**, forward the ports for calls and streams to this machine. They don't go through the proxy. Give the installer the
  router's public address.
- **A relay** is where servers find each other. The installer suggests `purr.meowops.net`; you can name another, say `none`,
  or be one yourself (`own`). See "Other servers" below.
- **Calls** need a second name (`calls.` by default) and ports 7881 (TCP) and 7882 (UDP). **Streams** need 1935
  (TCP) and 8189 (UDP). If ufw is active, the installer offers to open them.
- **A relay for calls** helps people whose network lets neither of those two ports through. It is off unless you say yes, and needs 3478 (UDP). See "Strict networks".
- **Beside the Matrix Purrlor** the command is `purrlor-next`, the compose project is `purrlor-next`, and the ports
  are others (8180 and so on). Nothing of the other one is touched. Only one of them can have ports 80 and 443, so
  the proxy that is there stays in front. To move people over from it, follow [switching.md](switching.md).
- **Two servers of this kind on one machine** don't go: the installer finds the other one and stops before it touches anything. See "Removing a server".

## Strict networks

Some networks, of firms, schools and hotels, let only some things through, and calls don't connect there. LiveKit has a relay for that (TURN). Turn it on by running the installer
again with `SETUP_TURN=yes`, and off with `SETUP_TURN=no`. `purrlor doctor` asks it whether it answers.

- **Port 3478 (UDP)** is the one that networks open for other programs' calls. The relay then works without anything else: open it, and have a router forward it.
- **Port 443, as HTTPS**, for networks that let nothing else through. It needs a name of its own (`SETUP_TURN_DOMAIN=turn.purr.example`), a certificate for it, and nginx in front of the
  server, since something has to take that port and the encryption. With Caddy (HTTPS here) there is only the first.

LiveKit always tells apps to come to port 443 for the name, so no other port does. The installer writes `crates/deploy/turn.conf` for nginx, for a machine that has an address which none of its sites
listens on. If it has one address only, nginx has to look at the name first, before anything is decrypted, and every site moves behind that:

```nginx
# In nginx.conf, beside http { }
stream {
    map $ssl_preread_server_name $purrlor_where { turn.purr.example 127.0.0.1:8444; default 127.0.0.1:8443; }
    server { listen 443; ssl_preread on; proxy_protocol on; proxy_pass $purrlor_where; proxy_timeout 1h; }
    server {
        listen 127.0.0.1:8444 ssl proxy_protocol;
        ssl_certificate /etc/letsencrypt/live/turn.purr.example/fullchain.pem;
        ssl_certificate_key /etc/letsencrypt/live/turn.purr.example/privkey.pem;
        proxy_pass 127.0.0.1:5349;      # PURRLOR_BIND and PURRLOR_TURN_TLS
        proxy_timeout 1h;
    }
}
# In http { }, and in every site `listen 127.0.0.1:8443 ssl proxy_protocol;` in place of `listen 443 ssl;`
set_real_ip_from 127.0.0.1;
real_ip_header proxy_protocol;
```

The relay passes sound and pictures on to this server's own public address. Behind a router, that has to lead back in (NAT loopback, or hairpinning). It relays only for people who are in a call here.

## Your Terms of Service

People see them linked when they sign in or make an account, and find them in the menu on their own icon and above the public posts.
The desktop and Android apps link them where one says which server, and have them in the same menu.

Purrlor comes with a sample only, which says at the top that it is one. Your own are in `crates/deploy/custom/terms.html`: the
installer and `purrlor update` put a copy of the sample there if there is nothing, and then never touch it. Git ignores that
folder, and `purrlor backup` saves what you wrote.

1. Edit `crates/deploy/custom/terms.html`. Fill in everything in `[BRACKETS]`, change what isn't so on your server, and take away the
   note right below `<main>`. As long as it is there, the installer, `purrlor info`, `purrlor update` and Server admin say that the
   terms are still the sample.
2. Save it. It shows at once, without a restart.

The whole page is at `https://<your address>/terms.html`, to link to from elsewhere. It may have styles of its own, but no scripts run in it.
The app shows what is inside `<main>`: headings, paragraphs, lists, tables and links. It leaves out scripts, styles, pictures and forms.

If you can read the file and `purrlor doctor` says that the terms fail, the server can't: `chmod 644` it.

## Looking after it

**In the app**, an admin has **Server admin** (the button with your name, at the bottom left). There one switches sign-ups (with a code, or a confirmed
email address and the mail server for it), calls and
live streams on and off, sets the size limits, the address for OBS and how long replays stay, makes accounts and gives new
passwords, approves other servers and relays, looks after the emotes people share with everyone, makes and gives badges, reads bug
reports (`!bug` in a channel), takes files down, sees what goes wrong and how fast things are, and what the admins did. It takes effect at once, without a restart, and
wins over what `.env` says. The rest is done on the server.

`sudo purrlor help` lists everything. The ones you'll want:

| Command | |
|---|---|
| `purrlor status`, `purrlor doctor` | Is it running, how much is in it; does it answer from outside, and if not, what may be wrong |
| `purrlor logs [service]`, `purrlor restart` | |
| `purrlor update` | The newest Purrlor, downloaded and started (`--check` only looks: exit code 10 means that one is waiting) |
| `purrlor update --stable`, `--edge` | The same, and from then on it follows the releases, or every change |
| `purrlor channel` | What it follows, and where its images come from |
| `purrlor update --back` | Back to the version before, while the new one doesn't answer: see below |
| `purrlor update --from <folder>` | The same, with an image built on another machine: see below |
| `purrlor alerts <url>` | A message (ntfy, Discord, Slack) when it is down or crashed and started again, the disk is filling or a backup failed. Quiet while it updates, restores or imports |
| `purrlor user list`, `add`, `reset-password`, `remove-second`, `deactivate`, `admin` | People |
| `purrlor user email <name> [address]` | Change someone's email address, or take it out |
| `purrlor open-signups`, `close-signups` | Whether anyone can make an account |
| `purrlor signup-code [new\|off]` | The code they need for it. `new` makes another, and the one before stops working |
| `purrlor signup-email on\|off` | Whether they confirm an email address first. The mail server is set in the app |
| `purrlor pages hide <name>` | Takes their page away from everyone, and their public posts from signed-out visitors. Its owner still sees the page, and that it is hidden |
| `purrlor pages off <name>`, `on <name>` | Keeps only their page from signed-out visitors, whatever its owner's switch says. Their public posts stay. In the app both are under Server admin, People |
| `purrlor errors [server\|web\|clear]`, `purrlor metrics` | What went wrong, and how much it does and how fast: see below |
| `purrlor streams`, `streams end`, `delete`, `export <id> <folder>` | Live streams and replays. `export` saves a replay and its chat |
| `purrlor takedown file <address>`, `user <name>`, `album <name> <album>` | Files that nobody is given any more: see below |
| `purrlor media`, `media move <folder>` | Where uploads are, and keeping them on another disk |
| `purrlor audit` | What admins did, and why (`--reason "why"` on anything about a person) |
| `purrlor relay` | Through which servers this one finds others, and who finds others through this one |
| `purrlor peers` | The other servers it knows: approve one yourself, remove one, share everyone's posts or not |

**Deactivating** can't be undone. The person is signed out, can't sign in, and nobody can have the name. What they
wrote stays where others can read it, but their posts are no longer public or in the feeds of everyone, and their
profile is emptied. A Space they own stays theirs, and the command says so.

**Files that may not be here** at all are taken down by their address (in the app, copy the address of the picture), whoever
posted them: from then on nobody is given the file, here or on other servers that ask this one for it, and the same file can't be uploaded again.
What another server fetched before, it may still have. `takedown user` does it with everything someone shows to everyone: the files of their page, of
their public posts and of their streams, but not of messages. `takedown restore` undoes it, until `takedown run` deletes the bytes for
good. Backups from before still hold them.

**Uploads on another disk**: `sudo purrlor media move /mnt/storage/purrlor-media`. The server stands still while it copies. The copy is checked before
it is used, and the old one stays until `purrlor media clean`. `media move default` goes back. Backups hold the uploads
wherever they are. Mount that disk before Docker starts: where it is missing, Docker makes an empty folder, and
`purrlor alerts` says so.

## Errors and metrics

`purrlor errors` lists what went wrong in the server and in people's browsers, the same thing once, with how often and when. Browsers send the error, the
kind of page (`/u/:id`, never whose) and the version to `POST /api/v1/errors` of this server and nobody else, and anyone can turn that off under **Your
data** in their settings. The newest 200 different ones are kept. With alerts on, 5 in the server or 30 in browsers within 15 minutes are told.

`purrlor metrics` says in words how much the running server does and how fast. For Prometheus, `purrlor metrics prometheus` prints the token and
what goes into `prometheus.yml`. The numbers never have names, IDs or contents in them. `purrlor metrics new-token` makes the old token useless.

## Releases, or every change

`stable` moves a server only when there is a release, which says what changed. `edge` is every change on `master`. Each is
downloaded as an image of exactly that version, and is checked before anything here changes. Right after a change it
takes about half an hour until its image is there. Until then `purrlor update` leaves everything as it is and says so.

Going from `edge` to `stable` never goes back to something older, since an older server can't read what a newer one did to
the database. It stays as it is until the next release. `purrlor update --build` builds the image on the server instead, now and from
then on, and `--stable` or `--edge` goes back to downloading. A fork publishes its own images: put where into
`crates/deploy/.env`, as `PURRLOR_IMAGE_REPO=ghcr.io/you/purrlor-server` (in small letters). More in [releases.md](releases.md).

**If a new version doesn't answer**, `purrlor update` says so, and `purrlor logs purrlor` shows why. The version before is kept until the new
one has answered once. `sudo purrlor update --back` goes back to it, with its scripts and settings. The next `purrlor update` takes the newest again, so wait
until there is one that mends it.

**Going back isn't always possible.** Some versions change the database when they first start, and what came before can't read it then. `--back`
looks, says so, and changes nothing. Nothing is lost in that case either, but the server stands still until there is a version that mends
it. An older backup doesn't help: it brings back older data, not an older Purrlor. Once a new version has answered, there is no going back with
this command at all.

An update that was interrupted (`purrlor update --check` and `purrlor status` say so) is finished by running it again.

## Building on another machine

Building takes a slow machine long. A faster one, with Docker and a checkout of the same branch, can do it and leave the image in a folder that both reach, such as a
network drive:

```bash
crates/deploy/push.sh /mnt/deploy/purrlor-rust
```

On the server, with the path that the folder has there:

```bash
sudo purrlor update --from /mnt/deploy/purrlor-rust
```

Or with the script that lies beside the image. It first copies the image into the server's own folder (`images/` in the clone, the newest
two), also works where the server is older than this, and is run again for each new image:

```bash
sudo bash /mnt/deploy/purrlor-rust/update-from-share.sh /opt/purrlor-test
```

Both remember the folder, so afterwards `crates/deploy/push.sh` and `sudo purrlor update` are enough. What is built is the newest commit, which has to be pushed, since
the server gets the scripts and settings of the same version with git. A file that is damaged or half copied isn't loaded, nor an image older than what runs.
`purrlor update --build` goes back to building on the server, and `--stable` or `--edge` to downloading. For a new server, `SETUP_IMAGES=/mnt/deploy/purrlor-rust` before `setup.sh` does the same
from the start (`sudo SETUP_IMAGES=… bash crates/deploy/setup.sh`).

**Whoever can write to that folder decides what the server runs.** Let nobody else write there.

## Other servers

Servers that use the same relay get to know each other by themselves, within about five minutes: people can join Spaces on the others,
write to people there, and everyone's public posts are shared. Nothing that people write goes through the relay. It only keeps the list
of names, and each server asks the others itself who they are ([protocol.md](protocol.md), "Relays").

| Command | |
|---|---|
| `purrlor relay` | What is used, whether it answers, and who uses this server |
| `purrlor relay add <server>`, `leave <server>`, `none` | Use one more, one less, or none. Servers you know already stay |
| `purrlor relay on`, `ask`, `off` | Be a relay with a list of your own: for anyone, for those you let in, or not any more |
| `purrlor relay let <server>`, `ban <server>`, `unban <server>` | Who is on your list. A ban reaches everyone who has that server from you |
| `purrlor peers remove <server>` | Have nothing to do with a server, whatever a relay says |
| `purrlor peers add <address>` | Know a server without a relay. Both admins do this |
| `purrlor peers everyone <server> off` | Stay connected, but without everyone's public posts |

**Whoever uses an open relay lets strangers in**: anyone can set a server up and be on the list. They can do here what anyone who
signs up could. If you don't want that, use `none` and approve servers yourself, or a relay whose admin lets servers in by hand (`ask`).

**Servers in one network.** Servers that a relay names are only looked for at public addresses. If your router or DNS answers for your own domains with
private ones, they don't find each other, and `purrlor relay` says so. Either let these names lead to the public address inside too (the router
then has to pass such connections back in, which is called NAT loopback or hairpinning), or approve the two with `purrlor peers add` on both.

## Backups

`sudo purrlor backup` writes one `.tar.gz` into `crates/deploy/backups`: the settings, your Terms of Service, the database, the keys and
the uploaded files. Stream replays only with `--replays`. The server keeps running: the database is copied first and
the files after it, so what the database names is there, except a file someone deleted in those moments. **It holds
your secrets and everything people wrote.** It is not encrypted.

```sh
sudo purrlor backup schedule daily          # every night at 03:40, keeping the newest 7
sudo purrlor backup copy-to me@host:/path   # and a copy elsewhere, by scp with root's key
sudo purrlor restore crates/deploy/backups/<file>
```

On Alpine, which has no timers, the time is the one that its cron has for every night: two o'clock. Alerts are looked for every 15 minutes there
instead of every 5.

A restore checks the file first, and whether this version can read it: a backup of a newer Purrlor than the one that runs here is refused, and it says which
version it needs. Then it saves how things are now as `...before-restore...`, and then puts back the
database, the files, your terms and the settings, except what belongs to this machine (ports, addresses, the database's
password, alerts). Every app then fetches everything again.

A server that took over from a Matrix Purrlor keeps a copy of that for first sign-ins. It is large and never changes, so **nightly backups leave it out** and one made by hand has it. Make one
right after the import and keep it. On a new machine, restore that one first and the newest nightly one then.

On a new machine: install with the same name, and let it
follow the same as the old one did (`stable` or `edge`), then restore.

## Removing a server

Such as one that was for trying things out, before another gets its place on that machine. **Everything on it is lost**: accounts, messages, posts, files, its keys, and with them its name
among servers that knew it, unless you keep a backup and restore it under the same name. In the folder it was cloned into (`/opt/purrlor-test` here; `sudo purrlor info` says where its settings are):

```sh
sudo purrlor backup /root                                  # to keep it
sudo purrlor backup schedule off; sudo purrlor alerts off  # its nightly jobs
cd /opt/purrlor-test/crates/deploy
sudo docker compose --profile '*' down --volumes           # containers, and all it held
sudo rm "$(command -v purrlor)"                            # the command, if it is this one's: readlink -f says so
sudo rm -r /var/lib/purrlor-next /opt/purrlor-test         # what it noticed, its settings, terms and backups
```

Beside a Matrix Purrlor its command is `purrlor-next`, and `purrlor` is the other one's: leave that. `--volumes` only deletes what the `.env` in that folder names. Uploads that
were moved to another disk stay there. If the folder is gone already, `docker volume ls` shows what is left: `purrlor-next_database`, `_keys`, `_media`, `_recordings`, `_old`, `_caddy` and `_caddy-config`.

## Moving in from the Matrix Purrlor

`sudo purrlor import <its backup>`: [importing.md](importing.md). Your Terms of Service come along too, unless you have written
some here already.

## Settings

They are in `crates/deploy/.env`, mode 600. After changing one: `sudo purrlor start`, or `sudo purrlor restart`. Those marked * only count until an
admin sets the same thing in the app.

| Setting | |
|---|---|
| `PURRLOR_SIGN_UP` * | `on` or `off` |
| `PURRLOR_CALLS_START`, `PURRLOR_STREAMS_START` * | `off`: what they need is there, and an admin can switch them on in the app |
| `PURRLOR_STREAMS` * | The address people put into OBS. It has to reach this machine itself, port 1935: a proxy for websites doesn't pass it on |
| `PURRLOR_MEDIA_DIR` | The folder with the uploads, set by `purrlor media move`. Empty: Docker's storage |
| `COMPOSE_PROFILES` | `https`, `calls`, `streams`, with commas |
| `PURRLOR_RTC_TCP`, `PURRLOR_RTC_UDP`, `PURRLOR_RTMP_PORT`, `PURRLOR_WEBRTC_PORT` | The ports that calls and streams come in by (7881, 7882, 1935, 8189). The router forwards each to the same number. If the third changes, so does `PURRLOR_STREAMS` |
| `PURRLOR_TURN_UDP`, `PURRLOR_TURN`, `PURRLOR_TURN_TLS` | The relay for calls: its port (off without one), its name, and where nginx sends what comes to that name: "Strict networks" |
| `PURRLOR_PORT`, `PURRLOR_BIND` | Where the server listens for the proxy (8080, 127.0.0.1) |
| `PURRLOR_UPLOAD_LIMIT`, `PURRLOR_VIDEO_LIMIT` * | In MB (100, 500) |
| `PURRLOR_VIDEOS_MOST` * | How many videos one person can have on WATCH (500) |
| `PURRLOR_LINK_PREVIEWS` * | `off`: the server looks at no link that people send, so it never asks another site for anything because of one |
| `PURRLOR_PUBLIC_SCALE` | How many times more one address may ask of the public pages than it may now (1, which is 60 pages and 200 files at once, and 2 and 10 more each second), for a server many people come to from one address |
| `PURRLOR_UPLINK_MBPS`, `PURRLOR_STREAMS_MOST`, `PURRLOR_STREAM_KBPS`, `PURRLOR_STREAM_HOURS`, `PURRLOR_REPLAY_HOURS`, `PURRLOR_REPLAYS_GB` * | For streams: `compose.yml` says what they do |
| `PURRLOR_PROXY`, `PURRLOR_PROXY_NAMES` | For a server that reaches the internet only through a proxy: see below |
| `PURRLOR_BUILD_JOBS` | How many processors a build may use |

### Through a proxy

`PURRLOR_PROXY=http://proxy.example:3128` sends everything through an HTTP proxy that the server asks of others: link previews,
notifications (the push services of browsers), other servers and relays. With a name and a password:
`http://name:password@proxy.example:3128`, where `@`, `:` and `/` in them are written as `%40`, `%3A` and `%2F`. It has to be
reachable from the container: a proxy on this very machine is `http://host.docker.internal:3128`, and has to listen on more
than 127.0.0.1. `http_proxy` and its like don't count here. Only the proxy's `CONNECT` is used, also for `http://` pages:
if it refuses that for port 80, links to such pages have no preview.

Links are written by anyone, so they must not lead into your network. That holds with a proxy too: each name is looked up
here, only public addresses pass, and the proxy is told that address and not the name. So:

- **This server has to be able to look names up.** One that can't has no previews and no notifications, and finds no servers through relays.
- Some proxies only let names through. `PURRLOR_PROXY_NAMES=on` tells them the name, once it has been looked up and checked
  here. The proxy looks it up again then, and somebody could have their name lead elsewhere by that time, to an
  address inside the network the proxy is in. Nothing here can prevent that, so let the proxy refuse private addresses itself.
- Servers that you approved yourself are asked by name, and without the proxy if the name leads to a private address.

Not through it go: calls and live streams, which people send to this server; mail (a mail server has to be reachable as it is);
and the downloads of Docker and of the installer, which have settings of their own.
