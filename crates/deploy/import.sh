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
#
# IMPORT_ROOM=skip: don't look first whether there is room on the disk.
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
# Docker would make it, and then it belongs to root.
[ -d "$CUSTOM_DIR" ] || { mkdir -p "$CUSTOM_DIR" && chmod 755 "$CUSTOM_DIR"; }
compose() { docker compose --profile old "$@"; }
set_env() { # NAME VALUE, in .env
  if grep -q "^$1=" .env; then sed -i "s|^$1=.*|$1=$2|" .env; else printf '%s=%s\n' "$1" "$2" >> .env; fi
}
env_here() { sed -n "s/^$1=//p" .env | tail -1; }
domain=$(env_here PURRLOR_DOMAIN)

work=$(mktemp -d "$PWD/.import.XXXXXX")
looking=
cleanup() {
  [ -z "$looking" ] || docker rm -f "$looking" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# room KB HAS FOR WHERE: stops if that much isn't there, and says how much is missing.
room() {
  [ "${IMPORT_ROOM:-}" != skip ] || return 0
  [ "$2" -ge "$1" ] || die "$(awk -v kb="$(($1 - $2))" 'BEGIN { printf "%.1f", kb / 1048576 }') GB are missing for $3 on $4. Nothing was changed here. If you know better: IMPORT_ROOM=skip"
}
free_kb() { df -Pk "$1" | awk 'NR == 2 { print $4 }'; }
room "$(($(wc -c < "$backup") / 1024 * 11 / 10 + 10240))" "$(free_kb "$work")" "unpacking the backup" "the disk with $DIR"

say "Unpacking the backup"
tar -xzf "$backup" -C "$work"
[ -f "$work/matrix-db.tar.gz" ] || die "That isn't a backup made by 'purrlor backup', or it has no homeserver in it."
env_there() { sed -n "s/^$1=//p" "$work/env" | tail -1 | tr -d "\"'"; }
was=$(env_there MATRIX_SERVER_NAME)
[ -n "$was" ] || die "The backup doesn't say what its server was called."
[ "$was" = "$domain" ] || say "Everyone is called @name:$domain from now on, and no longer @name:$was."
# What the copy of the old server is called.
set_env PURRLOR_OLD_NAME "$was"
bot=$(env_there MATRIX_BOT_USER_ID)

# Once as the copy of the old server, and once as what comes along. What is there from the last time makes way for it.
say "Looking whether there is room"
holds=$(($(gzip -dc "$work/matrix-db.tar.gz" | wc -c) / 1024))
compose create old >/dev/null
data=$(docker inspect -f '{{range .Mounts}}{{if eq .Destination "/var/lib/continuwuity"}}{{.Name}}{{end}}{{end}}' "$(compose ps -aq old)")
[ -n "$data" ] || die "The old server has no volume here."
# shellcheck disable=SC2046 # two numbers
set -- $(docker run --rm -v "$data:/old" postgres:18-alpine sh -c 'du -sk /old | cut -f1; df -Pk /old | awk "NR == 2 { print \$4 }"')
[ "$1" -gt 1024 ] && had=$holds || had=0
room "$((holds * 2 - $1 - had + 524288))" "$2" "the copy of the old server and its files" "Docker's disk"

say "Stopping Purrlor here"
compose stop purrlor old
compose rm -f old
compose create old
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
# Not every sed knows a name for the character that colours begin with.
colours=$(printf '\033')
words() { docker logs "$looking" 2>&1 | sed "s/$colours\[[0-9;]*m//g"; }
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
env_there BUG_PROJECTS > "$work/give/kept/bug-projects.txt"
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
say "Settings"
# take THERE HERE [UNIT]: what was set there, unless something is set here. Numbers are in bytes there and in MB here.
take() {
  said=$(env_there "$1")
  [ -n "$said" ] || return 0
  if [ -n "${3:-}" ]; then
    case $said in *[!0-9]*) return 0 ;; esac
    said=$((said / $3))
    [ "$said" -ge 1 ] || return 0
    # The most that there is here.
    [ "$said" -le 4096 ] || said=4096
  fi
  if [ -z "$(env_here "$2")" ]; then set_env "$2" "$said"; echo "  $2=$said, from $1 there"
  elif [ "$(env_here "$2")" != "$said" ]; then echo "  $2 stays $(env_here "$2"). There, $1 was $said."; fi
}
# count THERE HERE MOST: the same for a number of things. There it could be 1.5 or beyond what can be here, and with a number
# that it doesn't take the server wouldn't start. Anything else counted for nothing there.
count() {
  said=$(env_there "$1")
  case $said in ''|*[!0-9.]*|.*|*.*.*) return 0 ;; esac
  whole=${said%%.*}
  case $said in *.*[1-9]*) whole=$(expr "$whole" + 1) ;; esac
  [ "$whole" -ge 1 ] || return 0
  [ "$whole" -le "$3" ] || whole=$3
  if [ -z "$(env_here "$2")" ]; then set_env "$2" "$whole"; echo "  $2=$whole, from $1 there"
  elif [ "$(env_here "$2")" != "$whole" ]; then echo "  $2 stays $(env_here "$2"). There, $1 was $said."; fi
}
take MATRIX_MAX_UPLOAD_BYTES PURRLOR_UPLOAD_LIMIT 1048576
take WATCH_MAX_BYTES PURRLOR_VIDEO_LIMIT 1048576
take PURRLOR_ANDROID_PACKAGE PURRLOR_ANDROID_PACKAGE
take PURRLOR_ANDROID_CERT_SHA256 PURRLOR_ANDROID_CERT_SHA256
count WATCH_MAX_VIDEOS PURRLOR_VIDEOS_MOST 100000
count STREAM_UPLINK_MBPS PURRLOR_UPLINK_MBPS 100000
count STREAM_MAX_LIVE PURRLOR_STREAMS_MOST 100
count STREAM_MAX_HOURS PURRLOR_STREAM_HOURS 720
count STREAM_REPLAY_HOURS PURRLOR_REPLAY_HOURS 8760
count PUBLIC_WEB_RATE_SCALE PURRLOR_PUBLIC_SCALE 1000
# An empty list of sites switched previews of links off for everyone.
if [ "$(env_there MATRIX_URL_PREVIEWS | tr -d ' ')" = '[]' ] && [ -z "$(env_here PURRLOR_LINK_PREVIEWS)" ]; then
  set_env PURRLOR_LINK_PREVIEWS off; echo "  PURRLOR_LINK_PREVIEWS=off, as there"
fi
# Its own containers went by CONTAINER_PROXY, if that was another. It can have a password in it, so it isn't shown.
proxy=$(env_there CONTAINER_PROXY); [ -n "$proxy" ] || proxy=$(env_there OUTBOUND_PROXY)
if [ -n "$proxy" ] && [ -z "$(env_here PURRLOR_PROXY)" ]; then
  case $proxy in
    http://?*) set_env PURRLOR_PROXY "$proxy"; echo "  PURRLOR_PROXY is set, to the proxy from there" ;;
    *) echo "  OUTBOUND_PROXY is set there, and isn't an address like http://proxy.example:3128. See docs/server.md, \"Through a proxy\"." ;;
  esac
fi
# Not taken: while this one is only tried, nobody is to hear of it, and its backups aren't to lie among the others'.
for one in PURRLOR_ALERT_URL:"alerts <url>" PURRLOR_BACKUP_COPY_TO:"backup copy-to <where>" PURRLOR_BACKUP_KEEP:"backup schedule daily <how many>"; do
  [ -z "$(env_there "${one%%:*}")" ] || [ -n "$(env_here "${one%%:*}")" ] || echo "  ${one%%:*} is set there, and not here. To have it here too: purrlor ${one#*:}"
done
for one in BUG_REPORT_ADMINS STREAMING STREAM_RECORDING STREAM_VIEWER_CAP REAL_IP_FROM MATRIX_ALLOW_REGISTRATION MATRIX_REGISTRATION_TOKEN; do
  [ -z "$(env_there "$one")" ] || echo "  $one is set there. What is like it here is in the app, under Server admin, or in docs/server.md, \"Settings\"."
done
# Nothing here is like the rest. Each that somebody set is named, but for what only held the old one's own parts together, and
# never with what it is set to: some of it is secret.
for one in $(sed -n 's/^\([A-Z][A-Z0-9_]*\)=..*/\1/p' "$work/env" | sort -u); do
  case $one in
    MATRIX_MAX_UPLOAD_BYTES|WATCH_MAX_BYTES|PURRLOR_ANDROID_*|STREAM_*|STREAMING|WATCH_MAX_VIDEOS|PUBLIC_WEB_RATE_SCALE|MATRIX_URL_PREVIEWS|PURRLOR_ALERT_URL|PURRLOR_BACKUP_*|BUG_*|OUTBOUND_*|REAL_IP_FROM|MATRIX_ALLOW_REGISTRATION|MATRIX_REGISTRATION_TOKEN) ;;
    MATRIX_SERVER_NAME|MATRIX_BOT_*|MATRIX_HOMESERVER_URL|MATRIX_MEDIA_DIR|MATRIX_IP_SOURCE|HOST_IP|BIND_ADDR|ALLOWED_ORIGINS|CONTAINER_PROXY|INGRESS_*|LIVEKIT_*|VAPID_*|PUBLIC_WEB_URL|COMPOSE_*) ;;
    PURRLOR_CHANNEL|PURRLOR_CONTROL_DIR|PURRLOR_EDGE|PURRLOR_HOMESERVER_URL|PURRLOR_IMAGE_*|PURRLOR_LIVEKIT_URL|PURRLOR_MOVING|PURRLOR_PUSH_GATEWAY_URL|PURRLOR_TOKEN_ENDPOINT) ;;
    *) [ -z "$(env_there "$one")" ] || echo "  $one is set there. Nothing here is like it." ;;
  esac
done
say "Terms of Service"
# Everything else is here by now, so this alone doesn't make it fail.
terms_bring "$work/terms.html" || echo "  They can't be put in $CUSTOM_DIR: it isn't this user's. docs/server.md, \"Your Terms of Service\", says where yours go."
say "Done. Start Purrlor again with: docker compose up -d (purrlor import does it by itself)"
