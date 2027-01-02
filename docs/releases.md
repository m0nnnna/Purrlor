# Releases and update channels

A Purrlor server follows one of two channels:

| Channel | What `purrlor update` moves to | Images |
|---|---|---|
| **stable** (the default) | the newest release tag, `vX.Y.Z` | `ghcr.io/m0nnnna/purrlor-*:vX.Y.Z` |
| **edge** | the newest commit on `master` | `ghcr.io/m0nnnna/purrlor-*:edge` |

Stable is for servers that should change only when a release says what changed. Edge is every
commit, the way every install updated before releases existed; purr.meowops.net runs it.

The desktop and Android apps have their own releases (`desktop-vX.Y.Z`, `android-vX.Y.Z`) and keep
themselves up to date; nothing here touches them.

## On a server

```bash
sudo purrlor channel            # the version this server runs, and its channel
sudo purrlor update             # the newest release (or, on edge, the newest commit)
sudo purrlor update --edge      # switch to edge and update; it sticks
sudo purrlor update --stable    # back to releases; it sticks
sudo purrlor update --check     # exit 0 = up to date, 10 = an update is waiting
sudo purrlor channel edge       # make a bare `update` follow edge, without updating now
```

The channel is `PURRLOR_CHANNEL` in `.env`. `purrlor update` sets `PURRLOR_IMAGE_TAG` to match the
checkout, so the images are always the build of the code that's checked out: the release's own
images on a release, `edge` anywhere else. (`PURRLOR_IMAGE_PREFIX=` empty, for images loaded with
`docker load`, keeps its `latest` tag.)

A stable server checks out the release tag itself (a detached HEAD, which is expected); an edge
server is on `master`. Versions are what `git describe` says: `1.0.0` on a release, `1.0.0-4-gabc1234`
four commits after it.

**Switching from edge back to stable never goes backwards.** An edge server is usually ahead of the
newest release; `update --stable` leaves it where it is and moves it at the next release.

**Right after a release** its images take about 15 minutes to build. A server that updates in that
window builds them itself (it needs ~4 GB of memory for that); waiting a few minutes avoids it.

**New installs** (`install.sh`) start on the newest release. `PURRLOR_CHANNEL=edge` in front of the
installer follows `master` instead:

```bash
curl -fsSL https://raw.githubusercontent.com/m0nnnna/Purrlor/master/install.sh | sudo PURRLOR_CHANNEL=edge sh
```

**Servers from before releases** move onto stable on their first `purrlor update`, which says so.
One that's ahead of the release (it pulled `master` after it) stays where it is until the next one;
run `sudo purrlor update --edge` to keep following every commit.

Run `sudo purrlor backup` before an update you're unsure about; `sudo purrlor restore` puts the
data back.

## Publishing a release

1. Make sure `master` is what you want to ship and CI is green on it.
2. Set the version in `VERSION` (just `1.2.0`) and write the notes in `docs/releases/v1.2.0.md`.
   Commit both and push.
3. Tag that commit and push the tag:

   ```bash
   git tag -a v1.2.0 -m "Purrlor 1.2.0"
   git push origin v1.2.0
   ```

The Images workflow (`.github/workflows/images.yml`) checks the tag matches `VERSION`, builds the
three images for amd64 and arm64 as `:v1.2.0`, `:stable` and `:latest`, and then publishes the
GitHub release with those notes. Every push to `master` meanwhile builds `:edge` and
`:sha-<commit>`.

Versions only go up. Only plain `vX.Y.Z` tags are releases: a `v2.0.0-rc1` tag is never offered to a
stable server.

## The rebuild

A server of the rebuild (`crates/`, [server.md](server.md)) follows the same tags and the same branch with the same words:
`purrlor channel`, `purrlor update --stable`, `--edge` and `--check`. What is different:

- There is one image, `ghcr.io/m0nnnna/purrlor-server`, and a server asks for the one of exactly the commit it moves to
  (`:sha-<the whole commit>`). If it isn't there yet, nothing changes, and `--check` says that an update is on its way.
  An image takes about half an hour to be made. Nothing is ever built on the server unless one says `--build`, or a new server is
  set up before its image is there.
- Releases that don't have `crates/deploy/purrlor` in them are of the Matrix Purrlor, and are passed over. The first one with
  it is the first that a server of the rebuild can follow: until then, `--stable` says that there is none.
- A release tag has to be what `VERSION` says, or servers pass over it. One that was taken back (the tag deleted on GitHub) is forgotten by servers
  that haven't moved to it. Those that have stay on it until a higher one: to mend a bad release, make the next.
- **Never write the history of `master` anew, and merge a pull request that has the rebuild in it with a merge commit**, not by squashing or rebasing. A server
  moves only to a version that has every commit it is on. One that followed the branch of such a pull request couldn't move on from it otherwise.
  `purrlor update` then says what to do, if the database allows it.
- A later push doesn't stop the image of an earlier one from being made, so there is one for every push to `master`.
- A server that follows neither is on the branch it was cloned with, and builds it or takes the image from a folder.
- **The first time the image is published**, GitHub keeps the package private. Make it public in its settings (your
  packages on GitHub, `purrlor-server`, Package settings, Change visibility), or no server can download it. The workflow warns
  as long as it is private.
