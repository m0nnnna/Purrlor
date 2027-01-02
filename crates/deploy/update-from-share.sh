#!/usr/bin/env bash
# Puts the image that lies beside this script into a Purrlor server's own folder, and starts the server with it.
# push.sh leaves this script with every image, so on the server it is one command:
#
#   sudo bash /mnt/deploy/purrlor-rust/update-from-share.sh [folder]     the folder is /opt/purrlor-test
#
# The folder is a clone of Purrlor in which setup.sh was run. Its settings, database and files stay as they are.
# Nothing is built. Running it again when nothing is new changes nothing.
set -euo pipefail

SHARE="$(cd "$(dirname "$(readlink -f "$0")")" && pwd)"
APP="${1:-/opt/purrlor-test}"
APP="${APP%/}"
DEPLOY="$APP/crates/deploy"
IMAGES="$APP/images"
say() { printf '\n==> %s\n' "$*"; }
die() { printf '!!  %s\n' "$*" >&2; exit 1; }
said() { sed -n "s/^$1=//p" "$SHARE/image.txt" | tail -n1; }
git_() { git -c safe.directory='*' -C "$APP" "$@"; }

[ -n "${PURRLOR_NO_ROOT:-}" ] || [ "$(id -u)" -eq 0 ] || die "This needs root: sudo bash $0 $*"
case "$APP" in /*) ;; *) die "Give the folder's full path, such as /opt/purrlor-test." ;; esac
[ -f "$SHARE/image.txt" ] || die "There's no image beside this script, in $SHARE."
[ -e "$APP/.git" ] && [ -f "$DEPLOY/compose.yml" ] || die "$APP isn't a clone of Purrlor. If the server is in another folder: sudo bash $0 /that/folder"
[ -f "$DEPLOY/.env" ] || die "The server in $APP isn't set up yet: sudo bash $DEPLOY/setup.sh"

file="$(said file)"; commit="$(said commit)"; sum="$(said sha256)"
case "$file" in ""|*/*) die "$SHARE/image.txt names no image. Run push.sh again." ;; esac
[ -n "$commit" ] && [ -n "$sum" ] || die "$SHARE/image.txt isn't whole. Run push.sh again."
is_whole() { [ -f "$1" ] && [ "$(sha256sum "$1" | cut -d' ' -f1)" = "$sum" ]; }

say "Copying Purrlor $(said version) into $IMAGES"
mkdir -p "$IMAGES"
if ! is_whole "$IMAGES/$file"; then
  trap 'rm -f "${IMAGES:?}/.part"' EXIT
  cp "$SHARE/$file" "$IMAGES/.part"
  is_whole "$IMAGES/.part" || die "The copy isn't whole. Nothing was changed. Try again, or run push.sh again."
  mv -f "$IMAGES/.part" "$IMAGES/$file"
fi
# What describes it comes last, so that it never names an image that isn't there.
cp "$SHARE/image.txt" "$IMAGES/image.txt"
echo "  ok   $file"

# An older version's own update may not know of images yet, so the code comes first.
say "Getting the code of the same version"
git_ fetch --quiet || die "Couldn't reach $(git_ remote get-url origin) for the code. The server still runs as before."
git_ cat-file -e "$commit^{commit}" 2>/dev/null || die "The code of this image (${commit:0:12}) isn't on $(git_ remote get-url origin). Push it first."
git_ merge-base --is-ancestor "$commit" HEAD || git_ merge --quiet --ff-only "$commit" || die "Couldn't move $APP to this version: something in it was changed. See: git -C $APP status"
echo "  ok   $(git_ log -1 --format='%h %s')"

# This one and the one before stay; older ones go. If that fails it is no reason to stop. BusyBox's find, on Alpine,
# can't say how old a file is.
# shellcheck disable=SC2010,SC2012 # push.sh chose the names
{ ls -t "$IMAGES"/purrlor-server-*.tar.gz | grep -vF "/$file" | tail -n +2 | while IFS= read -r old; do rm -f "$old"; done; } || true

exec "$DEPLOY/purrlor" update --from "$IMAGES"
