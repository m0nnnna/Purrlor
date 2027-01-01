#!/bin/sh
# Brings over everything from the Purrlor before this one, out of a backup it made of itself: docs/importing.md.
#
#   ./import.sh purrlor-20270101-120000.tar.gz          (from: sudo purrlor backup)
#
# The old server isn't touched: a second one starts here on a copy of its data, which nobody else can reach. It can be
# run again with a newer backup, and replaces what the last run brought. Once people have used this server, that takes
# `again` after the backup, since what they did in what came along is lost. Never do that after the switch: from then on
# people write here only.
#
# The copy stays: whoever signs in here for the first time uses their old password, and it is asked whether that is
# right. Set OLD_IMAGE to the old server's image if it isn't the newest one.
set -eu
umask 077
say() { printf '\n%s\n' "$*"; }
die() { printf '%s\n' "$*" >&2; exit 1; }
[ $# -ge 1 ] && [ $# -le 2 ] && [ "${2:-again}" = again ] || die "Usage: $0 <backup.tar.gz> [again]"
[ -f "$1" ] || die "There is no $1"
backup=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
again=${2:-}
cd "$(dirname "$0")"
DIR=$PWD
. "$DIR/terms.sh"
[ -f .env ] || die "There is no .env here yet: see compose.yml"
compose() { docker compose --profile old "$@"; }
set_env() { # NAME VALUE, in .env
  if grep -q "^$1=" .env; then sed -i "s|^$1=.*|$1=$2|" .env; else printf '%s=%s\n' "$1" "$2" >> .env; fi
}
domain=$(sed -n 's/^PURRLOR_DOMAIN=//p' .env | tail -1)

work=$(mktemp -d "$PWD/.import.XXXXXX")
looking=
cleanup() {
  [ -z "$looking" ] || docker rm -f "$looking" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

say "Unpacking the backup"
tar -xzf "$backup" -C "$work"
[ -f "$work/matrix-db.tar.gz" ] || die "That isn't a backup made by 'purrlor backup', or it has no homeserver in it."
was=$(sed -n 's/^MATRIX_SERVER_NAME=//p' "$work/env" | tail -1 | tr -d "\"'")
[ -n "$was" ] || die "The backup doesn't say what its server was called."
[ "$was" = "$domain" ] || say "Everyone is called @name:$domain from now on, and no longer @name:$was."
# What the copy of the old server is called.
set_env PURRLOR_OLD_NAME "$was"
bot=$(sed -n 's/^MATRIX_BOT_USER_ID=//p' "$work/env" | tail -1 | tr -d "\"'")

say "Stopping Purrlor here"
compose stop purrlor old
compose rm -f old
compose create old
data=$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/var/lib/continuwuity"}}{{.Name}}{{end}}{{end}}' "$(compose ps -aq old)")
[ -n "$data" ] || die "The old server has no volume here."
docker run --rm -v "$data:/old" -v "$work:/from:ro" postgres:18-alpine sh -c 'find /old -mindepth 1 -delete && tar -xzf /from/matrix-db.tar.gz -C /old'

say "Starting the old server on that copy"
token=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
look="appservices register
\`\`\`
id: purrlor-import
url: null
as_token: $token
hs_token: $(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
sender_localpart: purrlor-import
rate_limited: false
namespaces:
  users:
    - exclusive: false
      regex: \"@.*\"
  rooms: []
  aliases: []
\`\`\`"
words() { docker logs "$looking" 2>&1 | sed 's/\x1b\[[0-9;]*m//g'; }
# Closed accounts too, so that nobody gets their names. Older versions list them anyway, and don't know the option.
list='users list-users --show-deactivated'
start() { looking=$(compose run -d --use-aliases old /sbin/conduwuit --execute "$look" --execute "$list" | tail -1); }
start
tries=0
until words | grep -q 'local user account'; do
  tries=$((tries + 1))
  if [ "$list" != 'users list-users' ] && words | grep -q "unexpected argument '--show-deactivated'"; then
    docker rm -f "$looking" >/dev/null
    list='users list-users'
    start
    continue
  fi
  if [ $tries -gt 600 ] || [ "$(docker inspect -f '{{.State.Running}}' "$looking")" != true ]; then
    words | tail -20 >&2
    die "The old server doesn't start. Is its image older or newer than the one that made the backup? OLD_IMAGE sets it."
  fi
  sleep 1
done
sleep 1
mkdir "$work/give"
words | sed -n '/local user account/,$p' | sed -n 's/^\(@[^[:space:]]*\)[[:space:]]*$/\1/p' | sort -u \
  | grep -vxF -e "@conduit:$was" -e "@purrlor-import:$was" -e "${bot:-@conduit:$was}" > "$work/give/people" || die "Nobody has an account there."
mkdir "$work/give/kept"
for one in watch-views.json hidden-pages.txt public-off.txt blocked-media.txt bug-reports.jsonl; do
  if [ -f "$work/token-server/$one" ]; then cp "$work/token-server/$one" "$work/give/kept/"; fi
done
chmod -R u=rwX,go=rX "$work/give"

say "Bringing over $(wc -l < "$work/give/people") people and what is theirs. Files take the longest."
# shellcheck disable=SC2086 # empty, or one word
PURRLOR_OLD_TOKEN=$token compose run --rm -T -e PURRLOR_OLD_TOKEN -e PURRLOR_OLD_SERVER=http://old:8008 -v "$work/give:/import:ro" \
  purrlor purrlor-server import /import/people /import/kept $again

# From now on it only answers sign-ins, and nobody can look at everything.
docker rm -f "$looking" >/dev/null
looking=$(compose run -d old /sbin/conduwuit --execute 'appservices unregister purrlor-import' | tail -1)
tries=0
until words | grep -qi 'unregistered'; do
  tries=$((tries + 1))
  [ $tries -le 120 ] || die "The import is done, but the old server's copy still lets its token in. Run this again."
  sleep 1
done
docker stop "$looking" >/dev/null
docker rm "$looking" >/dev/null
looking=
set_env PURRLOR_OLD_SERVER http://old:8008
profiles=$(sed -n 's/^COMPOSE_PROFILES=//p' .env | tail -1)
case ",$profiles," in *,old,*) ;; *) set_env COMPOSE_PROFILES "${profiles:+$profiles,}old" ;; esac
say "Terms of Service"
terms_bring "$work/terms.html"
say "Done. Start Purrlor again with: docker compose up -d"
