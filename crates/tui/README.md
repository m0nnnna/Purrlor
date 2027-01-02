# Purrlor in a terminal

Spaces, channels and encrypted direct messages in a terminal: one file for Linux. It is built on the same
`core` as the other apps, so it starts with what it already has, goes on without a connection, and sends what
was written meanwhile once there is one again.

## Install

Download `purrlor-tui-linux-amd64` (or `-arm64`) from the newest `tui-v2*` release on the
[releases page](https://github.com/m0nnnna/Purrlor/releases), then:

```sh
chmod +x purrlor-tui-linux-amd64 && mv purrlor-tui-linux-amd64 ~/.local/bin/purrlor-tui
purrlor-tui                     # or: purrlor-tui purr.example, for another server
```

It asks for a server, a name and a password, and for a code if the account has a second step. A passkey can't be
used in a terminal: an account that has only that as its second step needs an authenticator app as well.

| Flag | Meaning |
|---|---|
| `--compact` | one line for each message, as on IRC (`14:02 <mochi> text`) |
| `--no-bell` | no bell when someone mentions you or writes to you |
| `--logout` | signs out and leaves nothing of yours on this device |
| `--version` | the version |

## Keys

| Key | What it does |
|---|---|
| Enter | sends. Alt+Enter or Ctrl+J begins a new line |
| Tab / Shift+Tab, Alt+↓ / Alt+↑ | next / previous channel |
| Alt+1 … Alt+9 | Space 1 to 9 as in the list. 1 is your direct messages |
| Alt+→ / Alt+←, Ctrl+N / Ctrl+P, Ctrl+↓ / Ctrl+↑ | next / previous Space |
| Ctrl+K | jumps to any channel or person: type a few letters of its name |
| Page up / Page down, the mouse wheel | scrolls. Further up, older messages are fetched |
| ↑ / ↓ | picks a message. Esc lets go of it |
| Alt+O | opens the last file |
| Ctrl+C | quits |

Spaces, channels and messages can be clicked too. Hold Shift to select text with the mouse.

With a message picked:

| Key | What it does |
|---|---|
| `r` or Enter | answers it |
| `e` | reacts: `1` to `6` for 👍 ❤️ 😂 🐾 😮 😢, or any emoji and Enter. The same again takes it back |
| `1` to `9` | votes, if it is a poll |
| `i` | edits it, if it is yours |
| `d` `d` | deletes it, if it is yours or you moderate there |
| `y` | copies its text |
| `o` | opens its file, or the link in it. Again for the next file |
| `s` / `d` | sends it again or drops it, if it couldn't be sent |

Spoilers, NSFW messages and those of people you blocked show once they are picked.

Commands: `/me`, `/react`, `/reply`, `/open`, `/purr` (a cat), `/dm name`, `/join link`, `/unlock`, `/help`, `/quit`.
A text that begins with `/` is sent with `//`.

## Direct messages

They are encrypted, and a new device can't read them at first. `/unlock` asks for your recovery key, and `/unlock
ask` has another device of yours let this one in.

## What is where

Everything is in `~/.local/share/purrlor-tui`, which only you can read: the session and the app's copy of what it has
seen, with the keys to your direct messages. `PURRLOR_TUI_DATA` names another folder, which also makes it possible to
have two accounts open at once.

Pictures, videos, sounds, PDFs and plain text are opened with whatever the system uses for them, from a folder of their
own in `/tmp` that stays until the next restart. Anything else is only put in your downloads.

## Not in it

Calls, posts, videos, stories and live streams, threads, sending files, and settings. Voice channels show who is in
them.

## Work on it

`cargo test -p purrlor-tui` (with the tests' database, see [the rebuild's README](../README.md)) types into it and
reads the screen, against a real server. `src/app.rs` says what a key does, `src/draw.rs` what it looks like.
`deploy/tui/build.sh` makes the file that is released. A release is a tag `tui-v<version>`, with the version of
`tui/Cargo.toml`.
