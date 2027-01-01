#!/usr/bin/env bash
# Builds the server's image on this machine and puts it into a folder that a slower one can read, such as a network
# drive. There, `purrlor update --from <that folder>` starts it without building anything: docs/server.md.
#
#   crates/deploy/push.sh /mnt/deploy/purrlor-rust     the folder is remembered, so later: crates/deploy/push.sh
#
# What is committed is what is built, and it has to be pushed: the server gets the rest of the same version with git.
# PURRLOR_PLATFORM (linux/amd64) is what the server is, PURRLOR_BUILD_JOBS how much of this machine the build may take.
set -euo pipefail

DIR="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
KEPT="$DIR/.push-to"
PLATFORM="${PURRLOR_PLATFORM:-linux/amd64}"
die() { printf '!!  %s\n' "$*" >&2; exit 1; }
git_() { git -C "$DIR" "$@"; }

TO="${1:-$(cat "$KEPT" 2>/dev/null || true)}"
[ -n "$TO" ] || die "Say which folder: $0 /mnt/deploy/purrlor-rust"
[ -d "$(dirname "$TO")" ] || die "$(dirname "$TO") isn't there. Is the drive connected?"
[ -z "$(git_ status --porcelain --untracked-files=no)" ] || die "There are changes that aren't committed. Commit them first."
COMMIT="$(git_ rev-parse HEAD)"
UPSTREAM="$(git_ rev-parse --abbrev-ref '@{upstream}' 2>/dev/null)" || die "This branch isn't pushed anywhere, so the server couldn't get it."
git_ merge-base --is-ancestor HEAD "$UPSTREAM" || die "The newest commits aren't pushed, so the server couldn't get them: git push"
VERSION="$(git_ describe --tags --always --match 'v[0-9]*')"
mkdir -p "$TO"
printf '%s\n' "$TO" > "$KEPT"

# From a clean copy: files lying about here don't belong in it.
WORK="$(mktemp -d)"
PART="$TO/.purrlor-server.part"
trap 'rm -rf "${WORK:?}"; rm -f "${PART:?}"' EXIT
git -C "$(git_ rev-parse --show-toplevel)" archive --format=tar "$COMMIT:crates" | tar -xf - -C "$WORK"

printf '\n==> Building Purrlor %s for %s\n' "${VERSION#v}" "$PLATFORM"
docker build --platform "$PLATFORM" --build-arg "JOBS=${PURRLOR_BUILD_JOBS:-default}" --label "purrlor.commit=$COMMIT" -t purrlor-server:pushed -f "$WORK/deploy/Dockerfile" "$WORK"

printf '\n==> Copying it to %s\n' "$TO"
docker save purrlor-server:pushed | gzip -1 > "$WORK/image.tar.gz"
SUM="$(sha256sum "$WORK/image.tar.gz" | cut -d' ' -f1)"
cp "$WORK/image.tar.gz" "$PART"
[ "$(sha256sum "$PART" | cut -d' ' -f1)" = "$SUM" ] || die "The copy on $TO isn't the same as here. Try again."
# What describes it comes last, and names a file of its own: who reads meanwhile gets the one before.
mv -f "$PART" "$TO/purrlor-server-${COMMIT:0:12}.tar.gz"
printf 'commit=%s\nversion=%s\nplatform=%s\nfile=%s\nsha256=%s\n' "$COMMIT" "${VERSION#v}" "$PLATFORM" "purrlor-server-${COMMIT:0:12}.tar.gz" "$SUM" > "$WORK/image.txt"
cp "$WORK/image.txt" "$TO/image.txt"
# From what was committed, as the image is.
cp "$WORK/deploy/update-from-share.sh" "$PART"
mv -f "$PART" "$TO/update-from-share.sh"
# The one before stays, for whoever is reading it or wants it back. Older ones go.
# shellcheck disable=SC2010,SC2012 # the names are the ones above
{ ls -t "$TO"/purrlor-server-*.tar.gz | grep -vF "/purrlor-server-${COMMIT:0:12}.tar.gz" | tail -n +2 | while IFS= read -r old; do rm -f "$old"; done; } || true

printf '\n  ok   %s, %s MB\n' "$TO" "$(($(stat -c %s "$WORK/image.tar.gz") / 1000000))"
echo "  On the server, with its own path to that folder:  sudo bash <folder>/update-from-share.sh [where the server is]"
echo "  or, without keeping a copy of the image there:     sudo purrlor update --from <folder>"
echo "  It remembers the folder: from then on 'sudo purrlor update' is enough."
