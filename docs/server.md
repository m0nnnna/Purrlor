# Running a server of the rebuild

For the Matrix Purrlor, see [deployment.md](deployment.md). This one is one program, PostgreSQL, and LiveKit and
MediaMTX if you want calls and live streams. The two can run on the same machine.

## Install

You need a Linux machine with about 4 GB of memory and swap together (the server is built on it), and a domain name
that points at it. Clone the repository and run:

```sh
sudo bash crates/deploy/setup.sh
```

It installs Docker if it has to, asks for the server's name, who does HTTPS, and whether you want calls and streams,
makes the secrets, builds, starts, makes your admin account and offers a nightly backup. It is safe to run again.

- **The name** is what comes after people's names (`@luna:purr.example`), and can't be changed. To move in from the
  Matrix Purrlor, use its name.
- **HTTPS here** means Caddy gets certificates and renews them (ports 80 and 443). **In front** means your own proxy
  does: the installer prints where to send, and the headers it has to set.
- **Calls** need a second name (`calls.` by default) and ports 7881 (TCP) and 7882 (UDP). **Streams** need 1935
  (TCP) and 8189 (UDP). If ufw is active, the installer offers to open them.
- **Beside the Matrix Purrlor** the command is `purrlor-next`, the compose project is `purrlor-next`, and the ports
  are others (8180 and so on). Nothing of the other one is touched. Only one of them can have ports 80 and 443, so
  the proxy that is there stays in front.

## Looking after it

`sudo purrlor help` lists everything. The ones you'll want:

| Command | |
|---|---|
| `purrlor status`, `purrlor doctor` | Is it running, how much is in it; does it answer from outside |
| `purrlor logs [service]`, `purrlor restart` | |
| `purrlor update` | The newest code of the branch you cloned, built and started (`--check` only looks) |
| `purrlor alerts <url>` | A message (ntfy, Discord, Slack) when it is down, the disk is filling or a backup failed |
| `purrlor user list`, `add`, `reset-password`, `remove-second`, `deactivate`, `admin` | People |
| `purrlor open-signups`, `close-signups` | Whether anyone can make an account (restarts the server) |
| `purrlor pages hide <name>` | Takes their page and public posts away from signed-out visitors |
| `purrlor audit` | What admins did, and why (`--reason "why"` on anything about a person) |
| `purrlor peers` | Other Purrlor servers: [protocol.md](protocol.md), "Between servers" |

**Deactivating** can't be undone. The person is signed out, can't sign in, and nobody can have the name. What they
wrote stays where others can read it, but their posts are no longer public or in the feeds of everyone, and their
profile is emptied. A Space they own stays theirs, and the command says so.

## Backups

`sudo purrlor backup` writes one `.tar.gz` into `crates/deploy/backups`: the settings, the database, the keys and
the uploaded files. Stream replays only with `--replays`. The server keeps running: the database is copied first and
the files after it, so what the database names is there, except a file someone deleted in those moments. **It holds
your secrets and everything people wrote.** It is not encrypted.

```sh
sudo purrlor backup schedule daily          # every night at 03:40, keeping the newest 7
sudo purrlor backup copy-to me@host:/path   # and a copy elsewhere, by scp with root's key
sudo purrlor restore crates/deploy/backups/<file>
```

A restore checks the file first, saves how things are now as `...before-restore...`, and then puts back the
database, the files and the settings, except what belongs to this machine (ports, addresses, the database's
password, alerts). Every app then fetches everything again. On a new machine: install with the same name, then
restore.

## Moving in from the Matrix Purrlor

`sudo purrlor import <its backup>`: [importing.md](importing.md).

## Settings

They are in `crates/deploy/.env`, mode 600. After changing one: `sudo purrlor start`.

| Setting | |
|---|---|
| `PURRLOR_SIGN_UP` | `on` or `off` |
| `COMPOSE_PROFILES` | `https`, `calls`, `streams`, with commas |
| `PURRLOR_PORT` | Where the server listens on 127.0.0.1 (8080) |
| `PURRLOR_UPLOAD_LIMIT`, `PURRLOR_VIDEO_LIMIT` | In MB (100, 500) |
| `PURRLOR_UPLINK_MBPS`, `PURRLOR_STREAMS_MOST`, `PURRLOR_STREAM_KBPS`, `PURRLOR_REPLAY_HOURS`, `PURRLOR_REPLAYS_GB` | For streams: `compose.yml` says what they do |
| `PURRLOR_BUILD_JOBS` | How many processors a build may use |
