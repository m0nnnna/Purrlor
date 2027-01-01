#!/bin/sh
# What nginx does on the day of the switch, one step at a time and back again: docs/switching.md. It runs on the machine
# that nginx is on, as root, from a copy of the folder crates/deploy/switch, which setup.sh made on the new server.
#
#   sh nginx.sh prepare <today's file> <app address> <Matrix name> [<token server's name>]
#       looks at today's Purrlor in nginx, such as /etc/nginx/conf.d/purrlor.conf, and makes versions of it here:
#       today.conf, today-closed.conf and today-switched.conf. Nothing of nginx is changed. Look at them before going on.
#   sh nginx.sh trial       the new one can be reached at the address to try it at, and today's is as it was
#   sh nginx.sh closed      and today's is read-only
#   sh nginx.sh switched    the new one has the address, and today's is at /old/ of it
#   sh nginx.sh today       today's as it was, without a trace of the new one
#   sh nginx.sh             which of these it is now
#
# Each checks what it made with `nginx -t` first. If that fails, everything is put back and nginx goes on as before.
set -eu
umask 022
HERE=$(cd "$(dirname "$0")" && pwd)
# Where nginx.conf is, for what sites include.
ETC=${NGINX_ETC:-/etc/nginx}
cd "$HERE"
say() { printf '%s\n' "$*"; }
die() { printf '!!  %s\n' "$*" >&2; exit 1; }
about() { sed -n "s/^$1=//p" about 2>/dev/null | tail -n 1; }

# change FILE NAMES WHAT: the file with something done to those of its `server` blocks that are for one of the names and
# serve something (a block that only redirects is left alone). WHAT is `-` to leave them out, or a line to put into them.
change() {
  awk -v names="$2" -v what="$3" '
    function done_with(    i, j, here, serves, words, count) {
      here = serves = 0
      for (i = 1; i <= lines; i++) {
        bare = block[i]; sub(/#.*/, "", bare)
        if (bare ~ /^[ \t]*server_name[ \t]/) {
          sub(/^[ \t]*server_name[ \t]+/, "", bare); sub(/;.*/, "", bare)
          count = split(bare, words, /[ \t]+/)
          for (j = 1; j <= count; j++) if (words[j] != "" && index(" " names " ", " " words[j] " ")) here = i
        }
        if (bare ~ /^[ \t]*location[ \t]/) serves = 1
      }
      if (here && serves) found++
      for (i = 1; i <= lines; i++) {
        if (here && serves && what == "-") continue
        print block[i]
        if (here && serves && i == here) print "    " what
      }
      lines = 0
    }
    {
      bare = $0
      # Braces in comments and in what is quoted open nothing.
      gsub(/\047[^\047]*\047/, "", bare); gsub(/"[^"]*"/, "", bare); sub(/#.*/, "", bare)
      if (!lines && bare !~ /^[ \t]*server[ \t]*\{/) { print; next }
      block[++lines] = $0
      depth += gsub(/\{/, "", bare); depth -= gsub(/\}/, "", bare)
      if (depth <= 0) { depth = 0; done_with() }
    }
    END { if (lines) done_with(); exit(found ? 0 : 3) }' "$1"
}

prepare() {
  [ $# -ge 3 ] && [ $# -le 4 ] || die "Usage: sh nginx.sh prepare <today's file> <app address> <Matrix name> [<token server's name>]"
  [ -f "$1" ] || die "There is no $1"
  for one in closing.conf closed.conf closed-app.conf beside.conf new.conf trial.conf; do [ -f "$one" ] || die "There is no $one beside this. Copy the whole folder crates/deploy/switch from the new server."; done
  site=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
  ! grep -q 'purrlor-closed\|purrlor-beside' "$site" || die "$site is changed for the switch already. This has to begin with today's as it was."
  change "$site" "$3" 'include purrlor-closed.conf;' > .matrix || die "$site has nothing that serves $3, the Matrix server's name."
  change .matrix "$2 ${4:-}" 'include purrlor-closed-app.conf;' > .closed || die "$site has nothing that serves $2, the address people open."
  # Only the app's own goes. What the token server has under another name stays closed.
  change .closed "$2" - > .switched || die "$site has nothing that serves $2, the address people open."
  rm -f .matrix
  cp "$site" today.conf
  mv .closed today-closed.conf
  mv .switched today-switched.conf
  printf 'site=%s\n' "$site" > about
  say "Nothing of nginx was changed. What closing changes in $site:"
  diff today.conf today-closed.conf || true
  say ""
  say "And what the switch leaves of it:"
  grep -n 'server_name\|purrlor-closed' today-switched.conf || true
  say ""
  say "Certificates that new.conf and trial.conf name, and that are missing here:"
  missing=
  for one in $(sed -n 's/^ *ssl_certificate[_key]* *\(.*\);/\1/p' new.conf trial.conf | sort -u); do [ -f "$one" ] || { missing=1; say "  $one"; }; done
  [ -n "$missing" ] || say "  none"
  say "Put the right ones into new.conf and trial.conf, if there are any. Then: sh nginx.sh trial"
}

# go STEP: everything of nginx that is part of this, as it is in that step.
go() {
  site=$(about site)
  [ -n "$site" ] || die "First: sh nginx.sh prepare <today's file> <app address> <Matrix name>"
  sites=$(dirname "$site")
  # Somebody may have changed it since.
  was=$(about now)
  case "$was" in closed|switched) expected=today-$was.conf ;; *) expected=today.conf ;; esac
  cmp -s "$site" "$expected" || die "$site isn't as this left it ($expected). Look at what changed, and run prepare again with today's as it should be."
  rm -rf .before
  mkdir .before
  for one in "$site" "$sites/purrlor-next.conf" "$sites/purrlor-closing.conf" "$ETC/purrlor-closed.conf" "$ETC/purrlor-closed-app.conf" "$ETC/purrlor-beside.conf"; do
    [ ! -f "$one" ] || cp "$one" ".before/$(basename "$one")"
  done
  case "$1" in
    today) put today.conf "$site"; rm -f "$sites/purrlor-next.conf" ;;
    trial) put today.conf "$site"; put trial.conf "$sites/purrlor-next.conf" ;;
    closed) put today-closed.conf "$site"; put trial.conf "$sites/purrlor-next.conf" ;;
    switched) put today-switched.conf "$site"; put new.conf "$sites/purrlor-next.conf" ;;
  esac
  case "$1" in
    closed|switched)
      put closing.conf "$sites/purrlor-closing.conf"
      for one in closed.conf closed-app.conf beside.conf; do put "$one" "$ETC/purrlor-$one"; done ;;
    *) rm -f "$sites/purrlor-closing.conf" "$ETC/purrlor-closed.conf" "$ETC/purrlor-closed-app.conf" "$ETC/purrlor-beside.conf" ;;
  esac
  if ! nginx -t; then
    for one in "$site" "$sites/purrlor-next.conf" "$sites/purrlor-closing.conf" "$ETC/purrlor-closed.conf" "$ETC/purrlor-closed-app.conf" "$ETC/purrlor-beside.conf"; do
      if [ -f ".before/$(basename "$one")" ]; then put ".before/$(basename "$one")" "$one"; else rm -f "$one"; fi
    done
    die "nginx wouldn't take that (the reason is above). Everything is as it was, and nginx wasn't told anything."
  fi
  nginx -s reload
  printf 'site=%s\nnow=%s\n' "$site" "$1" > about
  say "ok   $1"
}
# The file keeps being the same one, if it is a link from sites-enabled.
put() { cat "$1" > "$2"; }

case "${1:-}" in
  "") now=$(about now); say "${now:-nothing of this is in use yet}" ;;
  prepare) shift; prepare "$@" ;;
  today|trial|closed|switched) [ $# -eq 1 ] || die "Only the one word"; go "$1" ;;
  *) die "Usage: sh nginx.sh [prepare …|trial|closed|switched|today]" ;;
esac
